//! With the setting on: ratings and tags go into the pictures' XMP sidecars too, after each change,
//! and quick edits into an SVG file next to the picture.

use super::*;

/// Which of a picture's sidecars is to be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum SidecarKind {
    Marks,
    Edits,
}

/// Pictures (their ids), and which sidecar of each.
pub(super) type DueSidecars = Vec<(i64, SidecarKind)>;

fn due_sidecars(picture_ids: Vec<i64>, kind: SidecarKind) -> DueSidecars {
    picture_ids.into_iter().map(|picture_id| (picture_id, kind)).collect()
}

/// The result of writing sidecars.
#[derive(Default)]
struct SidecarWriteResult {
    /// A message for each sidecar that couldn't be written.
    errors: Vec<String>,
    /// The sidecars whose pictures weren't at the path in the library.
    pictures_not_found: DueSidecars,
}

/// Writes these sidecars, one after the other. Just before each, it reads the picture's marks or edits and
/// its path from the library. So after two quick changes the older one can't be written last, and a picture
/// that was renamed meanwhile gets no sidecar at its old name.
fn write_sidecars_blocking(conn: &Connection, sidecars: DueSidecars) -> SidecarWriteResult {
    let mut result = SidecarWriteResult::default();
    for (picture_id, kind) in sidecars {
        let _file_guard = fsx::lock_file_changes();
        let write_result = match library::path_and_marks(conn, picture_id) {
            Ok(Some((path, marks))) if path.is_file() => write_sidecar(conn, &path, &marks, kind),
            Ok(Some(_)) => {
                result.pictures_not_found.push((picture_id, kind));
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(e) => Err(e.to_string()),
        };
        result.errors.extend(write_result.err().map(|error| match kind {
            SidecarKind::Marks => t!("marks.couldnt_write_sidecar", error = error),
            SidecarKind::Edits => t!("edit.couldnt_write_sidecar", error = error),
        }));
    }
    result
}

fn write_sidecar(
    conn: &Connection,
    path: &Path,
    marks: &library::Marks,
    kind: SidecarKind,
) -> Result<(), String> {
    match kind {
        SidecarKind::Marks => apertiph_core::xmp::update_sidecar(path, marks.rating, &marks.tags),
        SidecarKind::Edits => {
            let edits = library::edits_of(conn, path).map_err(|e| e.to_string())?;
            apertiph_core::edits::update_sidecar(path, edits.as_ref())
        }
    }
    .map_err(|e| e.to_string())
}

impl Organiser {
    /// Changes marks of the pictures at `paths` (see `change_library`), then writes them into the sidecars.
    /// `on_result` returns the id of the change: if a sidecar can't be written, the message about it offers
    /// to undo that change.
    pub(super) fn change_marks<T: Send + 'static>(
        self: &Rc<Self>,
        paths: Vec<PathBuf>,
        change: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
        on_result: impl FnOnce(&Rc<Self>, rusqlite::Result<T>) -> Option<undo::ChangeId> + 'static,
    ) {
        // Get the pictures' ids in the same step: their files may be renamed before the sidecars are written.
        let change_and_ids =
            move |conn: &Connection| Ok((change(conn)?, library::picture_ids(conn, &paths)?));
        self.change_library(change_and_ids, move |organiser, result| match result {
            Ok((value, picture_ids)) => {
                let change_id = on_result(organiser, Ok(value));
                organiser.write_sidecars(due_sidecars(picture_ids, SidecarKind::Marks), change_id);
            }
            Err(e) => {
                on_result(organiser, Err(e));
            }
        });
    }

    /// Writes the edits' sidecars of the pictures at `paths`, after their quick edits changed.
    pub(super) fn write_edits_sidecars(
        self: &Rc<Self>,
        paths: &[PathBuf],
        change_id: Option<undo::ChangeId>,
    ) {
        if !apertiph_core::settings::writes_sidecars() {
            return;
        }
        let picture_ids = library::picture_ids(&self.conn, paths).unwrap_or_default();
        self.write_sidecars(due_sidecars(picture_ids, SidecarKind::Edits), change_id);
    }

    /// Writes these sidecars off the main thread. The user is told only of a failure. The message then offers
    /// to undo `change_id`, the change they are written for.
    fn write_sidecars(self: &Rc<Self>, mut sidecars: DueSidecars, change_id: Option<undo::ChangeId>) {
        if sidecars.is_empty() || !apertiph_core::settings::writes_sidecars() {
            return;
        }
        self.run_to_end(|organiser| async move {
            while !sidecars.is_empty() {
                let write_files = move || match library::TABLES.open_to_read(&library::default_path()) {
                    Ok(conn) => write_sidecars_blocking(&conn, sidecars),
                    Err(e) => {
                        SidecarWriteResult { errors: vec![e.to_string()], ..SidecarWriteResult::default() }
                    }
                };
                let after_panic = |_| SidecarWriteResult {
                    errors: vec![t!("error.stumbled")],
                    ..SidecarWriteResult::default()
                };
                let result = gio::spawn_blocking(write_files).await.unwrap_or_else(after_panic);
                if let Some(e) = result.errors.first() {
                    organiser.tell_problem_with_change(e, change_id);
                }
                // These pictures were renamed meanwhile. If the library already has the new path, write them
                // now; else `write_due_sidecars` does it later.
                let is_file_there = |(picture_id, _): &(i64, SidecarKind)| {
                    let path_and_marks = library::path_and_marks(&organiser.conn, *picture_id).ok().flatten();
                    path_and_marks.is_some_and(|(path, _)| path.is_file())
                };
                let (ready_to_write, still_waiting): (DueSidecars, DueSidecars) =
                    result.pictures_not_found.into_iter().partition(is_file_there);
                organiser.due_sidecars.borrow_mut().extend(still_waiting);
                sidecars = ready_to_write;
            }
        });
    }

    /// The library has caught up with the files: the sidecars that waited for that are written.
    pub(super) fn write_due_sidecars(self: &Rc<Self>) {
        let sidecars = self.due_sidecars.take();
        self.write_sidecars(sidecars.into_iter().collect(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// While a sidecar waits to be written, its picture is rated again and renamed. The sidecar gets the last
    /// rating and the new name, and there is none at the old name.
    #[test]
    fn a_sidecar_has_the_last_marks_and_the_last_name() {
        let temp_dir = TempDir::new("sidecar-turn");
        let library_path = temp_dir.path().join("library.db");
        let conn = library::open(&library_path).unwrap();
        let folder = temp_dir.path().join("Pictures");
        let (old_path, new_path) = (folder.join("a.png"), folder.join("b.png"));
        std::fs::create_dir(&folder).unwrap();
        image::RgbImage::new(3, 2).save(&old_path).unwrap();
        library::add_root(&conn, &folder).unwrap();
        library::scan_with(&conn, true, &Default::default()).unwrap();
        let rate = |path: &Path, rating| library::set_rating(&conn, &[path.to_path_buf()], rating).unwrap();
        rate(&old_path, 1);
        let sidecars = due_sidecars(
            library::picture_ids(&conn, std::slice::from_ref(&old_path)).unwrap(),
            SidecarKind::Marks,
        );

        let file_guard = fsx::lock_file_changes();
        let (thread_library_path, thread_sidecars) = (library_path.clone(), sidecars.clone());
        let writer_thread = std::thread::spawn(move || {
            write_sidecars_blocking(&library::open(&thread_library_path).unwrap(), thread_sidecars)
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        rate(&old_path, 5);
        std::fs::rename(&old_path, &new_path).unwrap();
        drop(file_guard);
        // The library doesn't know the new name yet: nothing is written at the old one.
        let result = writer_thread.join().unwrap();
        assert_eq!((result.pictures_not_found, result.errors), (sidecars.clone(), vec![]));
        assert!(!apertiph_core::xmp::sidecar_path(&old_path).exists());

        library::record_move(&conn, &old_path, &new_path).unwrap();
        assert!(write_sidecars_blocking(&conn, sidecars).pictures_not_found.is_empty());
        let xmp_text = std::fs::read_to_string(apertiph_core::xmp::sidecar_path(&new_path)).unwrap();
        assert!(xmp_text.contains("xmp:Rating=\"5\"") || xmp_text.contains("<xmp:Rating>5<"), "{xmp_text}");
        assert!(!apertiph_core::xmp::sidecar_path(&old_path).exists());
    }
}
