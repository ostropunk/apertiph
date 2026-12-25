//! Copies of the library file, made by SQLite itself (a plain copy of a file in use may be half old,
//! half new), readable by the user only, in the folder `backups` next to it. Each is checked before it
//! gets its name, so what is there is whole.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Io(#[from] io::Error),
    /// What SQLite's own check found.
    #[error("{}", t!("backup.damaged", error = .0))]
    Damaged(String),
}

/// Why a backup was made. A few of each are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Something had changed since the last one.
    Daily,
    /// A newer Snaps was about to change the tables.
    BeforeUpgrade,
}

impl Why {
    const ALL: [Why; 2] = [Why::Daily, Why::BeforeUpgrade];

    /// The end of the file's name.
    fn ending(self) -> &'static str {
        match self {
            Why::Daily => ".db",
            Why::BeforeUpgrade => "-before-upgrade.db",
        }
    }
}

/// So many of the latest are kept, and of those before them the last of each of so many months.
const LATEST: usize = 7;
const MONTHS: usize = 6;
/// Of those not made daily.
const OTHERS: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub path: PathBuf,
    pub why: Why,
    /// "2026-12-25-141530" (UTC): in the order they were made.
    made: String,
}

fn folder(library: &Path) -> PathBuf {
    library.with_file_name("backups")
}

const START: &str = "library-";
/// How `made` looks, a digit for each 0.
const MADE: &str = "0000-00-00-000000";

impl Backup {
    fn at(path: PathBuf) -> Option<Backup> {
        let rest = path.file_name()?.to_str()?.strip_prefix(START)?;
        let (made, ending) = rest.split_at_checked(MADE.len())?;
        let looks_so =
            made.chars().zip(MADE.chars()).all(|(c, m)| if m == '0' { c.is_ascii_digit() } else { c == m });
        let why = Why::ALL.into_iter().find(|w| w.ending() == ending)?;
        looks_so.then(|| Backup { why, made: made.to_string(), path: path.clone() })
    }

    fn month(&self) -> &str {
        &self.made[..7]
    }
}

/// The backups of `library`, the latest first.
pub fn list(library: &Path) -> Vec<Backup> {
    let entries = std::fs::read_dir(folder(library)).into_iter().flatten().flatten();
    let mut all: Vec<Backup> = entries.filter_map(|e| Backup::at(e.path())).collect();
    all.sort_by(|a, b| (&b.made, &b.path).cmp(&(&a.made, &a.path)));
    all
}

/// Those of `all` (the latest first) that needn't be kept.
fn superfluous(all: Vec<Backup>) -> Vec<Backup> {
    let (daily, others): (Vec<_>, Vec<_>) = all.into_iter().partition(|b| b.why == Why::Daily);
    let mut months: Vec<String> = vec![];
    let mut gone = vec![];
    for b in daily.into_iter().skip(LATEST) {
        let month = b.month().to_string();
        if months.contains(&month) || months.len() == MONTHS {
            gone.push(b);
        } else {
            months.push(month);
        }
    }
    gone.extend(others.into_iter().skip(OTHERS));
    gone
}

/// What a backup is called until it is whole.
const PART: &str = ".part";

/// Makes a backup of the library file at `library`, open as `conn`. Others can go on using it.
pub fn make(conn: &Connection, library: &Path, why: Why) -> Result<PathBuf, Error> {
    make_at(conn, library, why, gtk::glib::DateTime::now_utc().ok())
}

