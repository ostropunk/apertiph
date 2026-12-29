//! Makes thumbnails on threads of their own, one for every second core. First come those where the grid is
//! scrolled to, then those further down, then those above.

use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

/// The size to make thumbnails in: large (256 px), or x-large (512 px) if a screen is scaled 2× or more.
pub(super) fn thumbnail_size() -> thumbnails::Size {
    let scale = gdk::Display::default()
        .map(|display| {
            let monitors = display.monitors();
            (0..monitors.n_items())
                .filter_map(|i| monitors.item(i).and_downcast::<gdk::Monitor>())
                .map(|monitor| monitor.scale())
                .fold(1.0, f64::max)
        })
        .unwrap_or(1.0);
    if scale >= 2.0 { thumbnails::Size::XLarge } else { thumbnails::Size::Large }
}
/// How many thumbnails the grid keeps in memory (each up to 256 KB, x-large 1 MB).
pub(super) const MAX_KEPT_THUMBNAILS: usize = 600;

/// A picture's quick edits, if it has any.
pub(super) type PictureEdits = Option<Arc<library::SavedEdits>>;

/// A thumbnail that was made, with the turns and the edits the picture had then: they may have changed by the
/// time it gets to the grid.
pub(super) struct MadeThumbnail {
    pub path: PathBuf,
    pub image: Result<RgbaImage, String>,
    /// The turns the picture had when it was read.
    pub turns: Turns,
    pub edits: PictureEdits,
}

/// A thumbnail that is asked for.
#[derive(Clone)]
struct ThumbnailRequest {
    path: PathBuf,
    /// The picture's place in the grid.
    position: u32,
    edits: PictureEdits,
}

type RequestQueue = Arc<(Mutex<Vec<ThumbnailRequest>>, Condvar)>;

/// Makes thumbnails on a few threads. The order matters: GTK's grid fills up to about 960 cells at once, not
/// only those on the screen, and each of them asks for a thumbnail.
pub(super) struct ThumbnailLoader {
    queue: RequestQueue,
    wanted_paths: Arc<Mutex<HashSet<PathBuf>>>,
    /// About where in the grid's list the part on the screen starts.
    first_visible_position: Arc<AtomicU32>,
}

/// The index of the request to do next: the nearest from `first_visible_position` on, else the nearest before
/// it.
fn next_request_index(requests: &[ThumbnailRequest], first_visible_position: u32) -> Option<usize> {
    let distance = |position: u32| {
        if position >= first_visible_position {
            (0, position - first_visible_position)
        } else {
            (1, first_visible_position - position)
        }
    };
    (0..requests.len()).min_by_key(|&i| distance(requests[i].position))
}

impl ThumbnailLoader {
    pub(super) fn start(turn_log: &TurnLog) -> (ThumbnailLoader, async_channel::Receiver<MadeThumbnail>) {
        let queue: RequestQueue = Arc::default();
        let wanted_paths: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        let first_visible_position: Arc<AtomicU32> = Arc::default();
        let (sender, receiver) = async_channel::unbounded();
        let size = thumbnail_size();
        let thread_count =
            std::thread::available_parallelism().map_or(2, |core_count| (core_count.get() / 2).clamp(2, 8));
        for i in 0..thread_count {
            let (queue, wanted_paths, sender, first_visible_position) =
                (queue.clone(), wanted_paths.clone(), sender.clone(), first_visible_position.clone());
            let turn_log = turn_log.clone();
            std::thread::Builder::new()
                .name(format!("apertiph-thumbs-{i}"))
                .spawn(move || {
                    let cache = thumbnails::Cache::default();
                    loop {
                        let ThumbnailRequest { path, edits, .. } = {
                            let (requests_lock, request_added) = &*queue;
                            let mut requests = apertiph_core::fsx::lock(requests_lock);
                            loop {
                                // Drop the requests that no cell needs any more (scrolled past, another
                                // folder).
                                {
                                    let wanted_paths = apertiph_core::fsx::lock(&wanted_paths);
                                    requests.retain(|request| wanted_paths.contains(&request.path));
                                }
                                if let Some(i) = next_request_index(
                                    &requests,
                                    first_visible_position.load(Ordering::Relaxed),
                                ) {
                                    break requests.swap_remove(i);
                                }
                                requests = request_added.wait(requests).unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        if !apertiph_core::fsx::lock(&wanted_paths).contains(&path) {
                            continue;
                        }
                        // A fault in reading one picture doesn't take the thread with it.
                        let (image, turns) = turn_log.read_between_turns(&path, || {
                            let make_thumbnail = std::panic::AssertUnwindSafe(|| match &edits {
                                Some(edits) => thumbnails::make_with_edits(&path, edits, size),
                                None => cache.get_or_make(&path, size),
                            });
                            std::panic::catch_unwind(make_thumbnail)
                                .unwrap_or_else(|_| Err(t!("viewer.decoder_stopped")))
                        });
                        if sender.send_blocking(MadeThumbnail { path, image, turns, edits }).is_err() {
                            return;
                        }
                    }
                })
                .expect("a thumbnail thread");
        }
        (ThumbnailLoader { queue, wanted_paths, first_visible_position }, receiver)
    }

    /// Asks for a thumbnail of the picture at `position` in the grid, with these edits.
    pub(super) fn request(&self, path: &Path, position: u32, edits: PictureEdits) {
        let is_newly_wanted = apertiph_core::fsx::lock(&self.wanted_paths).insert(path.to_path_buf());
        let (requests_lock, request_added) = &*self.queue;
        let mut requests = apertiph_core::fsx::lock(requests_lock);
        let request = ThumbnailRequest { path: path.to_path_buf(), position, edits };
        match requests.iter_mut().find(|request| request.path == path) {
            Some(waiting_request) => *waiting_request = request,
            None if is_newly_wanted => requests.push(request),
            None => return, // being made right now
        }
        request_added.notify_one();
    }

    /// Says that the grid is scrolled to about `position`.
    pub(super) fn set_first_visible_position(&self, position: u32) {
        self.first_visible_position.store(position, Ordering::Relaxed);
    }

    pub(super) fn cancel(&self, path: &Path) {
        apertiph_core::fsx::lock(&self.wanted_paths).remove(path);
    }

    pub(super) fn mark_done(&self, path: &Path) {
        apertiph_core::fsx::lock(&self.wanted_paths).remove(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_below_first_then_above() {
        let to_request = |&position: &u32| ThumbnailRequest {
            path: PathBuf::from(position.to_string()),
            position,
            edits: None,
        };
        let requests: Vec<ThumbnailRequest> = [5, 40, 12, 9, 30].iter().map(to_request).collect();
        let request_order = |first_visible_position| {
            let mut requests = requests.clone();
            let mut positions = vec![];
            while let Some(i) = next_request_index(&requests, first_visible_position) {
                positions.push(requests.swap_remove(i).position);
            }
            positions
        };
        assert_eq!(request_order(0), [5, 9, 12, 30, 40]);
        assert_eq!(request_order(10), [12, 30, 40, 9, 5]);
    }
}
