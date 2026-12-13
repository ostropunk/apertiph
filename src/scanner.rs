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
                let mut conn = match library::open(&db) {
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
                loop {
                    let cmd = if pending.is_some() {
                        match rx.recv_timeout(SETTLE) {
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
                            match library::scan_with(&mut conn, full, &force) {
                                Ok(r) => {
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
                                Err(e) => {
                                    let _ = etx.send_blocking(Event::Error(e.to_string()));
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
