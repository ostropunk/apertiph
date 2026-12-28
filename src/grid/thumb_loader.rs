//! Making thumbnails on worker threads, on half the cores: those where the grid is scrolled to
//! first, then down, then up; at most `KEEP_THUMBS` kept as textures.

use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

/// Large thumbnails (256 px), or x-large on a screen scaled 2× or more.
pub(super) fn thumb_size() -> thumbs::Size {
    let scale = gdk::Display::default()
        .map(|d| {
            let m = d.monitors();
            (0..m.n_items())
                .filter_map(|i| m.item(i).and_downcast::<gdk::Monitor>())
                .map(|m| m.scale())
                .fold(1.0, f64::max)
        })
        .unwrap_or(1.0);
    if scale >= 2.0 { thumbs::Size::XLarge } else { thumbs::Size::Large }
}
/// Thumbnails kept in memory (each up to 256 KB, 1 MB x-large).
pub(super) const KEEP_THUMBS: usize = 600;

/// A picture's quick edits, if it has any.
pub(super) type EditsOf = Option<Arc<library::SavedEdits>>;

/// A thumbnail that was made, and what of: it may be old by the time it comes.
pub(super) struct Thumb {
    pub path: PathBuf,
    pub image: Result<RgbaImage, String>,
    /// The turns the picture had when it was read.
    pub turns: Turns,
    pub edits: EditsOf,
}

/// A thumbnail that is asked for.
#[derive(Clone)]
struct Wish {
    path: PathBuf,
    /// The picture's place in the grid.
    pos: u32,
    edits: EditsOf,
}

type Queue = Arc<(Mutex<Vec<Wish>>, Condvar)>;

/// Makes thumbnails on a few threads, nearest to where the grid is scrolled first. (GTK's grid
/// binds up to about 960 cells at once, not only those on screen: all of them ask.)
pub(super) struct ThumbLoader {
    queue: Queue,
    wanted: Arc<Mutex<HashSet<PathBuf>>>,
    /// The first place in the grid on screen, about.
    at: Arc<AtomicU32>,
}

/// Which to make next: from `at` down, then from `at` up.
fn next_index(q: &[Wish], at: u32) -> Option<usize> {
    let key = |pos: u32| if pos >= at { (0, pos - at) } else { (1, at - pos) };
    (0..q.len()).min_by_key(|&i| key(q[i].pos))
}

/// What a lock holds, also after a thread that had it stopped by a fault.
fn locked<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

impl ThumbLoader {
    pub(super) fn start(turn_log: &TurnLog) -> (ThumbLoader, async_channel::Receiver<Thumb>) {
        let queue: Queue = Arc::default();
        let wanted: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        let at: Arc<AtomicU32> = Arc::default();
        let (tx, rx) = async_channel::unbounded();
        let size = thumb_size();
        let n = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(2, 8));
        for i in 0..n {
            let (queue, wanted, tx, at) = (queue.clone(), wanted.clone(), tx.clone(), at.clone());
            let turn_log = turn_log.clone();
            std::thread::Builder::new()
                .name(format!("apertiph-thumbs-{i}"))
                .spawn(move || {
                    let cache = thumbs::Cache::default();
                    loop {
                        let Wish { path, edits, .. } = {
                            let (lock, cv) = &*queue;
                            let mut q = locked(lock);
                            loop {
                                // Those no longer wanted (scrolled past, another folder) go.
                                {
                                    let w = locked(&wanted);
                                    q.retain(|wish| w.contains(&wish.path));
                                }
                                if let Some(i) = next_index(&q, at.load(Ordering::Relaxed)) {
                                    break q.swap_remove(i);
                                }
                                q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        if !locked(&wanted).contains(&path) {
                            continue;
                        }
                        // A fault in reading one picture doesn't take the thread with it.
                        let (image, turns) = turn_log.read(&path, || {
                            let make = std::panic::AssertUnwindSafe(|| match &edits {
                                Some(edits) => thumbs::with_edits(&path, edits, size),
                                None => cache.get(&path, size),
                            });
                            std::panic::catch_unwind(make)
                                .unwrap_or_else(|_| Err(t!("viewer.decoder_stopped")))
                        });
                        if tx.send_blocking(Thumb { path, image, turns, edits }).is_err() {
                            return;
                        }
                    }
                })
                .expect("a thumbnail thread");
        }
        (ThumbLoader { queue, wanted, at }, rx)
    }

    /// A thumbnail for the picture at `pos` in the grid, with these edits.
    pub(super) fn request(&self, path: &Path, pos: u32, edits: EditsOf) {
        let new = locked(&self.wanted).insert(path.to_path_buf());
        let (lock, cv) = &*self.queue;
        let mut q = locked(lock);
        let wish = Wish { path: path.to_path_buf(), pos, edits };
        match q.iter_mut().find(|w| w.path == path) {
            Some(asked) => *asked = wish,
            None if new => q.push(wish),
            None => return, // being made right now
        }
        cv.notify_one();
    }

    /// The grid is scrolled to about `pos`.
    pub(super) fn scrolled_to(&self, pos: u32) {
        self.at.store(pos, Ordering::Relaxed);
    }

    pub(super) fn cancel(&self, path: &Path) {
        locked(&self.wanted).remove(path);
    }

    pub(super) fn done(&self, path: &Path) {
        locked(&self.wanted).remove(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_below_first_then_above() {
        let wish = |&pos: &u32| Wish { path: PathBuf::from(pos.to_string()), pos, edits: None };
        let q: Vec<Wish> = [5, 40, 12, 9, 30].iter().map(wish).collect();
        let order = |at| {
            let mut q = q.clone();
            let mut out = vec![];
            while let Some(i) = next_index(&q, at) {
                out.push(q.swap_remove(i).pos);
            }
            out
        };
        assert_eq!(order(0), [5, 9, 12, 30, 40]);
        assert_eq!(order(10), [12, 30, 40, 9, 5]);
    }
}
