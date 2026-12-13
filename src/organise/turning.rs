//! Turning files for good (see `turn`), off the main thread, with a toast that can undo it.

use super::*;
use crate::{thumbs, turn};

impl Organiser {
    /// Turns `files` by `by` quarter turns clockwise. `viewer`: see `Change::Turned`.
    pub fn turn(self: &Rc<Self>, files: Vec<PathBuf>, by: u32, viewer: Option<u64>) {
        self.turn_with(files, by, viewer, None);
    }

    /// Undo: turns back, saying `undone` instead of what was turned (and keeping nothing).
    pub(super) fn turn_quietly(self: &Rc<Self>, files: Vec<PathBuf>, by: u32, undone: String) {
        self.turn_with(files, by, None, Some(undone));
    }

    fn turn_with(self: &Rc<Self>, files: Vec<PathBuf>, by: u32, viewer: Option<u64>, undone: Option<String>) {
        let by = by % 4;
        if by == 0 || files.is_empty() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let work = files.clone();
            let results = gio::spawn_blocking(move || {
                let cache = thumbs::Cache::default();
                work.into_iter()
                    .map(|p| {
                        let r = turn::turn_file(&p, by);
                        if r.is_ok() {
                            cache.forget(&p);
                        }
                        (p, r)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_else(|_| {
                files.into_iter().map(|p| (p, Err(turn::Error::Picture("Snaps stumbled".into())))).collect()
            });
            if let Some(o) = weak.upgrade() {
                o.turned(results, by, viewer, undone);
            }
        });
    }

    fn turned(
        self: &Rc<Self>,
        results: Vec<(PathBuf, Result<turn::How, turn::Error>)>,
        by: u32,
        viewer: Option<u64>,
        undone: Option<String>,
    ) {
        let mut done = vec![];
        let mut failed = vec![];
        let mut first_error = None;
        let (mut trimmed, mut tagged) = (0, 0);
        for (p, r) in results {
            match r {
                Ok(how) => {
                    trimmed += (how == turn::How::Trimmed) as usize;
                    tagged += (how == turn::How::Tag) as usize;
                    done.push(p);
                }
                Err(e) => {
                    first_error.get_or_insert_with(|| format!("Couldn't rotate “{}”: {e}", name_of(&p)));
                    failed.push(p);
                }
            }
        }
        let way = match by {
            1 => "right",
            2 => "180°",
            _ => "left",
        };
        let what = if done.len() == 1 { format!("“{}”", name_of(&done[0])) } else { count(done.len()) };
        let mut text = format!("Rotated {what} {way}");
        let one = done.len() == 1;
        match trimmed {
            0 => {}
            _ if one => text.push_str(", a few pixels trimmed off an edge"),
            n => text.push_str(&format!(", {n} trimmed by a few pixels")),
        }
        match tagged {
            0 => {}
            _ if one => text.push_str(", by its orientation tag (some apps ignore it)"),
            n => text.push_str(&format!(", {n} by orientation tag only (some apps ignore it)")),
        }
        match (done.is_empty(), first_error, undone) {
            (true, Some(e), _) => self.tell(&e),
            (false, Some(e), Some(u)) => self.tell(&format!("{u}. {e}")),
            (false, None, Some(u)) => self.tell(&u),
            (false, Some(e), None) => {
                self.tell_done(&format!("{text}. {e}"), undo::Step::Rotate { files: done.clone(), by });
            }
            (false, None, None) => self.tell_done(&text, undo::Step::Rotate { files: done.clone(), by }),
            (true, None, _) => {}
        }
        self.changed(Change::Turned { done, failed, by, viewer });
    }
}
