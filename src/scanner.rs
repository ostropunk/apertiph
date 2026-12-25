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

/// How often to look whether a library folder that isn't there has come back.
const LOOK_AGAIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });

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
                // Watches the library's folders that are there; gives those that aren't, or are
                // empty (`away`: those it gave before).
                let mut rewatch = |conn: &rusqlite::Connection, away: &HashSet<PathBuf>| {
                    let roots: HashSet<PathBuf> =
                        library::roots(conn).unwrap_or_default().into_iter().collect();
                    let now_away: HashSet<PathBuf> =
                        roots.iter().filter(|r| library::is_away(r)).cloned().collect();
                    if let Some(w) = watcher.as_mut() {
                        // One that is back is another folder than the one watched: its disk's.
                        for old in watched.iter().filter(|r| !roots.contains(*r) || away.contains(*r)) {
                            let _ = w.unwatch(old);
                        }
                        watched.retain(|r| roots.contains(r) && !away.contains(r));
                        for new in &roots {
                            if !watched.contains(new) && w.watch(new, RecursiveMode::Recursive).is_ok() {
                                watched.insert(new.clone());
                            }
                        }
                    }
                    now_away
                };
                let mut away = rewatch(&conn, &HashSet::new());
                let mut pending: Option<(bool, HashSet<PathBuf>)> = Some((false, HashSet::new()));
                let mut failed = false;
                loop {
                    let cmd = if pending.is_some() {
                        match rx.recv_timeout(if failed { TRY_AGAIN } else { SETTLE }) {
                            Ok(c) => Some(c),
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    } else if !away.is_empty() {
                        // Its disk may be plugged in at any time, and nothing tells of that.
                        match rx.recv_timeout(LOOK_AGAIN) {
                            Ok(c) => Some(c),
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                if away.iter().any(|r| !library::is_away(r)) {
                                    away = rewatch(&conn, &away);
                                    pending = Some((false, HashSet::new()));
                                }
                                continue;
                            }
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
                            away = rewatch(&conn, &away);
                            let _ = etx.send_blocking(Event::Changed);
                            pending.get_or_insert_with(|| (false, HashSet::new()));
                        }
                        Some(Command::RemoveRoot(path)) => {
                            if let Err(e) = library::remove_root(&conn, &path) {
                                let _ = etx.send_blocking(Event::Error(e.to_string()));
                            }
                            away = rewatch(&conn, &away);
                            let _ = etx.send_blocking(Event::Changed);
                        }
                        None => {
                            let (full, force) = pending.take().unwrap_or_default();
                            away = rewatch(&conn, &away);
                            let _ = etx.send_blocking(Event::Busy(true));
                            let t = std::time::Instant::now();
                            match library::scan_with(&conn, full, &force) {
                                Ok(r) => {
                                    failed = false;
                                    gtk::glib::g_debug!(
                                        "snaps",
                                        "scan in {} ms: {r:?}",
                                        t.elapsed().as_millis()
                                    );
                                    if r.changed() {
                                        let _ = etx.send_blocking(Event::Changed);
                                    }
                                    if !r.misnamed.is_empty() {
                                        let _ = etx.send_blocking(Event::Misnamed(r.misnamed));
                                    }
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
    use std::path::Path;

    /// A disk that is plugged in while Snaps runs: its pictures show without being asked for, and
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