fn make_at(
    conn: &Connection,
    library: &Path,
    why: Why,
    now: Option<gtk::glib::DateTime>,
) -> Result<PathBuf, Error> {
    let dir = folder(library);
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let made = now.and_then(|t| t.format("%Y-%m-%d-%H%M%S").ok()).map_or(MADE.to_string(), |s| s.to_string());
    let to = dir.join(format!("{START}{made}{}", why.ending()));
    // (Stopped in the middle, Snaps leaves the part: the next one of that second takes its place.)
    remove_old_parts(&dir);
    let part = dir.join(format!("{START}{made}-{}{PART}", std::process::id()));
    let done = copy_whole(conn, &part).and_then(|()| {
        // (A second one in the same second takes the first one's place: as good.)
        std::fs::rename(&part, &to)?;
        Ok(File::open(&dir)?.sync_all()?)
    });
    if let Err(e) = done {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    for old in superfluous(list(library)) {
        let _ = std::fs::remove_file(old.path);
    }
    Ok(to)
}

/// Those of a Snaps that was stopped in the middle, a while ago (another may be writing one now).
fn remove_old_parts(dir: &Path) {
    const LONG_AGO: Duration = Duration::from_secs(3600);
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name();
        let is_part = name.to_str().is_some_and(|n| n.starts_with(START) && n.ends_with(PART));
        let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if is_part && age.is_some_and(|a| a > LONG_AGO) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Copies what `conn` has open into the new file `to`, whole and on the disk; else an error.
fn copy_whole(conn: &Connection, to: &Path) -> Result<(), Error> {
    // Made first, so that nobody else can read it at any time.
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(to)?;
    let mut copy = Connection::open_with_flags(to, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    rusqlite::backup::Backup::new(conn, &mut copy)?.run_to_completion(
        1000,
        Duration::from_millis(5),
        None,
    )?;
    // One file, with nothing beside it.
    copy.pragma_update(None, "journal_mode", "DELETE")?;
    check(&copy)?;
    drop(copy);
    Ok(File::open(to)?.sync_all()?)
}

/// SQLite's own check of the whole file.
fn check(conn: &Connection) -> Result<(), Error> {
    let found: String = conn.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    if found == "ok" { Ok(()) } else { Err(Error::Damaged(found)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::os::unix::fs::PermissionsExt;

    fn backup(made: &str, why: Why) -> Backup {
        Backup { path: format!("{START}{made}{}", why.ending()).into(), why, made: made.into() }
    }

    /// The latest few, then one a month; those made before an upgrade don't count among them.
    #[test]
    fn a_few_recent_and_a_few_older_ones_are_kept() {
        let day = |month: u32, day: u32| backup(&format!("2026-{month:02}-{day:02}-120000"), Why::Daily);
        let mut all: Vec<Backup> = (1..=12).rev().flat_map(|m| [day(m, 20), day(m, 10)]).collect();
        all.insert(3, backup("2026-11-15-120000", Why::BeforeUpgrade));
        let gone = superfluous(all.clone());
        all.retain(|b| !gone.contains(b));
        let kept: Vec<&str> = all.iter().map(|b| &b.made[5..10]).collect();
        // Seven, and the last of each of the six months that the others are from.
        let want = ["12-20", "12-10", "11-20", "11-15", "11-10", "10-20", "10-10", "09-20"];
        assert_eq!(kept[..8], want);
        assert_eq!(kept[8..], ["09-10", "08-20", "07-20", "06-20", "05-20", "04-20"]);
        let upgrades: Vec<Backup> =
            (1..6).rev().map(|d| backup(&format!("2026-01-0{d}-120000"), Why::BeforeUpgrade)).collect();
        assert_eq!(superfluous(upgrades.clone()), upgrades[OTHERS..]);
    }

    #[test]
    fn only_files_with_its_names_are_backups() {
        let is = |name: &str| Backup::at(PathBuf::from(name)).map(|b| b.why);
        assert_eq!(is("/x/library-2026-12-25-141530.db"), Some(Why::Daily));
        assert_eq!(is("/x/library-2026-12-25-141530-before-upgrade.db"), Some(Why::BeforeUpgrade));
        for other in [
            "library.db",
            "library-2026-12-25-141530-12.part",
            "library-mine.db",
            "library-2026-1å-25-141530.db",
        ] {
            assert_eq!(is(other), None, "{other}");
        }
    }

    /// Made while others read and write the library: whole, private, and what was in it then.
    #[test]
    fn a_backup_of_a_library_in_use() {
        let d = TempDir::new("backup-in-use");
        let db = d.path().join("snaps/library.db");
        let conn = super::super::open(&db).unwrap();
        super::super::create_album(&conn, "Trip").unwrap();
        let other = super::super::open(&db).unwrap();
        let reading = other.unchecked_transaction().unwrap();
        let _: i64 = reading.query_row("SELECT COUNT(*) FROM albums", [], |r| r.get(0)).unwrap();
        let path = make(&conn, &db, Why::Daily).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&path), mode(path.parent().unwrap())), (0o600, 0o700));
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "nothing beside it");
        let copy = Connection::open(&path).unwrap();
        let name: String = copy.query_row("SELECT name FROM albums", [], |r| r.get(0)).unwrap();
        assert_eq!(name, "Trip");
        assert_eq!(list(&db).len(), 1);
    }

    /// A full disk: an error, and nothing left that could be taken for a backup.
    #[test]
    fn a_backup_that_doesnt_fit_leaves_nothing() {
        crate::testutil::with_room_for(
            300_000,
            "library::backup::tests::a_backup_that_doesnt_fit_leaves_nothing",
            || {
                let d = TempDir::new("backup-full");
                let db = d.path().join("library.db");
                let conn = super::super::open(&db).unwrap();
                // (Each file is small enough: the library's own, and what is beside it.)
                conn.execute_batch("PRAGMA temp_store = MEMORY").unwrap();
                let memory = Connection::open_in_memory().unwrap();
                memory
                    .execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (randomblob(2000000))")
                    .unwrap();
                assert!(make(&memory, &db, Why::Daily).is_err());
                assert_eq!(std::fs::read_dir(folder(&db)).unwrap().count(), 0);
                make(&conn, &db, Why::Daily).unwrap();
            },
        );
    }
}
