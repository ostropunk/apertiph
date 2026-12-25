//! Pictures outside the library's folders: the library keeps an entry for the one file, not for its
//! folder, so that it can be in an album and have a rating, tags and quick edits like any other. What
//! finds such a file again is here, and what points an album to a file that Snaps can't find itself.
//!
//! No scan looks where these are, so every scan looks at each of them (see `scan::scan_telling`).

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use rusqlite::{Connection, Transaction, params};

use super::marks::{copy_marks, has_marks, id_of};
use super::scan::{Contents, Found, scan_with, write_new};
use super::{begin, known, roots, text};
use crate::folder;

/// Whether scans look at a file at `path`: it is in one of the library's folders (`roots`), and in none
/// that is hidden there.
pub fn is_scanned(roots: &[PathBuf], path: &Path) -> bool {
    let is_hidden = |c: Component| c.as_os_str().to_string_lossy().starts_with('.');
    roots.iter().any(|r| path.strip_prefix(r).is_ok_and(|rest| !rest.components().any(is_hidden)))
}

/// Where files don't last: they are gone after a restart, or when some program tidies up.
pub fn temporary_places() -> Vec<PathBuf> {
    let mut places = vec![gtk::glib::user_runtime_dir(), gtk::glib::user_cache_dir()];
    // (The tests' own pictures lie in one of these.)
    if !cfg!(test) {
        places.push(std::env::temp_dir());
        places.extend(["/tmp", "/var/tmp", "/dev/shm", "/run/user", "/proc"].map(PathBuf::from));
    }
    places.extend(places.clone().iter().filter_map(|p| p.canonicalize().ok()));
    places
}

/// Whether the file at `path` lies in one of `places`, or in the cache of a Flatpak program.
pub fn is_temporary(places: &[PathBuf], path: &Path) -> bool {
    let parts: Vec<_> = path.components().map(|c| c.as_os_str()).collect();
    let in_flatpak_cache = parts.windows(4).any(|w| w[0] == ".var" && w[1] == "app" && w[3] == "cache");
    in_flatpak_cache || places.iter().any(|p| path.starts_with(p))
}

/// Entries for those of `paths` that the library doesn't have. One in its folders is found as a scan
/// would; another gets an entry of its own. What isn't a picture's file is left out, as is one whose
/// name isn't valid text: the library couldn't tell it from others.
///
/// The caller does the rest in the transaction, and ends it: an entry outside the library's folders that
/// nothing is known of yet is one that a Snaps that starts forgets (`forget_unmarked_outside`).
pub fn make_entries<'c>(conn: &'c Connection, paths: &[PathBuf]) -> rusqlite::Result<Transaction<'c>> {
    /// So often it is tried again when one that was known is forgotten just before the transaction.
    const TRIES: usize = 5;
    let mut tries = 0;
    loop {
        tries += 1;
        let mut were_known = vec![];
        for p in paths {
            if known(conn, p)? {
                were_known.push(p);
            }
        }
        let tx = write_entries(conn, paths)?;
        let mut is_forgotten = false;
        for p in were_known {
            is_forgotten |= !known(&tx, p)?;
        }
        if !is_forgotten || tries == TRIES {
            return Ok(tx);
        }
    }
}

fn write_entries<'c>(conn: &'c Connection, paths: &[PathBuf]) -> rusqlite::Result<Transaction<'c>> {
    let mut new = vec![];
    for p in paths {
        if text(p).is_some() && !known(conn, p)? && p.is_file() {
            new.push(p.clone());
        }
    }
    if new.is_empty() {
        return begin(conn);
    }
    let roots = roots(conn)?;
    let folders: HashSet<PathBuf> = new
        .iter()
        .filter(|p| is_scanned(&roots, p))
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    if !folders.is_empty() {
        scan_with(conn, false, &folders)?;
    }
    let mut read = vec![];
    for p in new {
        if !known(conn, &p)? && folder::is_picture(&p) {
            read.extend(Found::at(p, true).and_then(Contents::read));
        }
    }
    write_new(conn, read)
}

