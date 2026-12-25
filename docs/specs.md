# Snaps: specs

What Snaps is built from. What it does is in [design.md](design.md).

## Language and toolkit

| Part | Version (2026-12-07) | License | Why |
|---|---|---|---|
| Rust | 1.100 (edition 2024) | MIT OR Apache-2.0 | |
| GTK | 4.24 | LGPL-2.1-or-later | Wayland, AT-SPI (Orca), fast list views for the grid |
| libadwaita | 1.10 | LGPL-2.1-or-later | light/dark, accent, adaptive layout |
| libheif (system, shared) | 1.23 | LGPL-3.0-or-later | HEIC and AVIF (its decoders: libde265, aom/dav1d) |
| LibRaw (system, shared) | 0.22 | LGPL-2.1-only OR CDDL-1.0 | camera RAW previews, through Snaps' own few lines of FFI (`raw.rs`): the Rust LibRaw crates bundle their own LibRaw, and `rawler` (LGPL-2.1, compiled in) would put LGPL terms on Snaps' binary |
| crate `gtk4` | 0.11 | MIT | Rust bindings |
| crate `libadwaita` | 0.9 | MIT | Rust bindings |
| crate `glib` | 0.22 | MIT | main loop, async tasks |

## Crates

| Crate | Version | License | For |
|---|---|---|---|
| `image` | 0.25 | MIT OR Apache-2.0 | decoding JPEG, PNG, WebP, GIF, BMP, TIFF; thumbnails |
| `kamadak-exif` | 0.6 | BSD-2-Clause | date taken, camera, orientation, place |
| `rusqlite` (bundled SQLite: public domain) | 0.43 | MIT | the library |
| `notify` | 9 | CC0-1.0 | watching folders (inotify) |
| `md-5` | 0.11 | MIT OR Apache-2.0 | thumbnail file names (the spec's MD5 of the URI), fingerprints |
| `png` | 0.18 | MIT OR Apache-2.0 | reading and writing the thumbnails' URI and date |
| `async-channel` | 2 | Apache-2.0 OR MIT | from the scanner and thumbnail threads to the window |
| `gio` | 0.22 (feature `v2_80`: GLib 2.80+) | MIT | the command line handed to the running Snaps, and the D-Bus interface, on GApplication's own connection (no second D-Bus library) |
| `clap` | 4 | MIT OR Apache-2.0 | the command line |
| `toml` | 0.9 | MIT OR Apache-2.0 | settings; export/import |
| `serde` (feature `derive`) | 1 | MIT OR Apache-2.0 | the export file's shape |
| `quick-xml` | 0.41 | MIT | XMP sidecars: reading one that is there, writing it back with only rating and tags changed |
| `libheif-rs` (feature `v1_17`) | 3 | MIT | libheif from Rust |
| `turbojpeg` (links the system's libjpeg-turbo: IJG, BSD-3-Clause, zlib) | 1.5 | Unlicense OR MIT | turning JPEG files losslessly |
| `serde_json` | 1 | MIT OR Apache-2.0 | reading Nominatim's answers (places online) |
| `thiserror` | 2 | MIT OR Apache-2.0 | typed errors in the library (`bring::Error`) |
| `libc` | 0.2 | MIT OR Apache-2.0 | what Rust's own library lacks for moving files safely (`fsx.rs`): renaming only to a free name (`renameat2`), extended attributes, reading a copy back from the disk. (In the program before too: most crates here use it) |
| `glib-build-tools` | 0.22 | MIT | build time only: packs the icons into the program |


## The code

Three layers. The lower ones never use the higher ones.

**1. The core, without GTK** (unit tests in `cargo test`):

| Where | What |
|---|---|
| `library.rs`, `library/` | the library file: `schema` (tables, upgrades), `scan` (folders, scanning), `views` (what the grid and sidebar show), `writer` (the window's changes, on a thread of their own), `marks` (ratings, favourites, tags, albums), `bring` (pictures into an album, from inside or outside the library), `transfer` (export and import, TOML); `tests.rs` |
| `scanner.rs` | the scanner's thread: scans when asked and when the folders change |
| `heif.rs`, `raw.rs` | HEIC/AVIF through libheif; RAW previews, and date and camera, through LibRaw |
| `xmp.rs` | XMP sidecars: rating and tags, the rest of the file kept; moving and copying a picture with its sidecar |
| `folder.rs`, `decode.rs`, `info.rs`, `thumbs.rs`, `zoom.rs` | folder order, decoding (one table of formats, names and endings), EXIF (read in one place: `info::shot`, `exif_of`), the thumbnail cache, zoom arithmetic |
| `turn.rs` | turning picture files for good (JPEG, PNG, WebP, BMP, TIFF) |
| `fsx.rs` | files the one way everywhere: a file's name as text, moving and copying that never write over a file, replacing a file in one step. The only code that removes a user's file: after every byte of it was compared with its copy, on the disk |
| `settings.rs` | `settings.toml` |
| `lang.rs`, `data/languages/` | every text by key (`t!`, `tn!`), one TOML file a language, built in (`include_str!`), a user's own file over it; plural forms by CLDR's rules; month names from the system's locale, the file's as fallback; tests that the code's keys, English and each language agree |

**2. The window** (GTK; checked by the VM tests):

| Where | What |
|---|---|
| `window.rs` | the window: the two pages, their window actions, the requests from outside |
| `grid.rs`, `grid/` | the library page: `build` (widgets), `places` (sidebar rows), `cells` (thumbnails in the grid), `thumb_loader`, `actions`, `events` |
| `viewer.rs`, `viewer/` | the viewer page: `build`, `loading`, `zooming`, `slideshow`, `info_panel`, `input`, `turning` (on screen at once, the file after a rest) |
| `organise.rs`, `organise/` | the picture menu's actions for both pages: `tags`, `albums` (and the "not in your library" question), `files`, `naming` (the Rename, Import and Export dialog), `sidecars` (written after a change of marks, if chosen), `turning` (off the main thread, Undo), `work` (work on files goes on to its end when the window is closed) |
| `names.rs` | name patterns: the tokens, filling them from a picture's facts (EXIF date, GPS, camera), names that don't clash |
| `places.rs`, `data/places.tsv` | place names: the town at a position from GeoNames' towns (built in, about 65,000, 2.3 MB; a big city's reach grows with its population, so its parts are the city), or Nominatim online (through `curl`, one question a second, stopping at a refusal, answers kept in the library's `places` table) |
| `ui.rs` | small pieces the pages and dialogs share: actions, icon buttons, the ☰ button, words for a screen reader, asking before something is taken away |
| `keys.rs` | every key, in one table: bindings and the shortcuts window come from it |
| `canvas.rs` | the widget that draws the picture |

**3. Starting, and the outside:**

| Where | What |
|---|---|
| `main.rs` | checks the command line, then runs `app` |
| `app.rs` | one Snaps per session; requests from the command line and D-Bus; makes the window when needed |
| `contract/` | `cli` (the command line), `dbus` (the interface), `style` (the user stylesheet) |

How the parts are written:

- A page is a plain struct (`Viewer`, `LibraryView`, `Organiser`) held in an `Rc`. Its widgets are
  built in its `build.rs`; its methods are spread over the files in its folder by topic (one
  `impl` block per file).
- Callbacks hold the page weakly, so closing the window frees it: `let weak = Rc::downgrade(self);`
  then, first thing in the callback, `let Some(v) = weak.upgrade() else { return };`. (Not
  `glib::clone!`: formatted, it is no shorter, and async callbacks must upgrade after their
  `await`, not before.)
- The pages hear about changes through the organiser's `Change` events (marks, moved or trashed
  files, folders added); the window connects the rest (`connect_open`, `connect_current`).
- The core's errors are typed (`rusqlite::Error`, `bring::Error`); the window turns them into
  sentences in a toast, the command line and D-Bus send them back as text.

## Limits

What a picture would take in memory is counted from its header before any of it is decoded
(`decode.rs`), as every file in a folder that is shown gets a thumbnail:

| Limit | Is | Because |
|---|---|---|
| a picture's pixels, 4 bytes each | 1 GiB (268 megapixels) | the biggest cameras give 151, phones 200 |
| its decoder, pixels as the file has them | 2 GiB | 151 megapixels of 16-bit RGB are 870 MiB |
| a PNG's colour profile, unpacked | 16 MiB, and 4 times the file | it is packed: 2 MB in the file can unpack to 2 GB. A larger one is left out, and the picture shown (Snaps doesn't use profiles). In JPEG, WebP, TIFF and HEIC/AVIF it isn't packed, so never larger than the file |
| a frame of an animation | 256 MiB (67 megapixels) | a 4K screen is 32 MiB |
| an animation kept whole | 256 MiB of frames | a longer one plays too: its frames are read, one ahead, while it plays |
| pictures decoded at once, together | 2 GiB (one alone always goes) | the others wait, first come, first served; the pictures the user waits for (the viewer's, one being rotated) go before thumbnails and exports, each of which lets fewer than 64 pass |
| a neighbour kept ready in the viewer | 512 MiB (134 megapixels) | a bigger one is read when it is shown |

A picture over a limit says so in the viewer and has the plain icon in the grid. Turning a file
has the same limits, but for TIFF, where only the tag changes.

## The library file

SQLite, schema version 2 (`PRAGMA user_version`; older files are brought up to date on opening):

| Table | Holds |
|---|---|
| `roots` | the folders added to the library |
| `folders`, `pictures` | what the scanner found: path, size, date, fingerprint, `missing_since`; marks (`rating` 0–5, `favourite`) and `added` (when the file came to the computer, version 4) |
| `places` | place names looked up online: position to 3 decimals (`lat`, `lon` × 1000), `name`, `country` (version 6) |
| `tags`, `picture_tags` | tags (a tag no picture has any more is removed) |
| `albums`, `album_pictures` | gathered albums and their pictures, in order; `albums.folder`: the library folder pictures from outside are copied or moved into, for that album (version 3) |

Many can read it while one writes (WAL). Writing waits its turn, and never for long: a scan reads the
files first and has the library locked only while it writes what it found, some hundred pictures at a
time. The window's own connection only reads (`query_only`); its changes go through `library::Writer`,
one after the other, so the window never waits for the lock. A scan that fails is done again.

## Paths

| What | Where |
|---|---|
| Library | `~/.local/share/snaps/library.db` |
| Settings | `~/.config/snaps/settings.toml` (`slideshow-interval`, seconds; `share-command`, a list of words; `sort`: `taken`, `name`, `rating` or `added`; `sort-reverse`, true or false; `tab`, the library tab shown last; `xmp-sidecars`, true or false, off unless chosen; `rename-pattern`, `import-pattern`, `export-pattern`, the patterns used last; `import-move`, `places-online`, true or false, off unless chosen; `export-size`, the longest side, 0 the file as it is; `export-folder`; `language`, a language code, else the system's) |
| User stylesheet | `~/.config/snaps/style.css` |
| Thumbnails | `~/.cache/thumbnails/{normal,large,x-large}` (freedesktop spec) |

## D-Bus

`io.github.ostropunk.Snaps` on the session bus, object `/io/github/ostropunk/Snaps` (GApplication
owns the name and puts its own `org.gtk.Application` there too). Paths must be whole (from `/`).
Errors: `io.github.ostropunk.Snaps.Error.Failed`, with a sentence for the user.

| Member | Arguments | Does |
|---|---|---|
| `Open` | `as paths` | as `snaps PATH…` |
| `ShowAlbum` | `s name` | as `snaps --album` |
| `ShowFolder` | `s path` | as `snaps --folder` |
| `AddToAlbum` | `s name, as files, s how, s to` → `u added` | as `snaps add-to-album`; `how`: `copy`, `move`, `add-folder`, or `""` (ask); `to`: `""` or a library folder. Answers once the user has (if asked) |
| `Slideshow` | `as paths, s album, u interval` | as `snaps slideshow`; empty/0: not given |
| `Current` | property `s` | the picture on screen, `""` when none |
| `CurrentChanged` | signal `s path` | it changed (also `PropertiesChanged`) |

`data/io.github.ostropunk.Snaps.service` (installed in `/usr/share/dbus-1/services/`) starts Snaps
for a call when it isn't running. `gdbus introspect --session --dest io.github.ostropunk.Snaps
--object-path /io/github/ostropunk/Snaps` lists it all.

## Icons

The icons Snaps shows on its own pages (`data/icons`) are drawn for it (MIT), so it looks the same
under any icon theme; the rest come from the user's theme.

## Memory and speed targets

- A picture shows within 150 ms of opening it (12 MP JPEG on an ordinary desktop). Measured
  2026-12-07 in the test VM: a 24 MP JPEG decodes in ~200 ms alone, ~400 ms while its two
  neighbours decode alongside; a spinner shows only after 150 ms.
- At most the shown picture and its two neighbours are kept decoded; a 12 MP picture is ~48 MB as
  RGBA, so the viewer stays under ~200 MB.
- The grid asks for thumbnails only for the pictures it shows; the latest asked are made first, on
  half the processor's cores (2–8 threads). Up to 600 thumbnails stay in memory (≈150 MB at
  256 px).
- Thumbnails are 256 px (`large`), 512 px (`x-large`) on a screen scaled 2× or more.
- A library of 100 000 pictures: rescan of an unchanged library under 2 s. Measured 2026-12-07 on
  the build machine (`cargo test --release rescan_speed -- --ignored --nocapture`): 20 000 pictures
  in 400 folders, first scan 0.5 s, rescan 10 ms.
- The scanner waits 0.8 s after a change in the folders, so copying many files is one scan.

## License

Snaps: MIT. Everything above may be used by an MIT program; GTK and libadwaita are linked
dynamically (LGPL). `data/places.tsv` is GeoNames' data (CC BY 4.0: credited in the README and
the package's license files); Nominatim's answers are OpenStreetMap's (ODbL), kept only in the
user's library.
