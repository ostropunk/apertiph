# The library's database

Everything Apertiph knows about your pictures is in one SQLite file: `~/.local/share/apertiph/library.db`
(`$XDG_DATA_HOME/apertiph/library.db`, if you have set that). The pictures themselves aren't in it, only
where they are. This page describes schema version 9 (`PRAGMA user_version`).

**Reading it is safe, also while Apertiph runs.** The file is in SQLite's WAL mode, which lets one program
write while others read. Open it read-only:

```sh
sqlite3 -readonly ~/.local/share/apertiph/library.db
```

The newest changes may still be in `library.db-wal` beside it. SQLite reads both files. So leave
`library.db-wal` and `library.db-shm` alone, and don't copy the library with `cp` while Apertiph runs.

**Don't write to it.** Apertiph relies on rules that the file can't enforce by itself. For example, the
`sqlite3` shell has foreign keys switched off: if you delete an album there, its rows in `album_pictures` and
the albums in it are left behind. To change marks from outside, use `apertiph export` and `apertiph import`.

## How the tables connect

```text
              picture_tags                    tags
              picture, tag ─────────────────► id, name
                 │
                 ▼
 edits ──────► pictures ◄──── album_pictures ───► albums ◄──┐
 picture, svg    id, path      album, picture,     id, name, │
                               position            parent ───┘

 roots         folders         places            (not tied to the others)
 path          path, mtime     lat, lon, name
```

An arrow points from a column to the `id` it holds. A picture can have many tags and be in many albums;
it has at most one row in `edits`. `pictures.folder` holds the same text as `folders.path`, without a
foreign key.

## The tables

Dates are whole seconds since 1970-01-01 00:00 UTC (`datetime(x, 'unixepoch', 'localtime')` shows them).
Yes and no are 1 and 0. "Never empty" means never `NULL`.

### `pictures`

One row for each picture's file that Apertiph keeps track of.

