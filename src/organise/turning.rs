//! Turning files for good (see `turn`), off the main thread, with a toast that can undo it.

use super::*;
use crate::{thumbs, turn};

impl Organiser {
    /// Turns `files` by `by` quarter turns clockwise. `viewer`: see `Change::Turned`.
    pub fn turn(self: &Rc<Self>, files: Vec<PathBuf>, by: u32, viewer: Option<u64>) {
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
                o.turned(results, by, viewer);
            }
        });
    }

    fn turned(
        self: &Rc<Self>,
        results: Vec<(PathBuf, Result<turn::How, turn::Error>)>,
        by: u32,
        viewer: Option<u64>,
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
                    first_error.get_or_insert_with(|| format!("Couldn't turn “{}”: {e}", name_of(&p)));
                    failed.push(p);
                }
            }
        }
        let way = match by {
            1 => "right",
            2 => "round",
            _ => "left",
        };
        let what = if done.len() == 1 { format!("“{}”", name_of(&done[0])) } else { count(done.len()) };
        let mut text = format!("Turned {what} {way}");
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
        match (done.is_empty(), first_error) {
            (true, Some(e)) => self.tell(&e),
            (false, Some(e)) => {
                self.tell_undo(&format!("{text}. {e}"), done.clone(), by);
            }
            (false, None) => self.tell_undo(&text, done.clone(), by),
            (true, None) => {}
        }
        if !done.is_empty() {
            *self.last_turn.borrow_mut() = Some((done.clone(), by));
        }
        self.changed(Change::Turned { done, failed, by, viewer });
    }

    /// Turns back what was turned last.
    pub fn undo_turn(self: &Rc<Self>) {
        match self.last_turn.borrow_mut().take() {
            Some((files, by)) => self.turn(files, 4 - by, None),
            None => self.tell("Nothing to undo"),
        }
    }

    /// Says what was turned, with Undo: turning it back.
    fn tell_undo(self: &Rc<Self>, text: &str, done: Vec<PathBuf>, by: u32) {
        let toast = adw::Toast::builder()
            .title(glib::markup_escape_text(text))
            .button_label("Undo")
            .timeout(5)
            .build();
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(o) = weak.upgrade() {
                o.last_turn.borrow_mut().take();
                o.turn(done.clone(), 4 - by, None);
            }
        });
        self.toasts.add_toast(toast);
        self.window.upcast_ref::<gtk::Widget>().announce(text, gtk::AccessibleAnnouncementPriority::Medium);
    }
}
