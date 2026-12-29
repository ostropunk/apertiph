//! Keeps the library up to date in the background: scans when asked and when the folders change.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tiph::watch::{Failures, LONGEST_SETTLE, LOOK_AGAIN, SETTLE, Watched};

use crate::library;

pub enum Command {
    /// Something changed in these folders.
    Scan {
        full: bool,
        force: Vec<PathBuf>,
    },
    AddRoot(PathBuf),
    RemoveRoot(PathBuf),
    /// The library was replaced (by a backup): everything is looked at again.
    NewLibrary,
}

pub enum Event {
    Busy(bool),
    Changed,
    /// New pictures without the ending their contents call for: Repair is offered.
    Misnamed(Vec<std::path::PathBuf>),
    Error(String),
    /// The library file is damaged or gone. Nothing is scanned until another takes its place.
    Damaged(String),
    /// The day's backup couldn't be made.
    NoBackup(String),
}

#[derive(Clone)]
pub struct Scanner {
    tx: mpsc::Sender<Command>,
}

/// How often to look whether the day's backup is due.
const BACKUP_CHECK: Duration = Duration::from_secs(3600);

/// Watches the library's folders, and the pictures outside them.
fn watch(watched: &mut Watched, conn: &rusqlite::Connection) {
    let roots = library::roots(conn).unwrap_or_default().into_iter().collect();
    watched.set(roots, library::outside_pictures(conn).unwrap_or_default());
}

