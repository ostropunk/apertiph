//! Apertiph was called Snaps before. At the first start, what the user had in Snaps comes along:
//! the library and its backups, the settings, the style and the languages of their own. It is
//! copied, so Snaps' own files stay as they were, and are the way back.

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::{Path, PathBuf};

use crate::fsx;
use crate::library::backup;

const OLD_FOLDER: &str = "snaps";
const NEW_FOLDER: &str = "apertiph";

/// At the first start (Apertiph has no library and no backups yet), copies everything from Snaps'
/// folders. An error: something couldn't be copied. Apertiph shouldn't start then, as it would make
/// an empty library, and this would never be done again.
pub fn bring_over(config: &Path, data: &Path) -> io::Result<()> {
    let (old, new) = (data.join(OLD_FOLDER), data.join(NEW_FOLDER));
    let has_library =
        |folder: &Path| ["library.db", "backups"].iter().any(|name| fsx::name_taken(&folder.join(name)));
    if fsx::name_taken(&new.join("library.db")) || !(old.is_dir() || config.join(OLD_FOLDER).is_dir()) {
        return Ok(());
    }
    // One at a time: another that starts now waits, and then sees that it is done.
    fs::create_dir_all(&new)?;
    let folder = fs::File::open(&new)?;
    // SAFETY: a plain call, on a file that stays open to the end.
    if unsafe { libc::flock(folder.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if has_library(&new) {
        return Ok(());
    }
    for name in ["settings.toml", "style.css"] {
        copy_new(&config.join(OLD_FOLDER).join(name), &config.join(NEW_FOLDER).join(name))?;
    }
    copy_files(&old.join("languages"), &new.join("languages"))?;
    if !has_library(&old) {
        return Ok(());
    }
    // All of it is made in a folder of its own, and has its place only once it is whole.
    let part = Part(new.join(".from-snaps"));
    // Left by one that was stopped in the middle.
    let _ = fs::remove_dir_all(&part.0);
    fs::DirBuilder::new().mode(0o700).create(&part.0)?;
    // Without a library there are only backups, as after a mishap: Apertiph then offers the newest.
    let old_library = old.join("library.db");
    if old_library.metadata().is_ok_and(|meta| meta.len() > 0) {
        backup::copy_library(&old_library, &part.0.join("library.db")).map_err(io::Error::other)?;
    }
    copy_files(&old.join("backups"), &part.0.join("backups"))?;
    for name in LIBRARY {
        match fsx::rename_new(&part.0.join(name), &new.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
    }
    Ok(())
}

/// What a library is, in the order in which it gets its place. If the computer stops in between, there
/// are backups without a library, and Apertiph offers the newest. (The second is what SQLite keeps
/// beside a damaged library: its newest changes.)
const LIBRARY: [&str; 3] = ["backups", "library.db-wal", "library.db"];

/// A folder that is removed again with what is left in it.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Copies a file, or a link as a link (a theme's style). What is there already stays.
fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    let Ok(meta) = from.symlink_metadata() else { return Ok(()) };
    if fsx::name_taken(to) {
        return Ok(());
    }
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    if meta.is_symlink() { symlink(fs::read_link(from)?, to) } else { fsx::copy_new(from, to) }
}

/// Copies the files in a folder. One that can't be read is left out, or it would stop every start.
fn copy_files(from: &Path, to: &Path) -> io::Result<()> {
    for entry in fs::read_dir(from).into_iter().flatten().flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if let Err(e) = fs::File::open(&path) {
            gtk::glib::g_warning!("apertiph", "{}: {e}", path.display());
            continue;
        }
        if !to.is_dir() {
            fs::DirBuilder::new().recursive(true).mode(0o700).create(to)?;
        }
        copy_new(&path, &to.join(entry.file_name()))?;
    }
    Ok(())
}

/// Says why Apertiph doesn't start: in the terminal, and in a window if it was to open one.
pub fn tell_failure(error: &io::Error, with_window: bool) {
    use adw::prelude::*;
    let (title, body) = (t!("from_snaps.failed_title"), t!("from_snaps.failed_body", error = error));
    eprintln!("{title}: {body}");
    if !with_window || adw::init().is_err() {
        return;
    }
    let dialog = adw::AlertDialog::new(Some(&title), Some(&body));
    dialog.add_response("close", &t!("from_snaps.close"));
    let main_loop = gtk::glib::MainLoop::new(None, false);
    let ends = main_loop.clone();
    dialog.choose(None::<&gtk::Widget>, None::<&gtk::gio::Cancellable>, move |_| ends.quit());
    main_loop.run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use rusqlite::Connection;

    /// Snaps' folders in use: the last change is only in the file beside the library.
    fn snaps(d: &TempDir) -> (PathBuf, PathBuf, Connection) {
        let (config, data) = (d.path().join("config"), d.path().join("data"));
        fs::create_dir_all(config.join("snaps")).unwrap();
        fs::write(config.join("snaps/settings.toml"), "sort = \"name\"\n").unwrap();
        symlink("/theme/snaps.css", config.join("snaps/style.css")).unwrap();
        fs::create_dir_all(data.join("snaps/backups")).unwrap();
        fs::write(data.join("snaps/backups/one.db"), "a backup").unwrap();
        let conn = crate::library::open(&data.join("snaps/library.db")).unwrap();
        conn.execute("INSERT INTO albums (name) VALUES ('Trip')", []).unwrap();
        (config, data, conn)
    }

    fn albums(library: &Path) -> Vec<String> {
        let conn = crate::library::open(library).unwrap();
        let mut query = conn.prepare("SELECT name FROM albums").unwrap();
        query.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    }

    #[test]
    fn everything_comes_along_and_the_old_stays() {
        let d = TempDir::new("from-snaps");
        let (config, data, running) = snaps(&d);
        bring_over(&config, &data).unwrap();
        assert_eq!(albums(&data.join("apertiph/library.db")), ["Trip"]);
        assert_eq!(fs::read_to_string(config.join("apertiph/settings.toml")).unwrap(), "sort = \"name\"\n");
        assert_eq!(fs::read_link(config.join("apertiph/style.css")).unwrap(), Path::new("/theme/snaps.css"));
        assert_eq!(fs::read_to_string(data.join("apertiph/backups/one.db")).unwrap(), "a backup");
        let left = fs::read_dir(data.join("apertiph")).unwrap().flatten();
        assert!(left.into_iter().all(|e| !e.file_name().to_string_lossy().starts_with(".from-snaps")));
        drop(running);
        assert_eq!(albums(&data.join("snaps/library.db")), ["Trip"]);
    }

    #[test]
    fn what_apertiph_has_is_never_replaced() {
        let d = TempDir::new("from-snaps-twice");
        let (config, data, running) = snaps(&d);
        bring_over(&config, &data).unwrap();
        fs::write(config.join("apertiph/settings.toml"), "sort = \"taken\"\n").unwrap();
        running.execute("INSERT INTO albums (name) VALUES ('Later')", []).unwrap();
        bring_over(&config, &data).unwrap();
        assert_eq!(albums(&data.join("apertiph/library.db")), ["Trip"]);
        assert_eq!(fs::read_to_string(config.join("apertiph/settings.toml")).unwrap(), "sort = \"taken\"\n");
        // A library that went away later has backups. It isn't Snaps' old one that comes then.
        fs::remove_file(data.join("apertiph/library.db")).unwrap();
        // A setting or a theme that the user removed stays away too.
        fs::remove_file(config.join("apertiph/style.css")).unwrap();
        bring_over(&config, &data).unwrap();
        assert!(!data.join("apertiph/library.db").exists());
        assert!(!fsx::name_taken(&config.join("apertiph/style.css")));
    }

    #[test]
    fn without_snaps_nothing_is_made() {
        let d = TempDir::new("from-no-snaps");
        bring_over(&d.path().join("config"), &d.path().join("data")).unwrap();
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 0);
    }

    /// The question about a damaged library is then asked as always, with its backups to choose.
    #[test]
    fn a_damaged_library_comes_as_it_is() {
        let d = TempDir::new("from-snaps-damaged");
        let (config, data, conn) = snaps(&d);
        drop(conn);
        fs::write(data.join("snaps/library.db"), "not a library at all, but long enough").unwrap();
        fs::write(data.join("snaps/library.db-wal"), "the newest changes").unwrap();
        bring_over(&config, &data).unwrap();
        let copy = fs::read(data.join("apertiph/library.db")).unwrap();
        assert_eq!(copy, fs::read(data.join("snaps/library.db")).unwrap());
        assert_eq!(fs::read(data.join("apertiph/library.db-wal")).unwrap(), b"the newest changes");
    }

    /// What Snaps would have said then: the library is gone, and there are backups.
    #[test]
    fn a_library_that_is_gone_isnt_an_empty_one() {
        for is_there_but_empty in [false, true] {
            let d = TempDir::new("from-snaps-gone");
            let (config, data, conn) = snaps(&d);
            drop(conn);
            fs::remove_dir_all(data.join("snaps")).unwrap();
            fs::create_dir_all(data.join("snaps/backups")).unwrap();
            let backup = "library-2026-12-01-120000.db";
            fs::write(data.join("snaps/backups").join(backup), "a backup").unwrap();
            if is_there_but_empty {
                fs::write(data.join("snaps/library.db"), "").unwrap();
            }
            bring_over(&config, &data).unwrap();
            assert!(data.join("apertiph/backups").join(backup).exists());
            assert!(crate::library::open(&data.join("apertiph/library.db")).is_err());
        }
    }

    #[test]
    fn what_fails_is_done_again_from_the_start() {
        let d = TempDir::new("from-snaps-fails");
        let (config, data, _running) = snaps(&d);
        fs::write(data.join("apertiph"), "a file where the folder should be").unwrap();
        assert!(bring_over(&config, &data).is_err());
        fs::remove_file(data.join("apertiph")).unwrap();
        // Languages that are there already don't count as a first start that is done.
        fs::create_dir_all(data.join("apertiph/languages")).unwrap();
        bring_over(&config, &data).unwrap();
        assert_eq!(albums(&data.join("apertiph/library.db")), ["Trip"]);
        assert!(data.join("apertiph/backups/one.db").exists());
    }

    #[test]
    fn two_that_start_at_once_end_with_one_library() {
        let d = TempDir::new("from-snaps-at-once");
        let (config, data, _running) = snaps(&d);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    bring_over(&config, &data).unwrap();
                    assert_eq!(albums(&data.join("apertiph/library.db")), ["Trip"]);
                });
            }
        });
    }
}
