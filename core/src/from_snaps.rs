//! Apertiph was called Snaps before. At the first start, everything the user had in Snaps is copied: the
//! library and its backups, the settings, the style, and the user's own languages. Snaps' own files stay as
//! they were, so the user can go back to it.

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::{Path, PathBuf};

use crate::fsx;
use crate::library::backup;

const OLD_FOLDER: &str = "snaps";
const NEW_FOLDER: &str = "apertiph";

/// At the first start (Apertiph has no library and no backups yet), copies everything from Snaps' folders.
/// An error means that something couldn't be copied. Apertiph must not start then: it would make an empty
/// library, and the copying would never be tried again.
pub fn copy_from_snaps(config: &Path, data: &Path) -> io::Result<()> {
    let (old_data, new_data) = (data.join(OLD_FOLDER), data.join(NEW_FOLDER));
    let has_library =
        |folder: &Path| ["library.db", "backups"].iter().any(|name| fsx::name_taken(&folder.join(name)));
    if fsx::name_taken(&new_data.join("library.db"))
        || !(old_data.is_dir() || config.join(OLD_FOLDER).is_dir())
    {
        return Ok(());
    }
    // Only one Apertiph at a time does this. Another that starts now waits, and then finds it done.
    fs::create_dir_all(&new_data)?;
    let locked_folder = fs::File::open(&new_data)?;
    // SAFETY: a plain call, on a file that stays open to the end.
    if unsafe { libc::flock(locked_folder.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if has_library(&new_data) {
        return Ok(());
    }
    for name in ["settings.toml", "style.css"] {
        copy_if_absent(&config.join(OLD_FOLDER).join(name), &config.join(NEW_FOLDER).join(name))?;
    }
    copy_files(&old_data.join("languages"), &new_data.join("languages"))?;
    if !has_library(&old_data) {
        return Ok(());
    }
    // Everything is first made in a folder of its own, and moved to its right place when it is complete.
    let unfinished = UnfinishedFolder(new_data.join(".from-snaps"));
    // An earlier start may have been stopped in the middle and left this folder.
    let _ = fs::remove_dir_all(&unfinished.0);
    fs::DirBuilder::new().mode(0o700).create(&unfinished.0)?;
    // If Snaps' library is gone, only its backups are copied. Apertiph then offers the newest of them.
    let old_library = old_data.join("library.db");
    if old_library.metadata().is_ok_and(|metadata| metadata.len() > 0) {
        backup::copy_library(&old_library, &unfinished.0.join("library.db")).map_err(io::Error::other)?;
    }
    copy_files(&old_data.join("backups"), &unfinished.0.join("backups"))?;
    for name in LIBRARY_FILES {
        match fsx::rename_new(&unfinished.0.join(name), &new_data.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
    }
    Ok(())
}

/// The files of a library, in the order in which they are moved to their right place. If the computer stops
/// in between, there are backups but no library, and Apertiph offers the newest backup. (The second is
/// SQLite's file beside the library. For a damaged library it is copied too: it has the newest changes.)
const LIBRARY_FILES: [&str; 3] = ["backups", "library.db-wal", "library.db"];

/// The folder in which the copies are made. When this goes out of scope, the folder is deleted, with
/// anything still in it.
struct UnfinishedFolder(PathBuf);

impl Drop for UnfinishedFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Copies a file; a link (such as a theme's style) is copied as a link. A file that is there already stays.
fn copy_if_absent(from: &Path, to: &Path) -> io::Result<()> {
    let Ok(metadata) = from.symlink_metadata() else { return Ok(()) };
    if fsx::name_taken(to) {
        return Ok(());
    }
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    if metadata.is_symlink() { symlink(fs::read_link(from)?, to) } else { fsx::copy_new(from, to) }
}

/// Copies the files in a folder. A file that can't be read is left out: an error would stop every start.
fn copy_files(from: &Path, to: &Path) -> io::Result<()> {
    for entry in fs::read_dir(from).into_iter().flatten().flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if let Err(e) = fs::File::open(&path) {
            glib::g_warning!("apertiph", "{}: {e}", path.display());
            continue;
        }
        if !to.is_dir() {
            fs::DirBuilder::new().recursive(true).mode(0o700).create(to)?;
        }
        copy_if_absent(&path, &to.join(entry.file_name()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use rusqlite::Connection;

    /// Snaps' folders in use: the last change is only in the file beside the library.
    fn make_snaps_folders(temp_dir: &TempDir) -> (PathBuf, PathBuf, Connection) {
        let (config, data) = (temp_dir.path().join("config"), temp_dir.path().join("data"));
        fs::create_dir_all(config.join("snaps")).unwrap();
        fs::write(config.join("snaps/settings.toml"), "sort = \"name\"\n").unwrap();
        symlink("/theme/snaps.css", config.join("snaps/style.css")).unwrap();
        fs::create_dir_all(data.join("snaps/backups")).unwrap();
        fs::write(data.join("snaps/backups/one.db"), "a backup").unwrap();
        let conn = crate::library::open(&data.join("snaps/library.db")).unwrap();
        conn.execute("INSERT INTO albums (name) VALUES ('Trip')", []).unwrap();
        (config, data, conn)
    }

    fn album_names(library: &Path) -> Vec<String> {
        let conn = crate::library::open(library).unwrap();
        let mut statement = conn.prepare("SELECT name FROM albums").unwrap();
        statement.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
    }

    #[test]
    fn everything_comes_along_and_the_old_stays() {
        let temp_dir = TempDir::new("from-snaps");
        let (config, data, snaps_conn) = make_snaps_folders(&temp_dir);
        copy_from_snaps(&config, &data).unwrap();
        assert_eq!(album_names(&data.join("apertiph/library.db")), ["Trip"]);
        assert_eq!(fs::read_to_string(config.join("apertiph/settings.toml")).unwrap(), "sort = \"name\"\n");
        assert_eq!(fs::read_link(config.join("apertiph/style.css")).unwrap(), Path::new("/theme/snaps.css"));
        assert_eq!(fs::read_to_string(data.join("apertiph/backups/one.db")).unwrap(), "a backup");
        let files_left = fs::read_dir(data.join("apertiph")).unwrap().flatten();
        assert!(
            files_left
                .into_iter()
                .all(|entry| !entry.file_name().to_string_lossy().starts_with(".from-snaps"))
        );
        drop(snaps_conn);
        assert_eq!(album_names(&data.join("snaps/library.db")), ["Trip"]);
    }

    #[test]
    fn what_apertiph_has_is_never_replaced() {
        let temp_dir = TempDir::new("from-snaps-twice");
        let (config, data, snaps_conn) = make_snaps_folders(&temp_dir);
        copy_from_snaps(&config, &data).unwrap();
        fs::write(config.join("apertiph/settings.toml"), "sort = \"taken\"\n").unwrap();
        snaps_conn.execute("INSERT INTO albums (name) VALUES ('Later')", []).unwrap();
        copy_from_snaps(&config, &data).unwrap();
        assert_eq!(album_names(&data.join("apertiph/library.db")), ["Trip"]);
        assert_eq!(fs::read_to_string(config.join("apertiph/settings.toml")).unwrap(), "sort = \"taken\"\n");
        // A library that went away later has backups. It isn't Snaps' old one that comes then.
        fs::remove_file(data.join("apertiph/library.db")).unwrap();
        // A setting or a theme that the user removed stays away too.
        fs::remove_file(config.join("apertiph/style.css")).unwrap();
        copy_from_snaps(&config, &data).unwrap();
        assert!(!data.join("apertiph/library.db").exists());
        assert!(!fsx::name_taken(&config.join("apertiph/style.css")));
    }

    #[test]
    fn without_snaps_nothing_is_made() {
        let temp_dir = TempDir::new("from-no-snaps");
        copy_from_snaps(&temp_dir.path().join("config"), &temp_dir.path().join("data")).unwrap();
        assert_eq!(fs::read_dir(temp_dir.path()).unwrap().count(), 0);
    }

    /// The question about a damaged library is then asked as always, with its backups to choose.
    #[test]
    fn a_damaged_library_comes_as_it_is() {
        let temp_dir = TempDir::new("from-snaps-damaged");
        let (config, data, conn) = make_snaps_folders(&temp_dir);
        drop(conn);
        fs::write(data.join("snaps/library.db"), "not a library at all, but long enough").unwrap();
        fs::write(data.join("snaps/library.db-wal"), "the newest changes").unwrap();
        copy_from_snaps(&config, &data).unwrap();
        let copy = fs::read(data.join("apertiph/library.db")).unwrap();
        assert_eq!(copy, fs::read(data.join("snaps/library.db")).unwrap());
        assert_eq!(fs::read(data.join("apertiph/library.db-wal")).unwrap(), b"the newest changes");
    }

    /// What Snaps would have said then: the library is gone, and there are backups.
    #[test]
    fn a_library_that_is_gone_isnt_an_empty_one() {
        for is_there_but_empty in [false, true] {
            let temp_dir = TempDir::new("from-snaps-gone");
            let (config, data, conn) = make_snaps_folders(&temp_dir);
            drop(conn);
            fs::remove_dir_all(data.join("snaps")).unwrap();
            fs::create_dir_all(data.join("snaps/backups")).unwrap();
            let backup = "library-2026-12-01-120000.db";
            fs::write(data.join("snaps/backups").join(backup), "a backup").unwrap();
            if is_there_but_empty {
                fs::write(data.join("snaps/library.db"), "").unwrap();
            }
            copy_from_snaps(&config, &data).unwrap();
            assert!(data.join("apertiph/backups").join(backup).exists());
            assert!(crate::library::open(&data.join("apertiph/library.db")).is_err());
        }
    }

    #[test]
    fn what_fails_is_done_again_from_the_start() {
        let temp_dir = TempDir::new("from-snaps-fails");
        let (config, data, _snaps_conn) = make_snaps_folders(&temp_dir);
        fs::write(data.join("apertiph"), "a file where the folder should be").unwrap();
        assert!(copy_from_snaps(&config, &data).is_err());
        fs::remove_file(data.join("apertiph")).unwrap();
        // Languages that are there already don't count as a first start that is done.
        fs::create_dir_all(data.join("apertiph/languages")).unwrap();
        copy_from_snaps(&config, &data).unwrap();
        assert_eq!(album_names(&data.join("apertiph/library.db")), ["Trip"]);
        assert!(data.join("apertiph/backups/one.db").exists());
    }

    #[test]
    fn two_that_start_at_once_end_with_one_library() {
        let temp_dir = TempDir::new("from-snaps-at-once");
        let (config, data, _snaps_conn) = make_snaps_folders(&temp_dir);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    copy_from_snaps(&config, &data).unwrap();
                    assert_eq!(album_names(&data.join("apertiph/library.db")), ["Trip"]);
                });
            }
        });
    }
}