impl Scanner {
    /// Starts the worker on its own thread, with its own connection to the library at `db`.
    pub fn start(db: PathBuf) -> (Scanner, async_channel::Receiver<Event>) {
        let (tx, rx) = mpsc::channel::<Command>();
        let (etx, erx) = async_channel::unbounded();
        let wtx = tx.clone();
        std::thread::Builder::new()
            .name("apertiph-scanner".into())
            .spawn(move || {
                let conn = match library::open(&db) {
                    Ok(c) => c,
                    Err(e) => {
                        let is_damaged = library::backup::is_damage(&e);
                        let event = if is_damaged { Event::Damaged } else { Event::Error };
                        let _ = etx.send_blocking(event(e.to_string()));
                        return;
                    }
                };
                let mut is_damaged = false;
                let tell_damage = |error: String| {
                    let _ = etx.send_blocking(Event::Damaged(error));
                };
                if let Err(e) = library::backup::check(&conn) {
                    is_damaged = e.is_damage();
                    if is_damaged {
                        tell_damage(e.to_string());
                    }
                }
                let mut next_backup = Instant::now();
                let mut has_told_no_backup = false;
                if let Err(e) = library::forget_unmarked_outside(&conn) {
                    glib::g_warning!("apertiph", "library: {e}");
                }
                // Changes in the folders become scans of the folders they happened in.
                let watcher_tx = wtx.clone();
                let mut watched = Watched::start(move |force| {
                    let _ = watcher_tx.send(Command::Scan { full: false, force });
                });
                watch(&mut watched, &conn);
                let mut pending: Option<(bool, HashSet<PathBuf>)> = Some((false, HashSet::new()));
                let mut failures = Failures::default();
                // Since when there is something to scan.
                let mut waiting_since: Option<Instant> = None;
                loop {
                    if pending.is_none() {
                        waiting_since = None;
                    }
                    // (Not before the first scan: what that finds is in it then.)
                    if pending.is_none() && !is_damaged && Instant::now() >= next_backup {
                        next_backup = Instant::now() + BACKUP_CHECK;
                        match library::TABLES.make_daily_backup(&conn, &db) {
                            Ok(made) => {
                                if let Some(b) = made {
                                    glib::g_debug!("apertiph", "backup {}", b.path.display());
                                }
                                has_told_no_backup = false;
                            }
                            Err(e) if e.is_damage() => {
                                is_damaged = true;
                                tell_damage(e.to_string());
                            }
                            Err(e) => {
                                if !has_told_no_backup {
                                    let _ = etx.send_blocking(Event::NoBackup(e.to_string()));
                                }
                                has_told_no_backup = true;
                            }
                        }
                    }
                    let cmd = if is_damaged {
                        match rx.recv() {
                            Ok(c) => Some(c),
                            Err(_) => return,
                        }
                    } else if pending.is_some() {
                        let waited = waiting_since.get_or_insert_with(Instant::now).elapsed();
                        let settling = SETTLE.min(LONGEST_SETTLE.saturating_sub(waited));
                        match rx.recv_timeout(failures.time_left().unwrap_or(settling)) {
                            Ok(c) => Some(c),
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    } else if !watched.away().is_empty() {
                        // Its disk may be plugged in at any time, and nothing tells of that.
                        match rx.recv_timeout(LOOK_AGAIN) {
                            Ok(c) => Some(c),
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                if watched.is_one_back() {
                                    watch(&mut watched, &conn);
                                    pending = Some((false, HashSet::new()));
                                }
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    } else {
                        match rx.recv_timeout(next_backup.saturating_duration_since(Instant::now())) {
                            Ok(c) => Some(c),
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    };
                    match cmd {
                        Some(Command::NewLibrary) => {
                            is_damaged = false;
                            watch(&mut watched, &conn);
                            pending = Some((true, HashSet::new()));
                            failures = Failures::default();
                        }
                        // (Asked for again by `NewLibrary`.)
                        Some(Command::Scan { .. }) if is_damaged => {}
                        Some(Command::Scan { full, force }) => {
                            let p = pending.get_or_insert_with(|| (false, HashSet::new()));
                            p.0 |= full;
                            p.1.extend(force);
                            failures.folders_changed();
                        }
                        Some(Command::AddRoot(path)) => {
                            if let Err(e) = library::add_root(&conn, &path) {
                                let _ = etx.send_blocking(Event::Error(e.to_string()));
                            }
                            watch(&mut watched, &conn);
                            let _ = etx.send_blocking(Event::Changed);
                            pending.get_or_insert_with(|| (false, HashSet::new()));
                            failures = Failures::default();
                        }
                        Some(Command::RemoveRoot(path)) => {
                            if let Err(e) = library::remove_root(&conn, &path) {
                                let _ = etx.send_blocking(Event::Error(e.to_string()));
                            }
                            watch(&mut watched, &conn);
                            let _ = etx.send_blocking(Event::Changed);
                            failures = Failures::default();
                        }
                        None => {
                            let (full, force) = pending.take().unwrap_or_default();
                            watch(&mut watched, &conn);
                            let _ = etx.send_blocking(Event::Busy(true));
                            let t = std::time::Instant::now();
                            let mut r = library::ScanReport::default();
                            let result = library::scan_telling(&conn, full, &force, &mut r);
                            glib::g_debug!("apertiph", "scan in {} ms: {r:?}", t.elapsed().as_millis());
                            // Also after a scan that failed: some of it may be in the library.
                            if r.changed() {
                                let _ = etx.send_blocking(Event::Changed);
                            }
                            if !r.misnamed.is_empty() {
                                let _ = etx.send_blocking(Event::Misnamed(r.misnamed));
                            }
                            match result {
                                Ok(()) => {
                                    failures = Failures::default();
                                    // A picture outside the library's folders was found elsewhere.
                                    if r.moved > 0 {
                                        watch(&mut watched, &conn);
                                    }
                                }
                                Err(e) if library::backup::is_damage(&e) => {
                                    is_damaged = true;
                                    tell_damage(e.to_string());
                                }
                                // What was asked for is still to be done; said once.
                                Err(e) => {
                                    pending = Some((full, force));
                                    if failures.add() {
                                        let _ = etx.send_blocking(Event::Error(e.to_string()));
                                    }
                                }
                            }
                            let _ = etx.send_blocking(Event::Busy(false));
                        }
                    }
                }
            })
            .expect("a thread for the scanner");
        (Scanner { tx }, erx)
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::path::Path;
    use tiph::watch::TRY_AGAIN;

    /// The pictures come first, then something goes wrong: the window is told of them, with the offer
    /// to repair a name. The next scan finds nothing new.
    #[test]
    fn what_a_failed_scan_found_is_told() {
        let d = TempDir::new("scanner-half");
        let (db, root) = (d.path().join("l/library.db"), d.path().join("Pictures"));
        std::fs::create_dir_all(&root).unwrap();
        let picture = |name: &str| {
            let image = image::RgbImage::new(8, 8);
            image.save_with_format(root.join(name), image::ImageFormat::Png).unwrap();
        };
        picture("a.png");
        picture("without");
        let conn = library::open(&db).unwrap();
        library::add_root(&conn, &root).unwrap();
        // The last thing a scan does.
        conn.execute_batch(
            "INSERT INTO pictures (path, folder, size, mtime, fingerprint, added, missing_since)
                VALUES ('/gone/b.png', '/gone', 1, 1, 'x', 1, 1);
             CREATE TRIGGER broken BEFORE DELETE ON pictures BEGIN SELECT RAISE(ABORT, 'broken'); END;",
        )
        .unwrap();
        let (_scanner, events) = Scanner::start(db);
        let mut told = vec![];
        while !told.ends_with(&["error"]) {
            told.push(match events.recv_blocking().unwrap() {
                Event::Busy(_) => "busy",
                Event::Changed => "changed",
                Event::Misnamed(files) => {
                    assert_eq!(files, [root.join("without")]);
                    "misnamed"
                }
                Event::Error(_) => "error",
                Event::Damaged(e) | Event::NoBackup(e) => panic!("{e}"),
            });
        }
        assert_eq!(told, ["busy", "changed", "misnamed", "error"]);
        assert!(library::known(&conn, &root.join("a.png")).unwrap());
    }

    /// A library that can't be written is tried less and less often, till the user changes something.
    #[test]
    fn a_scan_that_goes_on_failing_is_tried_less_often() {
        let d = TempDir::new("scanner-broken");
        let (db, root) = (d.path().join("l/library.db"), d.path().join("Pictures"));
        std::fs::create_dir_all(&root).unwrap();
        let conn = library::open(&db).unwrap();
        library::add_root(&conn, &root).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER broken BEFORE INSERT ON folders BEGIN SELECT RAISE(ABORT, 'broken'); END",
        )
        .unwrap();
        let (scanner, events) = Scanner::start(db);
        let mut errors = 0;
        let mut next_scan = || loop {
            match events.recv_blocking().unwrap() {
                Event::Busy(true) => return Instant::now(),
                Event::Error(_) => errors += 1,
                _ => {}
            }
        };
        let starts: Vec<Instant> = (0..4).map(|_| next_scan()).collect();
        let waits: Vec<Duration> = starts.windows(2).map(|w| w[1] - w[0]).collect();
        for (wait, times) in waits.iter().zip([1, 2, 4]) {
            assert!(*wait >= TRY_AGAIN * times, "{waits:?}");
        }
        // The next wait would be 8 times as long.
        scanner.send(Command::AddRoot(root));
        let (asked, start) = (Instant::now(), next_scan());
        assert!(start - asked < SETTLE + TRY_AGAIN * 2, "{:?}", start - asked);
        assert!(next_scan() - start < TRY_AGAIN * 4, "from the beginning again");
        assert_eq!(errors, 2, "said once, and once after that");
    }

    /// A disk that is plugged in while Apertiph runs: its pictures show without being asked for, and
    /// so do those added to it later.
    #[test]
    fn a_disk_that_comes_back_is_scanned_and_watched() {
        let d = TempDir::new("scanner-away");
        let (db, root, away) = (d.path().join("l/library.db"), d.path().join("Disk"), d.path().join("away"));
        std::fs::create_dir_all(&root).unwrap();
        let picture =
            |p: &Path, seed: u8| image::RgbImage::from_pixel(8, 8, image::Rgb([seed; 3])).save(p).unwrap();
        picture(&root.join("a.png"), 1);
        library::add_root(&library::open(&db).unwrap(), &root).unwrap();
        std::fs::rename(&root, &away).unwrap();
        let (scanner, _events) = Scanner::start(db.clone());
        let conn = library::open(&db).unwrap();
        let shows = |p: &Path| {
            let start = std::time::Instant::now();
            while !library::known(&conn, p).unwrap() {
                assert!(start.elapsed() < Duration::from_secs(20), "{} doesn't show", p.display());
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        std::thread::sleep(SETTLE * 2); // scanned while it is away
        std::fs::rename(&away, &root).unwrap();
        shows(&root.join("a.png"));
        picture(&root.join("b.png"), 2);
        shows(&root.join("b.png"));

        // A folder that is only empty is watched as any other.
        let empty = d.path().join("Empty");
        std::fs::create_dir(&empty).unwrap();
        scanner.send(Command::AddRoot(empty.clone()));
        std::thread::sleep(SETTLE * 2);
        picture(&empty.join("c.png"), 3);
        shows(&empty.join("c.png"));
        // The day's backup came by itself, after the first scan.
        assert_eq!(library::backup::list(&db).len(), 1);
    }

    /// Another program has the library locked for longer than a scan waits: what was to be
    /// scanned isn't forgotten.
    #[test]
    fn a_scan_that_failed_is_done_later() {
        let d = TempDir::new("scanner-locked");
        let (db, root) = (d.path().join("l/library.db"), d.path().join("Pictures"));
        std::fs::create_dir_all(&root).unwrap();
        image::RgbImage::new(8, 8).save(root.join("a.png")).unwrap();
        let conn = library::open(&db).unwrap();
        library::add_root(&conn, &root).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (_scanner, events) = Scanner::start(db);
        let wait_for = |wanted: fn(&Event) -> bool| {
            let start = std::time::Instant::now();
            while !events.try_recv().is_ok_and(|e| wanted(&e)) {
                assert!(start.elapsed() < Duration::from_secs(20), "it didn't come");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait_for(|e| matches!(e, Event::Error(_)));
        conn.execute_batch("COMMIT").unwrap();
        wait_for(|e| matches!(e, Event::Changed));
        assert!(library::known(&conn, &root.join("a.png")).unwrap());
    }

    /// A film is recorded in a library folder, or something large is copied there: it changes all the
    /// time, and the pictures that come meanwhile show all the same.
    #[test]
    fn a_file_that_goes_on_changing_holds_up_nothing_else() {
        let d = TempDir::new("scanner-film");
        let (db, root) = (d.path().join("l/library.db"), d.path().join("Pictures"));
        std::fs::create_dir_all(&root).unwrap();
        let conn = library::open(&db).unwrap();
        library::add_root(&conn, &root).unwrap();
        let (_scanner, _events) = Scanner::start(db);
        std::thread::sleep(SETTLE * 2);
        image::RgbImage::new(8, 8).save(root.join("a.png")).unwrap();
        let mut film = std::fs::File::create(root.join("film.mkv")).unwrap();
        let start = Instant::now();
        while !library::known(&conn, &root.join("a.png")).unwrap() {
            assert!(start.elapsed() < Duration::from_secs(10), "it doesn't show");
            std::io::Write::write_all(&mut film, b"more").unwrap();
            std::thread::sleep(SETTLE / 8);
        }
    }
}
