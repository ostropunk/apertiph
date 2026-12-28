//! Pictures outside the library's folders: the library keeps an entry for the one file, not for its
//! folder, so that it can be in an album and have a rating, tags and quick edits like any other. What
//! finds such a file again is here, and what points an album to a file that Apertiph can't find itself.
//!
//! No scan looks where these are, so every scan looks at each of them (see `scan::scan_telling`).

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use rusqlite::{Connection, Transaction, params};

use super::marks::{copy_marks, has_marks, id_of, path_before};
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

/// The picture whose file is the one at `path`, reached by another path: its disk or folder is mounted in
/// two places. (A file with several names in its file system is as many pictures: hard links.)
pub fn known_elsewhere(conn: &Connection, path: &Path) -> rusqlite::Result<Option<PathBuf>> {
    use std::os::unix::fs::MetadataExt;
    let Ok(file) = std::fs::metadata(path) else { return Ok(None) };
    if file.nlink() > 1 || known(conn, path)? {
        return Ok(None);
    }
    let Ok(print) = super::fingerprint(path, file.len()) else { return Ok(None) };
    let is_it =
        |p: &PathBuf| std::fs::metadata(p).is_ok_and(|m| (m.dev(), m.ino()) == (file.dev(), file.ino()));
    let mut st =
        conn.prepare_cached("SELECT path FROM pictures WHERE fingerprint = ?1 AND missing_since IS NULL")?;
    let same = st.query_map([print], |r| r.get::<_, String>(0).map(PathBuf::from))?;
    Ok(same.collect::<Result<Vec<_>, _>>()?.into_iter().find(is_it))
}

/// Entries for those of `paths` that the library doesn't have. One in its folders is found as a scan
/// would; another gets an entry of its own. What isn't a picture's file is left out, as is one whose
/// name isn't valid text: the library couldn't tell it from others.
///
/// The caller does the rest in the transaction, and ends it: an entry outside the library's folders that
/// nothing is known of yet is one that an Apertiph that starts forgets (`forget_unmarked_outside`).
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
        "SELECT path, size, mtime, missing_since IS NOT NULL, trashed, fingerprint
         FROM pictures WHERE outside AND {}",
        has_marks("pictures")
    ))?;
    let mut looked = LookedOutside::default();
    // By folder, the sizes and fingerprints of those that aren't there.
    let mut missing: HashMap<String, HashMap<u64, HashSet<String>>> = HashMap::new();
    let mut rows = st.query([])?;
    while let Some(row) = rows.next()? {
        let (path, size, mtime): (String, i64, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let (is_missing, is_trashed): (bool, bool) = (row.get(3)?, row.get(4)?);
        // (Its own folder, also when another file has its name now.)
        let folder = path_before(Path::new(&path)).parent().and_then(text).unwrap_or_default().to_string();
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
                    let sizes = missing.entry(folder).or_default();
                    sizes.entry(size as u64).or_default().insert(row.get(5)?);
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

/// An album's missing picture whose copy the library's folders have gives that its place: moved to
/// another disk, it was copied there first, and so was found while it still lay here too. Not while its
/// disk may only be away. Should it come back all the same, so does its place (`take_places_back`).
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
            let is_marked = is_marked(&tx, copy)?;
            // (Where the copy is in the album already, the missing one's place stays, and doesn't show.)
            tx.execute(
                "UPDATE OR IGNORE album_pictures SET picture = ?2, stands_in_for = COALESCE(stands_in_for, ?1)
                 WHERE picture = ?1",
                [id, copy],
            )?;
            if !is_marked {
                copy_marks(&tx, id, copy)?;
            }
            tx.commit()?;
            followed.insert(id);
        }
    }
    Ok(followed.len())
}

/// The pictures that are there again have their places in albums, instead of the copies that had them
/// meanwhile. What the copies have of their own (a rating, tags) stays theirs, and so with these.
pub(super) fn take_places_back(conn: &Connection) -> rusqlite::Result<usize> {
    const BACK: &str = "stands_in_for IN (SELECT id FROM pictures WHERE missing_since IS NULL)";
    // (Seldom any: no lock is needed to see that.)
    if !conn.prepare_cached(&format!("SELECT 1 FROM album_pictures WHERE {BACK} LIMIT 1"))?.exists([])? {
        return Ok(0);
    }
    let tx = begin(conn)?;
    let n = tx.execute(
        &format!(
            "UPDATE OR IGNORE album_pictures SET picture = stands_in_for, stands_in_for = NULL WHERE {BACK}"
        ),
        [],
    )?;
    // Put into the album again by the user meanwhile: it is there once.
    let twice = tx.execute(&format!("DELETE FROM album_pictures WHERE {BACK}"), [])?;
    tx.commit()?;
    Ok(n + twice)
}

