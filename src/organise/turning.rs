//! Turning files for good (see `turn`), off the main thread, with a toast that can undo it.

use super::*;
use apertiph_core::{thumbs, turn};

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
        self.run_to_end(|o| async move {
            let (work, all) = (files.clone(), files.clone());
            // (Edits asked to be kept just before are, first.)
            let _ = o.writer.run(|_| Ok(())).await;
            let (log, edited) = (o.turn_log.clone(), library::edited_pictures(&o.conn));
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
            let edits = o.turn_edits(&results, by).await;
            o.turned(results, edits, by, viewer, undone);
            o.write_edits_sidecars(&all, None);
            o.turn_ended(&all);
        });
    }

    /// The files were turned: their quick edits turn too. Gives why, for each where that failed.
    async fn turn_edits(
        &self,
        turned: &[(PathBuf, Turned)],
        by: u32,
    ) -> std::collections::HashMap<PathBuf, String> {
        let has_edits = |p: &PathBuf| !matches!(library::edits(&self.conn, p), Ok(None));
        let with_edits: Vec<(PathBuf, turn::How, (String, String))> = turned
            .iter()
            .filter(|(p, _)| has_edits(p))
            .filter_map(|(p, r)| r.as_ref().ok().map(|(how, prints, _)| (p.clone(), *how, prints.clone())))
            .collect();
        if with_edits.is_empty() {
            return Default::default();
        }
        let paths: Vec<PathBuf> = with_edits.iter().map(|(p, ..)| p.clone()).collect();
        let turn_all = move |c: &Connection| {
            let turn = |(p, how, prints): (PathBuf, _, _)| {
                editing::turn_edits(c, &p, by, how, prints).err().map(|e| (p, e))
            };
            Ok(with_edits.into_iter().filter_map(turn).collect())
        };
        self.writer
            .run(turn_all)
            .await
            .unwrap_or_else(|e: rusqlite::Error| paths.into_iter().map(|p| (p, e.to_string())).collect())
    }

    fn turned(
        self: &Rc<Self>,
        results: Vec<(PathBuf, Turned)>,
        mut edits_not_turned: std::collections::HashMap<PathBuf, String>,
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
                Ok((how, _, turns)) => {
                    if let Some(e) = edits_not_turned.remove(&p) {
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
