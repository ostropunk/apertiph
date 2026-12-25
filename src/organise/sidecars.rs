//! With the setting on: ratings and tags go into the pictures' XMP sidecars too, after each change.

use super::*;

/// What came of writing sidecars.
#[derive(Default)]
struct Written {
    errors: Vec<String>,
    /// Pictures (their ids) whose files weren't where the library has them.
    not_there: Vec<i64>,
}

/// Writes the sidecars of these pictures, one after the other: the marks that the library has by
/// then, next to the file where it is by then. (Of two changes soon after each other, the one that
/// is written last must not be the older; and a picture renamed meanwhile has no sidecar left at
/// its old name.)
fn write_all(conn: &Connection, pictures: Vec<i64>) -> Written {
    let mut written = Written::default();
    for id in pictures {
        let _alone = fsx::change_files();
        match library::place_and_marks(conn, id) {
            Ok(Some((path, marks))) if path.is_file() => {
                if let Err(e) = crate::xmp::write(&path, marks.rating, &marks.tags) {
                    written.errors.push(e.to_string());
                }
            }
            Ok(Some(_)) => written.not_there.push(id),
            Ok(None) => {}
            Err(e) => written.errors.push(e.to_string()),
        }
    }
    written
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
                o.write_sidecars(pictures, change);
            }
            Err(e) => {
                after(o, Err(e));
            }
        });
    }

    /// Writes the sidecars of these pictures, off the main thread; only a failure is told, with the
    /// Undo of the change they are written for.
    fn write_sidecars(self: &Rc<Self>, mut pictures: Vec<i64>, change: Option<undo::ChangeId>) {
        if pictures.is_empty() || !crate::settings::sidecars() {
            return;
        }
        self.run_to_end(|o| async move {
            while !pictures.is_empty() {
                let write = move || match library::open_to_read(&library::default_path()) {
                    Ok(conn) => write_all(&conn, pictures),
                    Err(e) => Written { errors: vec![e.to_string()], ..Written::default() },
                };
                let stumbled = |_| Written { errors: vec![t!("error.stumbled")], ..Written::default() };
                let written = gio::spawn_blocking(write).await.unwrap_or_else(stumbled);
                if let Some(e) = written.errors.first() {
                    o.tell_trouble(&t!("marks.couldnt_write_sidecar", error = e), change);
                }
                // Renamed meanwhile: again, if the library knows the new name by now, else when it
                // does.
                let is_there = |id: &i64| {
                    let place = library::place_and_marks(&o.conn, *id).ok().flatten();
                    place.is_some_and(|(path, _)| path.is_file())
                };
                let (now, later): (Vec<i64>, Vec<i64>) = written.not_there.into_iter().partition(is_there);
                o.sidecars_due.borrow_mut().extend(later);
                pictures = now;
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
        let picture = library::ids_of(&conn, std::slice::from_ref(&a)).unwrap();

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
        assert!(!crate::xmp::sidecar(&a).exists());

        library::moved(&conn, &a, &b).unwrap();
        assert!(write_all(&conn, picture).not_there.is_empty());
        let text = std::fs::read_to_string(crate::xmp::sidecar(&b)).unwrap();
        assert!(text.contains("xmp:Rating=\"5\"") || text.contains("<xmp:Rating>5<"), "{text}");
        assert!(!crate::xmp::sidecar(&a).exists());
    }
}