| Column | Type | Means |
|---|---|---|
| `id` | INTEGER | the picture's number, which the other tables use. Never empty |
| `path` | TEXT | the whole path of the file, no two the same. `missing:ID:OLD PATH` for a missing picture whose path another picture has now. Never empty |
| `folder` | TEXT | the folder the file is in. The empty text `''` when `path` starts with `missing:` |
| `size` | INTEGER | the file's size in bytes. 0 for a picture that came with an import and whose file hasn't been found. Never empty |
| `mtime` | INTEGER | the date of the file when it was last looked at (of a picture that came with an import and hasn't been found: when it was imported). Never empty |
| `taken` | INTEGER | the date taken, from the picture's own EXIF data. Cameras store no time zone, so it is read as local time. Empty when the file doesn't say; Apertiph then goes by `mtime` |
| `fingerprint` | TEXT | recognises the file's contents wherever it lies: an MD5, 32 hexadecimal digits, of its size, its first 64 KiB and its last. `''` for a picture that came with an import that had none |
| `missing_since` | INTEGER | since when the file isn't there. Empty while it is |
| `rating` | INTEGER | stars, 0 to 5; 0 is no rating. Never empty |
| `favourite` | INTEGER | whether it is a favourite. Never empty |
| `added` | INTEGER | when the file came to this computer: what Recently Added goes by. If it is empty, `mtime` counts |
| `outside` | INTEGER | whether the file lies where no scan looks: outside the folders in `roots`, or in a hidden folder. Never empty |
| `trashed` | INTEGER | whether Apertiph itself put the file in the trash. Never empty |

### `tags`

| Column | Type | Means |
|---|---|---|
| `id` | INTEGER | the tag's number. Never empty |
| `name` | TEXT | its name; `Boat` and `boat` are the same tag. Never empty |

### `picture_tags`

One row for each tag that a picture has.

| Column | Type | Means |
|---|---|---|
| `picture` | INTEGER | the picture, `pictures.id`. Never empty |
| `tag` | INTEGER | the tag, `tags.id`. Never empty |

### `albums`

| Column | Type | Means |
|---|---|---|
| `id` | INTEGER | the album's number. Never empty |
| `name` | TEXT | its name. Two albums in the same place (in the same album, or in none) can't have the same, and `Trip` and `trip` are the same. Never empty |
| `created` | INTEGER | when it was made. Apertiph always sets it, though the table would let it be empty |
| `parent` | INTEGER | the album it is in, `albums.id`. Empty for one that isn't in another |

An album is never in itself, nor in one that is in it: Apertiph checks that at each move. A picture
is in the albums around its album too; that isn't written down, but found by `parent`.

### `album_pictures`

One row for each picture in an album: an album only points to pictures.

| Column | Type | Means |
|---|---|---|
| `album` | INTEGER | the album, `albums.id`. Never empty |
| `picture` | INTEGER | the picture, `pictures.id`. Never empty |
| `position` | INTEGER | its place: the lowest number was put in first. There can be gaps. An export lists an album in this order; the window sorts by what is chosen there. Never empty |
| `stands_in_for` | INTEGER | the missing picture, `pictures.id`, whose place in the album this copy of it has until that one is back. A rating or tag that the copy is given meanwhile stays with the copy. Empty for all others, also for a copy that the user put into the album |

### `edits`

One row for each picture with quick edits. The file itself isn't changed by them.

| Column | Type | Means |
|---|---|---|
| `picture` | INTEGER | the picture, `pictures.id`. Never empty |
| `svg` | TEXT | the edits, as an SVG drawing. Never empty |
| `fingerprint` | TEXT | which file they were made on: its fingerprint as in `pictures.fingerprint`, then `+` and an MD5 of the whole file. Older edits have only the first part, which doesn't see a change in the middle of a file over 128 KiB. Never empty |

### `roots`

The folders you added to the library.

| Column | Type | Means |
|---|---|---|
| `path` | TEXT | the folder's whole path. Never empty in practice |

### `folders`

Every folder a scan has been through, so that it needs to look only into those that changed.

| Column | Type | Means |
|---|---|---|
| `path` | TEXT | the folder's whole path. Never empty in practice |
| `mtime` | INTEGER | the folder's date at the last scan; 0: the next scan looks into it, whatever its date. Never empty |

### `places`

Place names that were looked up online, kept so that each is asked for once. It has rows only if you have
switched online place names on.

| Column | Type | Means |
|---|---|---|
| `lat` | INTEGER | latitude in degrees × 1000, rounded: 59329 is 59.329° north, below 0 is south. That is about 100 m. Never empty |
| `lon` | INTEGER | longitude in the same way, below 0 is west. Never empty |
| `name` | TEXT | the town or place. Never empty |
| `country` | TEXT | the country. Never empty |

## Indexes

Indexes make questions to the database faster and hold no information of their own. (SQLite adds its own for
keys and for names that must be unique.)

| Index | On | For |
|---|---|---|
| `pictures_folder` | `pictures(folder)` | the pictures of a folder |
| `pictures_fingerprint` | `pictures(fingerprint)` | finding a file that was moved |
| `pictures_outside` | `pictures(path)`, only those outside | looking after the pictures outside the library's folders |
| `albums_place` | `albums(COALESCE(parent, 0), name)`, unique | no two albums with the same name in the same place |
| `album_pictures_picture` | `album_pictures(picture)` | the albums a picture is in |
| `album_pictures_position` | `album_pictures(album, position)` | the last place in an album |
| `album_pictures_stands_in_for` | `album_pictures(stands_in_for)`, only those that do | giving a picture that is back its place |

## How a picture keeps its identity

- **`id`** identifies the picture. Tags, albums and edits refer to it, so they stay when the file moves.
- **`path`** is where its file is now. When Apertiph moves or renames the file, it changes the path in the
  same row. (One moved out of the library's folders that is in no album is missing instead.)
- **`fingerprint`** finds the file when another program moved it. A scan that comes upon a new file with
  the fingerprint of a missing picture gives that picture the new path. Two files with the same contents
  have the same fingerprint, so it isn't unique.
- **`missing_since`** is set when the file isn't at its path. The row stays, with all its marks. A missing
  picture shows only in its albums.
- **`outside`** marks a picture that has a row of its own without its folder being in the library: it was
  put in an album where it lay, or its folder was taken out of the library since.
- **`trashed`** tells a file that Apertiph put in the trash from one that just isn't there. A trashed picture
  isn't shown as missing in its albums, but it is there again if the file comes back.

If another file takes the path of a missing picture, the missing one keeps its row and gets a path that
starts with `missing:`.

## What goes when something is removed

| Removed | Then |
|---|---|
| a picture's row | its rows in `picture_tags`, `album_pictures` and `edits` go with it |
| a tag from its last picture | the tag's row goes too |
| a tag's row | its rows in `picture_tags` go; the pictures stay |
| an album | its rows in `album_pictures` go; the pictures and their files stay. The albums in it go too. Apertiph first gives all their pictures rows for the album around it, if there is one |
| a folder from the library | its row in `roots` goes. Its pictures count as missing; those in albums stay, with `outside` set |

A picture's row isn't removed just because its file is gone. It is removed only when nothing would be lost
with it: it has no rating, tag, album or edits, and isn't a favourite. That happens at a scan after 30 days
missing; or, for a picture outside the library's folders, the next time Apertiph starts.

## Versions

A library from an older Apertiph is brought up to date when it is opened, through all versions in one
transaction: it has the old version or the newest, never one in between. One from a newer Apertiph isn't
opened.

| Version | Changed |
|---|---|
| 1 | `roots`, `folders`, and `pictures` with what a scan finds |
| 2 | `rating`, `favourite` and `added` in `pictures`; `tags`, `picture_tags`, `albums`, `album_pictures` |
| 3 | `folder` in `albums`: where its pictures were copied to |
| 4 | no new columns: `added` is when the file came to the computer, not when Apertiph first saw it |
| 5 | no new columns: every folder is looked into once more, for pictures without a file ending |
| 6 | `places` |
| 7 | `edits` |
| 8 | `outside` and `trashed` in `pictures`, `stands_in_for` in `album_pictures`, four indexes; `folder` in `albums` is gone, as albums only point to pictures |
| 9 | `parent` in `albums`, whose names are unique in the same place only; for that `albums` and `album_pictures` are made anew, with all that is in them |

Before that, Apertiph makes a backup of the library as it was, and changes nothing if it can't. (Apertiph has
done so since version 8.) `apertiph backups` lists the backups, and `apertiph restore` goes back to one; an
older library is then brought up to date again. Where they are: [specs.md](specs.md#paths).

## Backups and disk space

Each backup is a whole library file: about 7 MB with 20,000 pictures (measured 2026-12-25 with made-up
ones, a tag each; long paths and quick edits take more).

| Made | Kept |
|---|---|
| once a day, if something has changed | the last 7, and one a month for the 6 months before them |
| before an upgrade | the last 3, and the first of several made less than a day after each other |
| before going back to another | all for 30 days; then as those before an upgrade |
| a damaged library, as it was | the last 3 |

- That is 24 backups at the most, or about 170 MB with 20,000 pictures. The backups made before going back to
  another, in the last 30 days, come on top of that. Their number has no limit, as each may hold work that is
  nowhere else: ten a day for a month would be 2 GB more.
- Going back makes none if there is a backup of any kind that holds the same as the present library. That
  one is then kept for 30 days from that day, whatever its kind; its file's date tells the day.
- The newest good one never goes, however old it is.
- Any of them can be removed by hand.

## Examples

These only read. Type them after the `sqlite3` line above, with your own names in place of the made-up
ones.

The pictures in an album, but for those that are only in its sub-albums, in the order they were put in:

```sql
SELECT p.path
FROM albums a
JOIN album_pictures ap ON ap.album = a.id
JOIN pictures p ON p.id = ap.picture
WHERE a.name = 'Trip'
ORDER BY ap.position;
```

(If several albums have that name, this mixes them: find the right one's `id` in `albums`, and ask for
`a.id = 12` instead.)

The albums a picture was put in (not those around them):

```sql
SELECT a.name
FROM pictures p
JOIN album_pictures ap ON ap.picture = p.id
JOIN albums a ON a.id = ap.album
WHERE p.path = '/home/anna/Pictures/beach.jpg'
ORDER BY a.name;
```

The pictures that are in no album:

```sql
SELECT path
FROM pictures
WHERE missing_since IS NULL
  AND id NOT IN (SELECT picture FROM album_pictures)
ORDER BY path;
```

The missing ones, and since when, but not those Apertiph put in the trash:

```sql
SELECT path, datetime(missing_since, 'unixepoch', 'localtime') AS since
FROM pictures
WHERE missing_since IS NOT NULL AND NOT trashed
ORDER BY missing_since;
```
