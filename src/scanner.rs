//! Keeps the library up to date in the background: scans when asked and when the folders change.

use std::collections::HashSet;
use std::path::{Component, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use notify::{RecursiveMode, Watcher};

use crate::library;

pub enum Command {
    Scan { full: bool, force: Vec<PathBuf> },
    AddRoot(PathBuf),
    RemoveRoot(PathBuf),
}

pub enum Event {
    Busy(bool),
    Changed,
    /// New pictures without the ending their contents call for: Repair is offered.
    Misnamed(Vec<std::path::PathBuf>),
    Error(String),
}

#[derive(Clone)]
pub struct Scanner {
    tx: mpsc::Sender<Command>,
}

/// Wait this long after a change in the folders before scanning, so a copy of many files is
/// one scan.
const SETTLE: Duration = Duration::from_millis(800);

/// Wait this long after a scan that failed (another program has the library locked).
const TRY_AGAIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

fn hidden(p: &std::path::Path) -> bool {
    p.components().any(|c| matches!(c, Component::Normal(n) if n.to_string_lossy().starts_with('.')))
}

impl Scanner {
    /// Starts the worker on its own thread, with its own connection to the library at `db`.
    pub fn start(db: PathBuf) -> (Scanner, async_channel::Receiver<Event>) {
        let (tx, rx) = mpsc::channel::<Command>();
        let (etx, erx) = async_channel::unbounded();
        let wtx = tx.clone();
        std::thread::Builder::new()
            .name("snaps-scanner".into())
            .spawn(move || {
                let conn = match library::open(&db) {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = etx.send_blocking(Event::Error(e.to_string()));
                        return;
                    }
                };
                // Changes in the folders become scans of the folders they happened in.
                let watcher_tx = wtx.clone();
                let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                    let Ok(ev) = res else { return };
                    if ev.kind.is_access() {
                        return;
                    }
                    let force: Vec<PathBuf> = ev
                        .paths
                        .iter()
                        .filter(|p| !hidden(p))
                        .filter_map(|p| p.parent().map(Into::into))
                        .collect();
                    if !force.is_empty() {
                        let _ = watcher_tx.send(Command::Scan { full: false, force });
                    }
                })
                .ok();
                let mut watched: HashSet<PathBuf> = HashSet::new();
                let mut rewatch = |conn: &rusqlite::Connection| {
                    let roots: HashSet<PathBuf> =
                        library::roots(conn).unwrap_or_default().into_iter().collect();
                    if let Some(w) = watcher.as_mut() {
                        for gone in watched.difference(&roots) {
                            let _ = w.unwatch(gone);
                        }
                        for new in roots.difference(&watched) {
                            let _ = w.watch(new, RecursiveMode::Recursive);
                        }
                    }
                    watched = roots;
                };
                rewatch(&conn);
                let mut pending: Option<(bool, HashSet<PathBuf>)> = Some((false, HashSet::new()));
                let mut failed = false;
                loop {
                    let cmd = if pending.is_some() {
                        match rx.recv_timeout(if failed { TRY_AGAIN } else { SETTLE }) {
                            Ok(c) => Some(c),
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    } else {
                        match rx.recv() {
                            Ok(c) => Some(c),
                            Err(_) => return,
                        }
                    };
                    match cmd {
                        Some(Command::Scan { full, force }) => {
                            let p = pending.get_or_insert_with(|| (false, HashSet::new()));
                            p.0 |= full;
                            p.1.extend(force);
                        }
                        Some(Command::AddRoot(path)) => {
                            if let Err(e) = library::add_root(&conn, &path) {
                                let _ = etx.send_blocking(Event::Error(e.to_string()));
                            }
                            rewatch(&conn);
                            let _ = etx.send_blocking(Event::Changed);
                            pending.get_or_insert_with(|| (false, HashSet::new()));
                        }
                        Some(Command::RemoveRoot(path)) => {
                            if let Err(e) = library::remove_root(&conn, &path) {
                                let _ = etx.send_blocking(Event::Error(e.to_string()));
                            }
                            rewatch(&conn);
                            let _ = etx.send_blocking(Event::Changed);
                        }
                        None => {
                            let (full, force) = pending.take().unwrap_or_default();
                            let _ = etx.send_blocking(Event::Busy(true));
                            let t = std::time::Instant::now();
                            let mut r = library::ScanReport::default();
                            let result = library::scan_telling(&conn, full, &force, &mut r);
                            gtk::glib::g_debug!("snaps", "scan in {} ms: {r:?}", t.elapsed().as_millis());
                            // Also after a scan that failed: some of it may be in the library.
                            if r.changed() {
                                let _ = etx.send_blocking(Event::Changed);
                            }
                            if !r.misnamed.is_empty() {
                                let _ = etx.send_blocking(Event::Misnamed(r.misnamed));
                            }
                            match result {
                                Ok(()) => {
                                    failed = false;
                                }
                                // What was asked for is still to be done; said once.
                                Err(e) => {
                                    pending = Some((full, force));
                                    if !std::mem::replace(&mut failed, true) {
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
            });
        }
        assert_eq!(told, ["busy", "changed", "misnamed", "error"]);
        assert!(library::known(&conn, &root.join("a.png")).unwrap());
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
}
