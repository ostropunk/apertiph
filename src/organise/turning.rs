//! Turning files for good (see `turn`), off the main thread, with a toast that can undo it.

use super::*;
use crate::{thumbs, turn};

/// How a file was turned, its fingerprint before and after, and its turns after that.
type Turned = Result<(turn::How, (String, String), Turns), turn::Error>;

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
        self.turn_begins(&files);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let (work, all) = (files.clone(), files.clone());
            let Some(o) = weak.upgrade() else { return };
            let (log, edited) = (o.turn_log.clone(), library::edited_pictures(&o.conn));
            drop(o);
            let results = gio::spawn_blocking(move || {
                let cache = thumbs::Cache::default();
                // All of a file is read only if it has edits to turn with it.
                let print_of = |p: &PathBuf| match &edited {
                    Ok(edited) if !edited.contains(p) => String::new(),
                    _ => library::whole_fingerprint_now(p),
                };
                work.into_iter()
                    .map(|p| {
                        let (r, after) = log.turn(&p, by, || {
                            let before = print_of(&p);
                            let how = turn::turn_file(&p, by)?;
                            cache.forget(&p);
                            Ok((how, (before, print_of(&p))))
                        });
                        (p, r.map(|(how, prints)| (how, prints, after)))
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_else(|_| {
                files.into_iter().map(|p| (p, Err(turn::Error::Picture(t!("error.stumbled"))))).collect()
            });
            if let Some(o) = weak.upgrade() {
                o.turned(results, by, viewer, undone);
                o.turn_ended(&all);
            }
        });
    }

    fn turned(
        self: &Rc<Self>,
        results: Vec<(PathBuf, Turned)>,
        by: u32,
        viewer: Option<u64>,
        undone: Option<String>,
    ) {
        let (mut done, mut after) = (vec![], vec![]);
        let mut failed = vec![];
        let mut first_error = None;
        let (mut trimmed, mut tagged) = (0, 0);
        for (p, r) in results {
            match r {
                Ok((how, prints, turns)) => {
                    if let Err(e) = self.turn_edits(&p, by, how, prints) {
                        first_error
                            .get_or_insert_with(|| t!("edit.couldnt_turn", name = name_of(&p), error = e));
                    }
                    trimmed += matches!(how, turn::How::Trimmed { .. }) as usize;
                    tagged += (how == turn::How::Tag) as usize;
                    done.push(p);
                    after.push(turns);
                }
                Err(e) => {
                    first_error.get_or_insert_with(|| t!("rotate.couldnt", name = name_of(&p), error = e));
                    failed.push(p);
                }
            }
        }
        let way = match by {
            1 => "right",
            2 => "half",
            _ => "left",
        };
        let mut text = match done.len() {
            1 => t!(&format!("rotate.{way}_one"), name = name_of(&done[0])),
            n => tn!(&format!("rotate.{way}_many"), n),
        };
        let one = done.len() == 1;
        match trimmed {
            0 => {}
            _ if one => text = t!("rotate.and", text = text, more = t!("rotate.trimmed_one")),
            n => text = t!("rotate.and", text = text, more = tn!("rotate.trimmed_many", n)),
        }
        match tagged {
            0 => {}
            _ if one => text = t!("rotate.and", text = text, more = t!("rotate.tagged_one")),
            n => text = t!("rotate.and", text = text, more = tn!("rotate.tagged_many", n)),
        }
        match (done.is_empty(), first_error, undone) {
            (true, Some(e), _) => self.tell(&e),
            (false, Some(e), Some(u)) => self.tell(&t!("sentence.then", text = u, more = e)),
            (false, None, Some(u)) => self.tell(&u),
            (false, Some(e), None) => {
                self.tell_done(
                    &t!("sentence.then", text = text, more = e),
                    undo::Step::Rotate { files: done.clone(), by },
                );
            }
            (false, None, None) => {
                self.tell_done(&text, undo::Step::Rotate { files: done.clone(), by });
            }
            (true, None, _) => {}
        }
        self.changed(Change::Turned { done, after, failed, by, viewer });
    }
}