/// Where the pictures outside the library's folders are or were, for the scanner to watch.
pub fn outside_pictures(conn: &Connection) -> rusqlite::Result<HashSet<PathBuf>> {
    let mut st = conn.prepare(&format!(
        "SELECT path FROM pictures WHERE outside AND NOT trashed AND {}",
        has_marks("pictures")
    ))?;
    st.query_map([], |r| r.get::<_, String>(0).map(PathBuf::from))?.collect()
}

/// What became of the pictures outside the library's folders since they were last looked at.
#[derive(Default)]
pub(super) struct LookedOutside {
    pub gone: Vec<String>,
    /// Back where they were, the same file.
    pub back: Vec<String>,
    /// Changed, or in their folder under another name.
    pub found: Vec<Found>,
}

/// Only so many files of a folder are looked at for one that was renamed.
const MOST_IN_FOLDER: usize = 10_000;

pub(super) fn look_outside(conn: &Connection) -> rusqlite::Result<LookedOutside> {
    let mut st = conn.prepare(&format!(
        "SELECT path, folder, size, mtime, missing_since IS NOT NULL, trashed, fingerprint
         FROM pictures WHERE outside AND {}",
        has_marks("pictures")
    ))?;
    let mut looked = LookedOutside::default();
    // By folder, the sizes and fingerprints of those that aren't there.
    let mut missing: HashMap<String, HashMap<u64, HashSet<String>>> = HashMap::new();
    let mut rows = st.query([])?;
    while let Some(row) = rows.next()? {
        let (path, size, mtime): (String, i64, i64) = (row.get(0)?, row.get(2)?, row.get(3)?);
        let (is_missing, is_trashed): (bool, bool) = (row.get(4)?, row.get(5)?);
        match Found::at(PathBuf::from(&path), true) {
            Some(f) if (f.size as i64, f.mtime) == (size, mtime) => {
                if is_missing {
                    looked.back.push(path);
                }
            }
            Some(f) => looked.found.push(f),
            None => {
                if !is_missing {
                    looked.gone.push(path);
                }
                if !is_trashed {
                    let sizes = missing.entry(row.get(1)?).or_default();
                    sizes.entry(size as u64).or_default().insert(row.get(6)?);
                }
            }
        }
    }
    for (folder, sizes) in missing.iter().filter(|(f, _)| Path::new(f).is_absolute()) {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        for e in entries.take(MOST_IN_FOLDER).flatten() {
            let Some(f) = Found::at(e.path(), true) else { continue };
            let Some(prints) = sizes.get(&f.size) else { continue };
            let is_one = super::fingerprint(&f.path, f.size).is_ok_and(|print| prints.contains(&print));
            if is_one && id_of(conn, &f.path)?.is_none() {
                looked.found.push(f);
            }
        }
    }
    Ok(looked)
}

/// An album's missing picture whose copy the library's folders have is that one from now on: moved to
/// another disk, it was copied there first, and so was found while it still lay here too. Not while its
/// disk may only be away.
pub(super) fn follow_copies(conn: &Connection) -> rusqlite::Result<usize> {
    let pairs: Vec<(i64, String, i64)> = conn
        .prepare(
            "SELECT p.id, p.path, copy.id FROM pictures p
             JOIN pictures copy ON copy.fingerprint = p.fingerprint AND copy.missing_since IS NULL
             WHERE p.missing_since IS NOT NULL AND NOT p.trashed AND p.fingerprint != '' AND NOT copy.outside
               AND EXISTS (SELECT 1 FROM album_pictures ap WHERE ap.picture = p.id AND NOT EXISTS (
                   SELECT 1 FROM album_pictures there WHERE there.album = ap.album AND there.picture = copy.id))
             ORDER BY p.id, copy.id",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut followed = HashSet::new();
    for (id, path, copy) in pairs {
        let may_be_back = Path::new(&path).parent().is_some_and(super::is_away);
        if !followed.contains(&id) && !may_be_back {
            let tx = begin(conn)?;
            give_places(&tx, id, copy)?;
            tx.commit()?;
            followed.insert(id);
        }
    }
    Ok(followed.len())
}

/// The picture `to` takes the places in albums that `from` has; and its marks, if it has none itself.
fn give_places(conn: &Connection, from: i64, to: i64) -> rusqlite::Result<()> {
    let is_marked: bool = conn.query_row(
        &format!("SELECT {} FROM pictures WHERE id = ?1", has_marks("pictures")),
        [to],
        |r| r.get(0),
    )?;
    if !is_marked {
        copy_marks(conn, from, to)?;
    }
    conn.execute(
        "INSERT OR IGNORE INTO album_pictures (album, picture, position)
         SELECT album, ?2, position FROM album_pictures WHERE picture = ?1",
        [from, to],
    )?;
    conn.execute("DELETE FROM album_pictures WHERE picture = ?1", [from])?;
    Ok(())
}

/// What it takes to undo `point_to`: every value there was, of both pictures.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PointedOut {
    pictures: Vec<BeforePointing>,
}