fn is_marked(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    let sql = format!("SELECT {} FROM pictures WHERE id = ?1", has_marks("pictures"));
    conn.query_row(&sql, [id], |r| r.get(0))
}

/// The picture `to` takes the places in albums that `from` has; and its marks, if it has none itself.
fn give_places(conn: &Connection, from: i64, to: i64) -> rusqlite::Result<()> {
    if !is_marked(conn, to)? {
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

/// What it takes to undo `point_to`. None: nothing, as the picture was found with everything.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PointedOut(Option<Pointing>);

#[derive(Clone, Debug, PartialEq)]
struct Pointing {
    /// The places in albums that the missing picture had.
    missing: i64,
    places: Vec<Place>,
    /// The picture pointed to, just before and just after.
    there: i64,
    before: Known,
    after: Known,
}

/// Album, position, and whom it stands in for there.
type Place = (i64, i64, Option<i64>);

/// What the library knows of a picture.
#[derive(Clone, Debug, PartialEq)]
struct Known {
    rating: u8,
    favourite: bool,
    tags: Vec<i64>,
    places: Vec<Place>,
    edits: Option<(String, String)>,
}

impl Known {
    fn read(conn: &Connection, id: i64) -> rusqlite::Result<Known> {
        let marks = "SELECT rating, favourite FROM pictures WHERE id = ?1";
        let (rating, favourite) = conn.query_row(marks, [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let tags = conn
            .prepare("SELECT tag FROM picture_tags WHERE picture = ?1")?
            .query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let places = conn
            .prepare("SELECT album, position, stands_in_for FROM album_pictures WHERE picture = ?1")?
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let edits = conn
            .prepare("SELECT svg, fingerprint FROM edits WHERE picture = ?1")?
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .next()
            .transpose()?;
        Ok(Known { rating, favourite, tags, places, edits })
    }
}

impl Pointing {
    /// Takes back what the pointing changed, and only that: what the user did since stays.
    fn undo(&self, conn: &Connection) -> rusqlite::Result<()> {
        let (id, before, after) = (self.there, &self.before, &self.after);
        conn.execute(
            "UPDATE pictures SET rating = ?2 WHERE id = ?1 AND rating = ?3",
            params![id, before.rating, after.rating],
        )?;
        conn.execute(
            "UPDATE pictures SET favourite = ?2 WHERE id = ?1 AND favourite = ?3",
            params![id, before.favourite, after.favourite],
        )?;
        for tag in after.tags.iter().filter(|t| !before.tags.contains(t)) {
            conn.execute("DELETE FROM picture_tags WHERE picture = ?1 AND tag = ?2", [id, *tag])?;
        }
        for (album, position, _) in after.places.iter().filter(|p| !before.places.contains(p)) {
            conn.execute(
                "DELETE FROM album_pictures WHERE picture = ?1 AND album = ?2 AND position = ?3",
                [id, *album, *position],
            )?;
        }
        // (It gives edits only to a picture that has none.)
        if let (None, Some((svg, fingerprint))) = (&before.edits, &after.edits) {
            conn.execute(
                "DELETE FROM edits WHERE picture = ?1 AND svg = ?2 AND fingerprint = ?3",
                params![id, svg, fingerprint],
            )?;
        }
        // (Albums that are gone since stay gone.)
        for (album, position, stands_in_for) in &self.places {
            conn.execute(
                "INSERT OR IGNORE INTO album_pictures (album, picture, position, stands_in_for)
                 SELECT a.id, p.id, ?3, (SELECT id FROM pictures WHERE id = ?4)
                 FROM albums a, pictures p WHERE a.id = ?1 AND p.id = ?2",
                params![album, self.missing, position, stands_in_for],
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
    let (places, before) = (Known::read(&tx, missing)?.places, Known::read(&tx, there)?);
    give_places(&tx, missing, there)?;
    let after = Known::read(&tx, there)?;
    tx.commit()?;
    Ok(Some(PointedOut(Some(Pointing { missing, places, there, before, after }))))
}

pub fn undo_pointing(conn: &Connection, pointed: &PointedOut) -> rusqlite::Result<()> {
    let Some(pointing) = &pointed.0 else { return Ok(()) };
    let tx = begin(conn)?;
    pointing.undo(&tx)?;
    tx.commit()
}

/// Forgets the pictures outside the library's folders that nothing is known of any more. When Apertiph
/// starts: until it ends, Undo may give them back.
pub fn forget_unmarked_outside(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute(&format!("DELETE FROM pictures WHERE outside AND NOT {}", has_marks("pictures")), [])
}
