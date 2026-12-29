//! Turning files for good (see `turn`), off the main thread, with a toast that can undo it.

use super::*;
use apertiph_core::{thumbnails, turn};

/// How a file was turned, its fingerprint before and after, and how far it has been turned in all.
type TurnResult = Result<(turn::TurnMethod, (String, String), Turns), turn::Error>;

impl Organiser {
    /// Turns `files` clockwise. `showing_id`: see `Change::Turned`.
    pub fn turn_files(self: &Rc<Self>, files: Vec<PathBuf>, quarter_turns: u32, showing_id: Option<u64>) {
        self.turn_and_report(files, quarter_turns, showing_id, None);
    }

    /// For Undo: turns the files back. Says `undone_text` instead of what was turned, and adds nothing to the
    /// Undo list.
    pub(super) fn undo_turn(self: &Rc<Self>, files: Vec<PathBuf>, quarter_turns: u32, undone_text: String) {
        self.turn_and_report(files, quarter_turns, None, Some(undone_text));
    }

    fn turn_and_report(
        self: &Rc<Self>,
        files: Vec<PathBuf>,
        quarter_turns: u32,
        showing_id: Option<u64>,
        undone_text: Option<String>,
    ) {
        let quarter_turns = quarter_turns % 4;
        if quarter_turns == 0 || files.is_empty() {
            return;
        }
        self.add_busy_files(&files);
        self.run_to_end(|organiser| async move {
            let (files_to_turn, all_files) = (files.clone(), files.clone());
            // Wait until edits that were saved just before are in the library.
            let _ = organiser.writer.run(|_| Ok(())).await;
            let (turn_log, edited_pictures) =
                (organiser.turn_log.clone(), library::edited_pictures(&organiser.conn));
            let results = gio::spawn_blocking(move || {
                let thumbnail_cache = thumbnails::Cache::default();
                // The fingerprint needs the whole file, so read it only for pictures with edits, which need
                // it.
                let fingerprint_of = |path: &PathBuf| match &edited_pictures {
                    Ok(edited_pictures) if !edited_pictures.contains(path) => String::new(),
                    _ => library::whole_file_fingerprint(path),
                };
                files_to_turn
                    .into_iter()
                    .map(|path| {
                        let (result, turns_after) = turn_log.turn_and_log(&path, quarter_turns, || {
                            let fingerprint_before = fingerprint_of(&path);
                            let turn_method = turn::turn_file(&path, quarter_turns)?;
                            thumbnail_cache.remove_thumbnails(&path);
                            Ok((turn_method, (fingerprint_before, fingerprint_of(&path))))
                        });
                        (
                            path,
                            result
                                .map(|(turn_method, fingerprints)| (turn_method, fingerprints, turns_after)),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_else(|_| {
                files
                    .into_iter()
                    .map(|path| (path, Err(turn::Error::BadPicture(t!("error.stumbled")))))
                    .collect()
            });
            let edit_errors = organiser.turn_edits(&results, quarter_turns).await;
            organiser.report_turn_results(results, edit_errors, quarter_turns, showing_id, undone_text);
            organiser.write_edits_sidecars(&all_files, None);
            organiser.release_busy_files(&all_files);
        });
    }

    /// Turns the quick edits of files that were turned. Returns the error for each file where that failed.
    async fn turn_edits(
        &self,
        results: &[(PathBuf, TurnResult)],
        quarter_turns: u32,
    ) -> std::collections::HashMap<PathBuf, String> {
        let has_edits = |path: &PathBuf| !matches!(library::edits_of(&self.conn, path), Ok(None));
        let edited_files: Vec<(PathBuf, turn::TurnMethod, (String, String))> = results
            .iter()
            .filter(|(path, _)| has_edits(path))
            .filter_map(|(path, result)| {
                result
                    .as_ref()
                    .ok()
                    .map(|(turn_method, fingerprints, _)| (path.clone(), *turn_method, fingerprints.clone()))
            })
            .collect();
        if edited_files.is_empty() {
            return Default::default();
        }
        let paths: Vec<PathBuf> = edited_files.iter().map(|(path, ..)| path.clone()).collect();
        let turn_all_edits = move |conn: &Connection| {
            let turn_edits_of_file = |(path, turn_method, fingerprints): (PathBuf, _, _)| {
                editing::turn_saved_edits(conn, &path, quarter_turns, turn_method, fingerprints)
                    .err()
                    .map(|e| (path, e))
            };
            Ok(edited_files.into_iter().filter_map(turn_edits_of_file).collect())
        };
        self.writer.run(turn_all_edits).await.unwrap_or_else(|e: rusqlite::Error| {
            paths.into_iter().map(|path| (path, e.to_string())).collect()
        })
    }

    fn report_turn_results(
        self: &Rc<Self>,
        results: Vec<(PathBuf, TurnResult)>,
        mut edit_errors: std::collections::HashMap<PathBuf, String>,
        quarter_turns: u32,
        showing_id: Option<u64>,
        undone_text: Option<String>,
    ) {
        let (mut turned, mut turns_after) = (vec![], vec![]);
        let mut failed = vec![];
        let mut first_error = None;
        let (mut trimmed_count, mut orientation_tag_count) = (0, 0);
        for (path, result) in results {
            match result {
                Ok((turn_method, _, turns)) => {
                    if let Some(e) = edit_errors.remove(&path) {
                        first_error
                            .get_or_insert_with(|| t!("edit.couldnt_turn", name = name_of(&path), error = e));
                    }
                    trimmed_count += matches!(turn_method, turn::TurnMethod::Trimmed { .. }) as usize;
                    orientation_tag_count += (turn_method == turn::TurnMethod::OrientationTag) as usize;
                    turned.push(path);
                    turns_after.push(turns);
                }
                Err(e) => {
                    first_error.get_or_insert_with(|| t!("rotate.couldnt", name = name_of(&path), error = e));
                    failed.push(path);
                }
            }
        }
        let direction = match quarter_turns {
            1 => "right",
            2 => "half",
            _ => "left",
        };
        let mut text = match turned.len() {
            1 => t!(&format!("rotate.{direction}_one"), name = name_of(&turned[0])),
            count => tn!(&format!("rotate.{direction}_many"), count),
        };
        let is_single_file = turned.len() == 1;
        match trimmed_count {
            0 => {}
            _ if is_single_file => text = t!("rotate.and", text = text, more = t!("rotate.trimmed_one")),
            count => text = t!("rotate.and", text = text, more = tn!("rotate.trimmed_many", count)),
        }
        match orientation_tag_count {
            0 => {}
            _ if is_single_file => text = t!("rotate.and", text = text, more = t!("rotate.tagged_one")),
            count => text = t!("rotate.and", text = text, more = tn!("rotate.tagged_many", count)),
        }
        match (turned.is_empty(), first_error, undone_text) {
            (true, Some(e), _) => self.tell_user(&e),
            (false, Some(e), Some(undone_text)) => {
                self.tell_user(&t!("sentence.then", text = undone_text, more = e))
            }
            (false, None, Some(undone_text)) => self.tell_user(&undone_text),
            (false, Some(e), None) => {
                self.tell_user_with_undo(
                    &t!("sentence.then", text = text, more = e),
                    undo::UndoStep::Turned { files: turned.clone(), quarter_turns },
                );
            }
            (false, None, None) => {
                self.tell_user_with_undo(
                    &text,
                    undo::UndoStep::Turned { files: turned.clone(), quarter_turns },
                );
            }
            (true, None, _) => {}
        }
        self.emit_change(Change::Turned { turned, turns_after, failed, quarter_turns, showing_id });
    }
}
