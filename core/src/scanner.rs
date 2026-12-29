//! Keeps the library up to date in the background: scans when asked and when the folders change.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tiph::watch::{FOLDER_CHECK_INTERVAL, Failures, FolderWatcher, MAX_SCAN_DELAY, SCAN_DELAY};

use crate::library;

pub enum ScannerCommand {
    /// Scan the library. `is_full`: look into every folder. `forced_folders`: look into these even if their
    /// dates are the same.
    Scan {
        is_full: bool,
        forced_folders: Vec<PathBuf>,
    },
    AddRoot(PathBuf),
    RemoveRoot(PathBuf),
    /// The library was replaced (by a backup): everything is looked at again.
    LibraryReplaced,
}

pub enum ScannerEvent {
    Scanning(bool),
    LibraryChanged,
    /// New pictures whose names lack the ending that fits their contents. The window offers to repair them.
    Misnamed(Vec<std::path::PathBuf>),
    Error(String),
    /// The library file is damaged or gone. There is no more scanning until it is replaced.
    LibraryDamaged(String),
    /// The daily backup couldn't be made.
    BackupFailed(String),
}

#[derive(Clone)]
pub struct Scanner {
    command_sender: mpsc::Sender<ScannerCommand>,
}

/// How often to check whether the daily backup is due.
const BACKUP_CHECK_INTERVAL: Duration = Duration::from_secs(3600);

/// Watches the library's folders, and the pictures outside them.
fn update_watched_folders(folder_watcher: &mut FolderWatcher, conn: &rusqlite::Connection) {
    let roots = library::roots(conn).unwrap_or_default().into_iter().collect();
    folder_watcher.set_watched(roots, library::outside_pictures(conn).unwrap_or_default());
}

