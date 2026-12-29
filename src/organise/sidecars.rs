//! With the setting on: ratings and tags go into the pictures' XMP sidecars too, after each change,
//! and quick edits into an SVG file next to the picture.

use super::*;

/// Which of a picture's sidecars is to be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Sidecar {
    Marks,
    Edits,
}

/// Pictures (their ids), and which sidecar of each.
pub(super) type Due = Vec<(i64, Sidecar)>;

fn due(pictures: Vec<i64>, which: Sidecar) -> Due {
    pictures.into_iter().map(|id| (id, which)).collect()
}

/// What came of writing sidecars.
#[derive(Default)]
struct Written {
    /// What to tell of each that failed.
    errors: Vec<String>,
    /// Those whose pictures weren't where the library has them.
    not_there: Due,
}

/// Writes these sidecars, one after the other: the marks or edits that the library has by
/// then, next to the file where it is by then. (Of two changes soon after each other, the one that
/// is written last must not be the older; and a picture renamed meanwhile has no sidecar left at
/// its old name.)
fn write_all(conn: &Connection, due: Due) -> Written {
    let mut written = Written::default();
    for (id, which) in due {
        let _alone = fsx::change_files();
        let done = match library::place_and_marks(conn, id) {
            Ok(Some((path, marks))) if path.is_file() => write_one(conn, &path, &marks, which),
            Ok(Some(_)) => {
                written.not_there.push((id, which));
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(e) => Err(e.to_string()),
        };
        written.errors.extend(done.err().map(|error| match which {
            Sidecar::Marks => t!("marks.couldnt_write_sidecar", error = error),
            Sidecar::Edits => t!("edit.couldnt_write_sidecar", error = error),
        }));
    }
    written
}

fn write_one(conn: &Connection, path: &Path, marks: &library::Marks, which: Sidecar) -> Result<(), String> {
    match which {
        Sidecar::Marks => apertiph_core::xmp::write(path, marks.rating, &marks.tags),
        Sidecar::Edits => {
            let edits = library::edits(conn, path).map_err(|e| e.to_string())?;
            apertiph_core::edits::write_sidecar(path, edits.as_ref())
        }
    }
    .map_err(|e| e.to_string())
}

impl Organiser {
    /// Changes marks of the pictures at `paths` (see `write`), then writes them into the sidecars.
    /// `after` gives the id of the change, whose Undo is told with a sidecar that failed.
    pub(super) fn write_marks<T: Send + 'static>(
        self: &Rc<Self>,
        paths: Vec<PathBuf>,
        change: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
        after: impl FnOnce(&Rc<Self>, rusqlite::Result<T>) -> Option<undo::ChangeId> + 'static,
    ) {
        // Their ids at once: their names can be others when this is done.
        let change = move |c: &Connection| Ok((change(c)?, library::ids_of(c, &paths)?));
        self.write(change, move |o, done| match done {
            Ok((done, pictures)) => {
                let change = after(o, Ok(done));
                o.write_sidecars(due(pictures, Sidecar::Marks), change);
            }
            Err(e) => {
                after(o, Err(e));
            }
        });
    }

    /// The quick edits of the pictures at `paths` changed: so do their sidecars.
    pub(super) fn write_edits_sidecars(self: &Rc<Self>, paths: &[PathBuf], change: Option<undo::ChangeId>) {
        if !apertiph_core::settings::sidecars() {
            return;
        }
        let pictures = library::ids_of(&self.conn, paths).unwrap_or_default();
        self.write_sidecars(due(pictures, Sidecar::Edits), change);
    }

    /// Writes these sidecars, off the main thread; only a failure is told, with the Undo of the change
    /// they are written for.
    fn write_sidecars(self: &Rc<Self>, mut left: Due, change: Option<undo::ChangeId>) {
        if left.is_empty() || !apertiph_core::settings::sidecars() {
            return;
        }
        self.run_to_end(|o| async move {
            while !left.is_empty() {
                let write = move || match library::TABLES.open_to_read(&library::default_path()) {
                    Ok(conn) => write_all(&conn, left),
                    Err(e) => Written { errors: vec![e.to_string()], ..Written::default() },
                };
                let stumbled = |_| Written { errors: vec![t!("error.stumbled")], ..Written::default() };
                let written = gio::spawn_blocking(write).await.unwrap_or_else(stumbled);
                if let Some(e) = written.errors.first() {
                    o.tell_trouble(e, change);
                }
                // Renamed meanwhile: again, if the library knows the new name by now, else when it
                // does.
                let is_there = |(id, _): &(i64, Sidecar)| {
                    let place = library::place_and_marks(&o.conn, *id).ok().flatten();
                    place.is_some_and(|(path, _)| path.is_file())
                };
                let (now, later): (Due, Due) = written.not_there.into_iter().partition(is_there);
                o.sidecars_due.borrow_mut().extend(later);
                left = now;
            }
        });
    }

    /// The library has caught up with the files: the sidecars that waited for that are written.
    pub(super) fn write_due_sidecars(self: &Rc<Self>) {
        let due = self.sidecars_due.take();
        self.write_sidecars(due.into_iter().collect(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// While a sidecar waits for its turn, the picture is rated again and renamed: what is written
    /// has the last rating, at the new name, and there is nothing at the old one.
    #[test]
    fn a_sidecar_has_the_last_marks_and_the_last_name() {
        let d = TempDir::new("sidecar-turn");
        let db = d.path().join("library.db");
        let conn = library::open(&db).unwrap();
        let dir = d.path().join("Pictures");
        let (a, b) = (dir.join("a.png"), dir.join("b.png"));
        std::fs::create_dir(&dir).unwrap();
        image::RgbImage::new(3, 2).save(&a).unwrap();
        library::add_root(&conn, &dir).unwrap();
        library::scan_with(&conn, true, &Default::default()).unwrap();
        let rate = |path: &Path, rating| library::set_rating(&conn, &[path.to_path_buf()], rating).unwrap();
        rate(&a, 1);
        let picture = due(library::ids_of(&conn, std::slice::from_ref(&a)).unwrap(), Sidecar::Marks);

        let turn = fsx::change_files();
        let (at, given) = (db.clone(), picture.clone());
        let writing = std::thread::spawn(move || write_all(&library::open(&at).unwrap(), given));
        std::thread::sleep(std::time::Duration::from_millis(300));
        rate(&a, 5);
        std::fs::rename(&a, &b).unwrap();
        drop(turn);
        // The library doesn't know the new name yet: nothing is written at the old one.
        let written = writing.join().unwrap();
        assert_eq!((written.not_there, written.errors), (picture.clone(), vec![]));
        assert!(!apertiph_core::xmp::sidecar(&a).exists());

        library::moved(&conn, &a, &b).unwrap();
        assert!(write_all(&conn, picture).not_there.is_empty());
        let text = std::fs::read_to_string(apertiph_core::xmp::sidecar(&b)).unwrap();
        assert!(text.contains("xmp:Rating=\"5\"") || text.contains("<xmp:Rating>5<"), "{text}");
        assert!(!apertiph_core::xmp::sidecar(&a).exists());
    }
}
