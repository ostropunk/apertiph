//! Making thumbnails on worker threads: the latest asked first, on half the cores; at most
//! `KEEP_THUMBS` kept as textures.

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

pub(super) type ThumbResult = (PathBuf, Result<RgbaImage, String>);

/// Makes thumbnails on a few threads, newest request first (the rows just scrolled to).
pub(super) struct ThumbLoader {
    queue: Arc<(Mutex<Vec<PathBuf>>, Condvar)>,
    wanted: Arc<Mutex<HashSet<PathBuf>>>,
}

impl ThumbLoader {
    pub(super) fn start() -> (ThumbLoader, async_channel::Receiver<ThumbResult>) {
        let queue: Arc<(Mutex<Vec<PathBuf>>, Condvar)> = Arc::default();
        let wanted: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        let (tx, rx) = async_channel::unbounded();
        let size = thumb_size();
        let n = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(2, 8));
        for i in 0..n {
            let (queue, wanted, tx) = (queue.clone(), wanted.clone(), tx.clone());
            std::thread::Builder::new()
                .name(format!("snaps-thumbs-{i}"))
                .spawn(move || {
                    let cache = thumbs::Cache::default();
                    loop {
                        let path = {
                            let (lock, cv) = &*queue;
                            let mut q = lock.lock().unwrap();
                            loop {
                                if let Some(p) = q.pop() {
                                    break p;
                                }
                                q = cv.wait(q).unwrap();
                            }
                        };
                        if !wanted.lock().unwrap().contains(&path) {
                            continue;
                        }
                        let res = cache.get(&path, size);
                        if tx.send_blocking((path, res)).is_err() {
                            return;
                        }
                    }
                })
                .expect("a thumbnail thread");
        }
        (ThumbLoader { queue, wanted }, rx)
    }

    pub(super) fn request(&self, path: &Path) {
        if self.wanted.lock().unwrap().insert(path.to_path_buf()) {
            let (lock, cv) = &*self.queue;
            lock.lock().unwrap().push(path.to_path_buf());
            cv.notify_one();
        }
    }

    pub(super) fn cancel(&self, path: &Path) {
        self.wanted.lock().unwrap().remove(path);
    }

    pub(super) fn done(&self, path: &Path) {
        self.wanted.lock().unwrap().remove(path);
    }
}