#[derive(Clone, Debug, PartialEq)]
struct BeforePointing {
    id: i64,
    rating: u8,
    favourite: bool,
    tags: Vec<i64>,
    /// Album and position.
    places: Vec<(i64, i64)>,
    edits: Option<(String, String)>,
}

impl BeforePointing {
    fn read(conn: &Connection, id: i64) -> rusqlite::Result<BeforePointing> {
        let marks = "SELECT rating, favourite FROM pictures WHERE id = ?1";
        let (rating, favourite) = conn.query_row(marks, [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let tags = conn
            .prepare("SELECT tag FROM picture_tags WHERE picture = ?1")?
            .query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let places = conn
            .prepare("SELECT album, position FROM album_pictures WHERE picture = ?1")?
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let edits = conn
            .prepare("SELECT svg, fingerprint FROM edits WHERE picture = ?1")?
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .next()
            .transpose()?;
        Ok(BeforePointing { id, rating, favourite, tags, places, edits })
    }

    fn put_back(&self, conn: &Connection) -> rusqlite::Result<()> {
        let id = self.id;
        conn.execute(
            "UPDATE pictures SET rating = ?2, favourite = ?3 WHERE id = ?1",
            params![id, self.rating, self.favourite],
        )?;
        for table in ["picture_tags", "album_pictures", "edits"] {
            conn.execute(&format!("DELETE FROM {table} WHERE picture = ?1"), [id])?;
        }
        // (Tags and albums that are gone since stay gone.)
        for tag in &self.tags {
            conn.execute(
                "INSERT INTO picture_tags (picture, tag) SELECT ?1, id FROM tags WHERE id = ?2",
                [id, *tag],
            )?;
        }
        for (album, position) in &self.places {
            conn.execute(
                "INSERT INTO album_pictures (album, picture, position) SELECT id, ?2, ?3 FROM albums WHERE id = ?1",
                [*album, id, *position],
            )?;
        }
        if let Some((svg, fingerprint)) = &self.edits {
            conn.execute(
                "INSERT INTO edits (picture, svg, fingerprint) VALUES (?1, ?2, ?3)",
                params![id, svg, fingerprint],
            )?;
        }
        Ok(())
    }
}

/// The user points out where the missing picture at `from` is now: its albums have the picture at `to`
/// in its place. None: one of the two isn't in the library, or they are the same.
pub fn point_to(conn: &Connection, from: &Path, to: &Path) -> rusqlite::Result<Option<PointedOut>> {
    let Some(missing) = id_of(conn, from)? else { return Ok(None) };
    let tx = make_entries(conn, &[to.to_path_buf()])?;
    let Some(there) = id_of(&tx, to)?.filter(|_| from != to) else { return Ok(None) };
    if there == missing {
        // Its own file: found by its contents, with everything.
        tx.commit()?;
        return Ok(Some(PointedOut::default()));
    }
    let before =
        PointedOut { pictures: vec![BeforePointing::read(&tx, missing)?, BeforePointing::read(&tx, there)?] };
    give_places(&tx, missing, there)?;
    tx.commit()?;
    Ok(Some(before))
}

pub fn undo_pointing(conn: &Connection, before: &PointedOut) -> rusqlite::Result<()> {
    let tx = begin(conn)?;
    for picture in &before.pictures {
        picture.put_back(&tx)?;
    }
    tx.commit()
}

/// Forgets the pictures outside the library's folders that nothing is known of any more. When Snaps
/// starts: until it ends, Undo may give them back.
pub fn forget_unmarked_outside(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute(&format!("DELETE FROM pictures WHERE outside AND NOT {}", has_marks("pictures")), [])
}