impl Scanner {
    /// Starts the scanner on a thread of its own, with its own connection to the library.
    pub fn start(library_file: PathBuf) -> (Scanner, async_channel::Receiver<ScannerEvent>) {
        let (command_sender, command_receiver) = mpsc::channel::<ScannerCommand>();
        let (event_sender, event_receiver) = async_channel::unbounded();
        let scan_sender = command_sender.clone();
        std::thread::Builder::new()
            .name("apertiph-scanner".into())
            .spawn(move || {
                let conn = match library::open(&library_file) {
                    Ok(conn) => conn,
                    Err(e) => {
                        let is_damaged = library::backup::is_damage(&e);
                        let event =
                            if is_damaged { ScannerEvent::LibraryDamaged } else { ScannerEvent::Error };
                        let _ = event_sender.send_blocking(event(e.to_string()));
                        return;
                    }
                };
                let mut is_damaged = false;
                let tell_damage = |error: String| {
                    let _ = event_sender.send_blocking(ScannerEvent::LibraryDamaged(error));
                };
                if let Err(e) = library::backup::check(&conn) {
                    is_damaged = e.is_damage();
                    if is_damaged {
                        tell_damage(e.to_string());
                    }
                }
                let mut next_backup_check = Instant::now();
                let mut has_told_backup_failed = false;
                if let Err(e) = library::forget_unmarked_outside(&conn) {
                    glib::g_warning!("apertiph", "library: {e}");
                }
                // Changes in the folders become scans of the folders they happened in.
                let watcher_sender = scan_sender.clone();
                let mut folder_watcher = FolderWatcher::start(move |forced_folders| {
                    let _ = watcher_sender.send(ScannerCommand::Scan { is_full: false, forced_folders });
                });
                update_watched_folders(&mut folder_watcher, &conn);
                let mut pending_scan: Option<(bool, HashSet<PathBuf>)> = Some((false, HashSet::new()));
                let mut failures = Failures::default();
                // Since when there is something to scan.
                let mut waiting_since: Option<Instant> = None;
                loop {
                    if pending_scan.is_none() {
                        waiting_since = None;
                    }
                    // (Not before the first scan, so that the backup has what that scan finds.)
                    if pending_scan.is_none() && !is_damaged && Instant::now() >= next_backup_check {
                        next_backup_check = Instant::now() + BACKUP_CHECK_INTERVAL;
                        match library::TABLES.make_daily_backup(&conn, &library_file) {
                            Ok(new_backup) => {
                                if let Some(backup) = new_backup {
                                    glib::g_debug!("apertiph", "backup {}", backup.path.display());
                                }
                                has_told_backup_failed = false;
                            }
                            Err(e) if e.is_damage() => {
                                is_damaged = true;
                                tell_damage(e.to_string());
                            }
                            Err(e) => {
                                if !has_told_backup_failed {
                                    let _ =
                                        event_sender.send_blocking(ScannerEvent::BackupFailed(e.to_string()));
                                }
                                has_told_backup_failed = true;
                            }
                        }
                    }
                    let command = if is_damaged {
                        match command_receiver.recv() {
                            Ok(command) => Some(command),
                            Err(_) => return,
                        }
                    } else if pending_scan.is_some() {
                        let waited = waiting_since.get_or_insert_with(Instant::now).elapsed();
                        let settle_time = SCAN_DELAY.min(MAX_SCAN_DELAY.saturating_sub(waited));
                        match command_receiver
                            .recv_timeout(failures.time_to_next_try().unwrap_or(settle_time))
                        {
                            Ok(command) => Some(command),
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    } else if !folder_watcher.away().is_empty() {
                        // A folder is away. Its disk may be plugged in at any time, and no event
                        // says so: look now and then.
                        match command_receiver.recv_timeout(FOLDER_CHECK_INTERVAL) {
                            Ok(command) => Some(command),
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                if folder_watcher.is_one_back() {
                                    update_watched_folders(&mut folder_watcher, &conn);
                                    pending_scan = Some((false, HashSet::new()));
                                }
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    } else {
                        match command_receiver
                            .recv_timeout(next_backup_check.saturating_duration_since(Instant::now()))
                        {
                            Ok(command) => Some(command),
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    };
                    match command {
                        Some(ScannerCommand::LibraryReplaced) => {
                            is_damaged = false;
                            update_watched_folders(&mut folder_watcher, &conn);
                            pending_scan = Some((true, HashSet::new()));
                            failures = Failures::default();
                        }
                        // (`LibraryReplaced` starts a scan of everything later.)
                        Some(ScannerCommand::Scan { .. }) if is_damaged => {}
                        Some(ScannerCommand::Scan { is_full, forced_folders }) => {
                            let scan = pending_scan.get_or_insert_with(|| (false, HashSet::new()));
                            scan.0 |= is_full;
                            scan.1.extend(forced_folders);
                            failures.bring_retry_forward();
                        }
                        Some(ScannerCommand::AddRoot(path)) => {
                            if let Err(e) = library::add_root(&conn, &path) {
                                let _ = event_sender.send_blocking(ScannerEvent::Error(e.to_string()));
                            }
                            update_watched_folders(&mut folder_watcher, &conn);
                            let _ = event_sender.send_blocking(ScannerEvent::LibraryChanged);
                            pending_scan.get_or_insert_with(|| (false, HashSet::new()));
                            failures = Failures::default();
                        }
                        Some(ScannerCommand::RemoveRoot(path)) => {
                            if let Err(e) = library::remove_root(&conn, &path) {
                                let _ = event_sender.send_blocking(ScannerEvent::Error(e.to_string()));
                            }
                            update_watched_folders(&mut folder_watcher, &conn);
                            let _ = event_sender.send_blocking(ScannerEvent::LibraryChanged);
                            failures = Failures::default();
                        }
                        None => {
                            let (is_full, forced_folders) = pending_scan.take().unwrap_or_default();
                            update_watched_folders(&mut folder_watcher, &conn);
                            let _ = event_sender.send_blocking(ScannerEvent::Scanning(true));
                            let start = std::time::Instant::now();
                            let mut report = library::ScanReport::default();
                            let result =
                                library::scan_into_report(&conn, is_full, &forced_folders, &mut report);
                            glib::g_debug!(
                                "apertiph",
                                "scan in {} ms: {report:?}",
                                start.elapsed().as_millis()
                            );
                            // Also after a scan that failed: some of it may be in the library.
                            if report.has_changes() {
                                let _ = event_sender.send_blocking(ScannerEvent::LibraryChanged);
                            }
                            if !report.misnamed.is_empty() {
                                let _ = event_sender.send_blocking(ScannerEvent::Misnamed(report.misnamed));
                            }
                            match result {
                                Ok(()) => {
                                    failures = Failures::default();
                                    // A picture outside the library's folders was found elsewhere.
                                    if report.moved > 0 {
                                        update_watched_folders(&mut folder_watcher, &conn);
                                    }
                                }
                                Err(e) if library::backup::is_damage(&e) => {
                                    is_damaged = true;
                                    tell_damage(e.to_string());
                                }
                                // The scan is still to be done. The error is reported only the first time.
                                Err(e) => {
                                    pending_scan = Some((is_full, forced_folders));
                                    if failures.add() {
                                        let _ =
                                            event_sender.send_blocking(ScannerEvent::Error(e.to_string()));
                                    }
                                }
                            }
                            let _ = event_sender.send_blocking(ScannerEvent::Scanning(false));
                        }
                    }
                }
            })
            .expect("a thread for the scanner");
        (Scanner { command_sender }, event_receiver)
    }

    pub fn send(&self, command: ScannerCommand) {
        let _ = self.command_sender.send(command);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::path::Path;
    use tiph::watch::RETRY_DELAY;

    /// The pictures come first, then something goes wrong: the window is told of them, with the offer
    /// to repair a name. The next scan finds nothing new.
    #[test]
    fn what_a_failed_scan_found_is_told() {
        let temp_dir = TempDir::new("scanner-half");
        let (library_file, root) = (temp_dir.path().join("l/library.db"), temp_dir.path().join("Pictures"));
        std::fs::create_dir_all(&root).unwrap();
        let save_picture = |name: &str| {
            let image = image::RgbImage::new(8, 8);
            image.save_with_format(root.join(name), image::ImageFormat::Png).unwrap();
        };
        save_picture("a.png");
        save_picture("without");
        let conn = library::open(&library_file).unwrap();
        library::add_root(&conn, &root).unwrap();
        // The last thing a scan does.
        conn.execute_batch(
            "INSERT INTO pictures (path, folder, size, mtime, fingerprint, added, missing_since)
                VALUES ('/gone/b.png', '/gone', 1, 1, 'x', 1, 1);
             CREATE TRIGGER broken BEFORE DELETE ON pictures BEGIN SELECT RAISE(ABORT, 'broken'); END;",
        )
        .unwrap();
        let (_scanner, events) = Scanner::start(library_file);
        let mut event_names = vec![];
        while !event_names.ends_with(&["error"]) {
            event_names.push(match events.recv_blocking().unwrap() {
                ScannerEvent::Scanning(_) => "busy",
                ScannerEvent::LibraryChanged => "changed",
                ScannerEvent::Misnamed(files) => {
                    assert_eq!(files, [root.join("without")]);
                    "misnamed"
                }
                ScannerEvent::Error(_) => "error",
                ScannerEvent::LibraryDamaged(e) | ScannerEvent::BackupFailed(e) => panic!("{e}"),
            });
        }
        assert_eq!(event_names, ["busy", "changed", "misnamed", "error"]);
        assert!(library::is_in_library(&conn, &root.join("a.png")).unwrap());
    }

    /// A library that can't be written is tried less and less often, till the user changes something.
    #[test]
    fn a_scan_that_goes_on_failing_is_tried_less_often() {
        let temp_dir = TempDir::new("scanner-broken");
        let (library_file, root) = (temp_dir.path().join("l/library.db"), temp_dir.path().join("Pictures"));
        std::fs::create_dir_all(&root).unwrap();
        let conn = library::open(&library_file).unwrap();
        library::add_root(&conn, &root).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER broken BEFORE INSERT ON folders BEGIN SELECT RAISE(ABORT, 'broken'); END",
        )
        .unwrap();
        let (scanner, events) = Scanner::start(library_file);
        let mut error_count = 0;
        let mut next_scan = || loop {
            match events.recv_blocking().unwrap() {
                ScannerEvent::Scanning(true) => return Instant::now(),
                ScannerEvent::Error(_) => error_count += 1,
                _ => {}
            }
        };
        let starts: Vec<Instant> = (0..4).map(|_| next_scan()).collect();
        let waits: Vec<Duration> = starts.windows(2).map(|pair| pair[1] - pair[0]).collect();
        for (wait, times) in waits.iter().zip([1, 2, 4]) {
            assert!(*wait >= RETRY_DELAY * times, "{waits:?}");
        }
        // The next wait would be 8 times as long.
        scanner.send(ScannerCommand::AddRoot(root));
        let (asked_at, started_at) = (Instant::now(), next_scan());
        assert!(started_at - asked_at < SCAN_DELAY + RETRY_DELAY * 2, "{:?}", started_at - asked_at);
        assert!(next_scan() - started_at < RETRY_DELAY * 4, "from the beginning again");
        assert_eq!(error_count, 2, "said once, and once after that");
    }

    /// A disk that is plugged in while Apertiph runs: its pictures show without being asked for, and
    /// so do those added to it later.
    #[test]
    fn a_disk_that_comes_back_is_scanned_and_watched() {
        let temp_dir = TempDir::new("scanner-away");
        let (library_file, root, away) = (
            temp_dir.path().join("l/library.db"),
            temp_dir.path().join("Disk"),
            temp_dir.path().join("away"),
        );
        std::fs::create_dir_all(&root).unwrap();
        let save_picture = |path: &Path, seed: u8| {
            image::RgbImage::from_pixel(8, 8, image::Rgb([seed; 3])).save(path).unwrap()
        };
        save_picture(&root.join("a.png"), 1);
        library::add_root(&library::open(&library_file).unwrap(), &root).unwrap();
        std::fs::rename(&root, &away).unwrap();
        let (scanner, _events) = Scanner::start(library_file.clone());
        let conn = library::open(&library_file).unwrap();
        let wait_until_shown = |path: &Path| {
            let start = std::time::Instant::now();
            while !library::is_in_library(&conn, path).unwrap() {
                assert!(start.elapsed() < Duration::from_secs(20), "{} doesn't show", path.display());
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        std::thread::sleep(SCAN_DELAY * 2); // scanned while it is away
        std::fs::rename(&away, &root).unwrap();
        wait_until_shown(&root.join("a.png"));
        save_picture(&root.join("b.png"), 2);
        wait_until_shown(&root.join("b.png"));

        // A folder that is only empty is watched as any other.
        let empty_folder = temp_dir.path().join("Empty");
        std::fs::create_dir(&empty_folder).unwrap();
        scanner.send(ScannerCommand::AddRoot(empty_folder.clone()));
        std::thread::sleep(SCAN_DELAY * 2);
        save_picture(&empty_folder.join("c.png"), 3);
        wait_until_shown(&empty_folder.join("c.png"));
        // The day's backup came by itself, after the first scan.
        assert_eq!(library::backup::list(&library_file).len(), 1);
    }

    /// Another program has the library locked for longer than a scan waits: what was to be
    /// scanned isn't forgotten.
    #[test]
    fn a_scan_that_failed_is_done_later() {
        let temp_dir = TempDir::new("scanner-locked");
        let (library_file, root) = (temp_dir.path().join("l/library.db"), temp_dir.path().join("Pictures"));
        std::fs::create_dir_all(&root).unwrap();
        image::RgbImage::new(8, 8).save(root.join("a.png")).unwrap();
        let conn = library::open(&library_file).unwrap();
        library::add_root(&conn, &root).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (_scanner, events) = Scanner::start(library_file);
        let wait_for = |is_wanted: fn(&ScannerEvent) -> bool| {
            let start = std::time::Instant::now();
            while !events.try_recv().is_ok_and(|event| is_wanted(&event)) {
                assert!(start.elapsed() < Duration::from_secs(20), "it didn't come");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait_for(|event| matches!(event, ScannerEvent::Error(_)));
        conn.execute_batch("COMMIT").unwrap();
        wait_for(|event| matches!(event, ScannerEvent::LibraryChanged));
        assert!(library::is_in_library(&conn, &root.join("a.png")).unwrap());
    }

    /// A film is recorded in a library folder, or something large is copied there: it changes all the
    /// time, and the pictures that come meanwhile show all the same.
    #[test]
    fn a_file_that_goes_on_changing_holds_up_nothing_else() {
        let temp_dir = TempDir::new("scanner-film");
        let (library_file, root) = (temp_dir.path().join("l/library.db"), temp_dir.path().join("Pictures"));
        std::fs::create_dir_all(&root).unwrap();
        let conn = library::open(&library_file).unwrap();
        library::add_root(&conn, &root).unwrap();
        let (_scanner, _events) = Scanner::start(library_file);
        std::thread::sleep(SCAN_DELAY * 2);
        image::RgbImage::new(8, 8).save(root.join("a.png")).unwrap();
        let mut film = std::fs::File::create(root.join("film.mkv")).unwrap();
        let start = Instant::now();
        while !library::is_in_library(&conn, &root.join("a.png")).unwrap() {
            assert!(start.elapsed() < Duration::from_secs(10), "it doesn't show");
            std::io::Write::write_all(&mut film, b"more").unwrap();
            std::thread::sleep(SCAN_DELAY / 8);
        }
    }
}
