# Apertiph: specs

This page says what Apertiph is built from: versions, licences, the structure of the code, limits, file paths and
memory. What Apertiph does is in [design.md](design.md).

**On this page:** [Language and toolkit](#language-and-toolkit) · [Crates](#crates) · [The code](#the-code) ·
[Names in the code](#names-in-the-code) · [Limits](#limits) · [The library file](#the-library-file) ·
[Paths](#paths) · [Settings](#settings) · [D-Bus](#d-bus) · [Icons](#icons) ·
[Memory and speed](#memory-and-speed) · [License](#license)

## Language and toolkit

Building Apertiph needs at least Rust 1.85, GTK 4.14, libadwaita 1.8 and GLib 2.80. The table has the versions
that it was built with in December 2026.

| Part | Version | License | Why |
|---|---|---|---|
| Rust | 1.100 (edition 2024) | MIT OR Apache-2.0 | the language |
| GTK | 4.24 | LGPL-2.1-or-later | Wayland, screen readers (AT-SPI, which Orca uses), and fast list views for the grid |
| libadwaita | 1.10 | LGPL-2.1-or-later | light and dark style, the accent colour, a layout that adapts to the window |
| libheif (the system's, shared) | 1.23 | LGPL-3.0-or-later | HEIC and AVIF (its decoders: libde265, aom or dav1d) |
| LibRaw (the system's, shared) | 0.22 | LGPL-2.1-only OR CDDL-1.0 | the previews in camera RAW files |
| librsvg (the system's, shared) | 2.63 | LGPL-2.1-or-later | drawing quick edits (SVG). GTK needs it already |
| crate `gtk4` | 0.11 | MIT | GTK from Rust |
| crate `libadwaita` | 0.9 | MIT | libadwaita from Rust |
| crate `glib` | 0.22 | MIT | the main loop and asynchronous tasks |

**Why LibRaw is called directly.** Apertiph has a few lines of its own that call LibRaw's C functions
(`core/src/raw.rs`). The Rust crates for LibRaw bundle their own copy of it. Another crate, `rawler`, is LGPL-2.1
and compiled in, which would put the terms of the LGPL on Apertiph's program.

## Crates

| Crate | Version | License | For |
|---|---|---|---|
| `image` | 0.25 | MIT OR Apache-2.0 | decoding JPEG, PNG, WebP, GIF, BMP, TIFF, ICO, TGA, QOI and PNM; thumbnails |
| `kamadak-exif` | 0.6 | BSD-2-Clause | date taken, camera, orientation and place |
| `rusqlite` (with SQLite bundled: public domain) | 0.43 | MIT | the library |
| [`tiph`](https://github.com/ostropunk/tiph) (with `notify`, CC0-1.0, for watching folders) | 0.1 | MIT | what Apertiph shares with Digistiph, a sample browser: texts, opening the library, backups of it, careful file handling, watching folders, changing the settings file. It comes from GitHub, in a fixed version |
| `md-5` | 0.11 | MIT OR Apache-2.0 | the thumbnails' file names (the specification uses the MD5 of the URI), fingerprints, and whether an SVG sidecar is as Apertiph wrote it |
| `png` | 0.18 | MIT OR Apache-2.0 | reading and writing the URI and the date in thumbnails |
| `async-channel` | 2 | Apache-2.0 OR MIT | from the scanner's and the thumbnails' threads to the window |
| `moxcms` | 0.7 | BSD-3-Clause OR Apache-2.0 | converting a copy's colours from the picture's colour profile to sRGB. `image` needs it too |
| `gio` | 0.22 (feature `v2_80`) | MIT | handing the command line to the Apertiph that is running, and the D-Bus interface. Both use GApplication's own connection, so there is no second D-Bus library |
| `cairo-rs` | 0.22 | MIT | the surface that librsvg draws quick edits on |
| `clap` | 4 | MIT OR Apache-2.0 | the command line |
| `toml` | 0.9 | MIT OR Apache-2.0 | settings, export and import |
| `serde` (feature `derive`) | 1 | MIT OR Apache-2.0 | the structure of the export file |
| `quick-xml` | 0.41 | MIT | reading XMP sidecars and writing them back with only rating and tags changed; reading quick edits (SVG) |
| `libheif-rs` (feature `v1_17`) | 3 | MIT | libheif from Rust |
| `librsvg-rebind` | 0.3 | MIT | the system's librsvg from Rust |
| `turbojpeg` (links the system's libjpeg-turbo: IJG, BSD-3-Clause, zlib) | 1.5 | Unlicense OR MIT | rotating JPEG files without loss |
| `serde_json` | 1 | MIT OR Apache-2.0 | reading Nominatim's answers (place names online) |
| `thiserror` | 2 | MIT OR Apache-2.0 | typed errors in the core |
| `libc` | 0.2 | MIT OR Apache-2.0 | what Rust's own library lacks: the lock while Snaps' files are copied, and, in tests, limits on file sizes. Most crates here need it too |
| `glib-build-tools` | 0.22 | MIT | only when building: packs the icons into the program |

## The code

The code has three layers. A lower layer never uses a higher one.

1. **The core** does everything that needs no window.
2. **The window** has the pages and the dialogs.
3. **Starting, and the outside** begins the program and takes requests from other programs.

The core is a package of its own, `apertiph-core`, in `core/`. The other two layers are the package `apertiph`, in
`src/`. The core doesn't depend on GTK, so nothing in it can come to need a window or a screen.

### 1. The core

In `core/src/`. `cargo test` runs its unit tests.

**The library:**

| Where | What |
|---|---|
| `library.rs`, `library/` | the library file: see the next table |
| `scanner.rs` | the scanner's thread. It scans when asked, and when the folders change (`tiph` watches them) |
| `turn_log.rs` | how far each file has been rotated while Apertiph runs, so that a picture that was read meanwhile is read again |
| `from_snaps.rs` | the first start after Snaps: see below |

| In `library/` | What |
|---|---|
| `schema` | the tables, and upgrading them |
| `scan` | the library's folders, and scanning them |
| `views` | what the grid and the sidebar show |
| `marks` | ratings, favourites, tags and albums |
| `albums` | albums in albums |
| `add_to_album` | putting pictures in an album by name. It only makes entries, and touches no file |
| `outside` | pictures outside the library's folders: their entries, finding their files again, and pointing one out |
| `transfer` | export and import (TOML) |
| `tests`, `album_tests`, `database_page_tests` | the tests. The last one compares [database.md](database.md) with a real library |

Three parts of the library are in the package `tiph`: opening and upgrading the file, `backup`, and `Writer`, which
makes the window's changes on a thread of its own.

**Pictures and their files:**

| Where | What |
|---|---|
| `folder.rs` | which pictures a folder holds, and in which order |
| `decode.rs` | decoding. One table has the formats, their names and their file endings |
| `heif.rs`, `raw.rs` | HEIC and AVIF through libheif; RAW previews, dates and cameras through LibRaw. (The EXIF reader doesn't know RAF and CR3 files) |
| `info.rs` | what the camera recorded. EXIF is read only here (`info::camera_facts`) |
| `colour_profile.rs` | what a file says of its colours, and converting a copy to sRGB |
| `thumbnails.rs` | the thumbnail cache |
| `zoom.rs` | the arithmetic of zooming |
| `turn.rs` | rotating picture files for good (JPEG, PNG, WebP, BMP, TIFF) |
| `sidecars.rs` | the files beside a picture (XMP, and the SVG of its edits), which are moved and copied with it |
| `xmp.rs` | XMP sidecars (`NAME.EXT.xmp`): only the rating and the tags (`dc:subject`). The rest of the file is kept |
| `names.rs` | name patterns: the tokens, filling them in from a picture's date, position and camera, and names that don't clash |
| `places.rs`, `data/places.tsv` | place names: see below |
| `fsx`, from the package `tiph` | all moving, copying and replacing of files: see below |

**Quick edits:**

| Where | What |
|---|---|
| `edits.rs` | the items, rotating them, undo and redo |
| `edits/crop.rs` | the crop, its shapes and its size |
| `edits/svg.rs` | reading and writing the drawing |
| `edits/draw.rs` | the picture with its edits, as pixels |
| `edits/touch.rs` | where the items are, for choosing, moving and sizing them |
| `edits/finished.rs` | a picture file with its edits, for Send To… and Export… |
| `edits/save.rs` | writing a copy with only pixels |
| `edits/sidecar.rs` | the drawing as a file beside the picture |

**Commands, settings and texts:**

| Where | What |
|---|---|
| `cli.rs` | the command line, and the request that it makes |
| `commands.rs` | the commands that need no window: export, import, backups, restore, and pictures into an album. The window uses the same code |
| `settings.rs` | the settings file |
| `lang.rs`, `data/languages/` | every text by its key (`t!` and `tn!`), in one TOML file for each language, built into the program. `tiph` finds a text and fills it in, and has a few texts about files and backups. The tests in `src/lang_tests.rs` check that the code and all languages agree with English |

**Files.** `fsx` handles a file's name as text, moves and copies files without ever writing over another, and replaces
a file in one step. It is the only code that removes a user's file. It does so only after comparing every byte with
the copy on the disk.

**Place names.** The built-in list has about 65,000 of GeoNames' towns (2.3 MB). A picture gets the biggest town whose
reach covers its position, or else the nearest town within 50 km. The reach grows with the population, so a part of a
big city gets the city's name. Nominatim is asked through `curl`, with one question a second. If no answer comes,
or the server has a fault, Apertiph waits 30 seconds. If it refuses, Apertiph asks no more until it is started again. Its answers are kept in the library's table `places`.

**The first start after Snaps.** Apertiph copies Snaps' library, backups, settings, style and languages. SQLite copies
the library, so this works while Snaps runs too. The copies are made in a folder of their own first.

- If something can't be copied, Apertiph says so and doesn't start. Otherwise it would make an empty library, and
  the copying wouldn't be done again.
- A library that is damaged or gone is taken as it is, and Apertiph then asks about it as it always does.

### 2. The window

In `src/`, with GTK. `tests/grid.sh` and the scripts in `tests/` check it.

| Where | What |
|---|---|
| `window.rs` | the window: its pages, its actions, and requests from outside |
| `grid.rs`, `grid/` | the library page |
| `viewer.rs`, `viewer/` | the viewer page |
| `editor.rs`, `editor/` | the edit page |
| `organise.rs`, `organise/` | the picture menu's actions, for both the grid and the viewer |
| `canvas.rs` | the widget that draws the picture |
| `fitted.rs` | makes a large picture no larger than the screens show it, for the viewer and the edit page |
| `keys.rs`, `keys/` | every key in one table, which the bindings and the shortcuts window are made from. `held` tells which presses are repeats of a key that is held down, and what those may not do |
| `ui.rs` | small parts that the pages and dialogs share: actions, icon buttons, the ☰ button, words for a screen reader, and the question before something is taken away |

| In `grid/` | What |
|---|---|
| `build`, `cells` | the widgets and menus; the thumbnails and tiles in the grid |
| `sidebar` | the tabs, and the rows in the sidebar |
| `sub_album_button` | the button above the pictures of an album that has others in it |
| `thumbnail_loader` | makes thumbnails on threads of their own |
| `actions`, `album_actions` | the page's own actions, and those for an album |
| `events` | what the page does when something happens |
| `focus_and_choice` | the rule for the focus, the choice, and which pictures an action is for |
| `focus` | GTK's side of that rule, and the focus when the layout changes |
| `list_change` | finds what differs in a new list, so that only that changes |

| In `viewer/` | What |
|---|---|
| `build`, `controls`, `info_panel` | the widgets, the bar over the picture, the information panel |
| `input`, `zooming` | keys and pointer; zooming and moving |
| `loading`, `animation`, `slideshow` | reading pictures, playing animations, the slideshow |
| `turning` | rotates the picture on the screen at once, and its file after a moment without keys |

| In `editor/` | What |
|---|---|
| `build` | the widgets and actions |
| `input` | the pointer and the keys |
| `tools` | what the tools make, and how it looks |
| `cropping` | the Crop tool |
| `writing` | the text field |

`editor.rs` itself has undo and redo, and the question about unfinished edits. The canvas draws text, lines and shapes
itself, with librsvg and at the size of the screen, so they follow the pointer. Only what is hidden is put into the
picture's pixels, off the main thread.

| In `organise/` | What |
|---|---|
| `tags`, `albums` | the dialogs for tags and albums. `albums` also has the question about files that won't last, and Find File |
| `files`, `send` | rename, copy, move and trash; Send To… |
| `naming` | the dialog for Rename, Import and Export |
| `turning` | rotating files, off the main thread, with Undo |
| `editing` | opens the edit page once the file isn't being rotated any more, saves the edits, and rotates them with their file |
| `sidecars` | writes sidecars after a change, if that is switched on |
| `undo` | the list of changes |
| `damaged` | a damaged library, and going back to a backup |
| `work` | lets work on files go on to its end when the window is closed |

### 3. Starting, and the outside

In `src/`.

| Where | What |
|---|---|
| `main.rs` | checks the command line, and then runs `app` or `without_screen` |
| `app.rs` | keeps to one Apertiph in each session, takes requests from the command line and D-Bus, and makes the window when it is needed |
| `without_screen.rs` | runs a command where there is no screen and no Apertiph running to hand it to. The core's `commands` does the work, and GTK isn't started. Meanwhile it holds Apertiph's name on D-Bus, so there is still only one at a time |
| `contract.rs`, `contract/` | what other programs can use: `dbus` (the interface) and `style` (the user's stylesheet) |

### Tests

Helpers that both packages use in their tests are in the core's `testutil.rs`, behind its feature `testing`. Only the
window's tests switch that on (`[dev-dependencies]`), never the program. Helpers for tests with a window are in
`src/testutil.rs`. How to run the tests is in the [README](../README.md#testing).

### How the parts are written

- **A page is a plain struct held in an `Rc`:** `LibraryPage`, `Viewer` and `Editor`. `Organiser` is written in the
  same way. A page's widgets are built in its `build.rs`. Its methods are in the files of its folder, by topic, with
  one `impl` block in each file.
- **Callbacks hold the page weakly,** so that closing the window frees it. They have `let weak = Rc::downgrade(self);`
  and then, first in the callback, `let Some(page) = weak.upgrade() else { return };`. `glib::clone!` isn't used: once
  formatted it is no shorter, and asynchronous callbacks must upgrade after their `await`, not before.
- **The pages hear of changes from `Organiser`,** as `Change` events: marks, moved or trashed files, rotated files,
  edits, Undo and a replaced library. The window connects the rest.
- **The core's errors are typed,** such as `rusqlite::Error` and `add_to_album::Error`. The window turns them into
  sentences in a message. The command line and D-Bus send them back as text.

## Names in the code

How functions, variables and types are named, and which word is used for what, is in [names.md](names.md).

## Limits

Every file in a folder that is shown gets a thumbnail, so a file that would take too much memory must be found before
it is decoded. Apertiph therefore reads the picture's size from the start of the file, and counts from that what it
would take (`decode.rs`).

| Limit on | Is | Why |
|---|---|---|
| a picture's pixels, at 4 bytes each | 1 GiB (268 megapixels) | the biggest cameras give 151 megapixels, and phones 200 |
| its decoder, with pixels as the file has them | 2 GiB | 151 megapixels of 16-bit RGB are 870 MiB |
| the colour profile in a PNG, unpacked | 16 MiB plus 4 times the size of the file | it is compressed: 2 MB in the file can become 2 GB |
| one frame of an animation | 256 MiB (67 megapixels) | a 4K screen is 32 MiB |
| an animation kept whole in memory | 256 MiB of frames | a longer one plays too: its frames are read while it plays, one ahead |
| all pictures being decoded at the same time | 2 GiB | the others wait. One picture alone is always let through |

- **A picture over a limit** says so in the viewer, and has the plain icon in the grid.
- **A PNG with a larger colour profile** is shown without it. Copies of it are then made as if its colours were sRGB.
  In JPEG, WebP, TIFF, HEIC and AVIF the profile isn't compressed, so it is never larger than the file.
- **Who waits:** the first to come is served first. The pictures that the user waits for (the viewer's, and one being
  rotated) go before thumbnails and exports. Each of those lets fewer than 64 others pass.
- **Rotating a file** has the same limits, except for TIFF, where only the tag changes.

Other limits:

| Limit | Is |
|---|---|
| changes that Undo can take back | 50 |
| files put in an album at once | 100,000 |
| seconds for each picture in a slideshow | 1 to 3600 (the menu offers 3, 5, 10 and 30) |

## The library file

The library is an SQLite file. Its tables and columns, its versions and how to read it from outside are in
[database.md](database.md).

**Writing.** Only one part of Apertiph can write at a time, and none keeps the others waiting for long:

- A scan reads the files first. It locks the library only while it writes what it found, after every 200 files or
  every second.
- The window's own connection only reads (`query_only`). Its changes go through `library::Writer`, one after the
  other, so the window never waits for the lock.
- A scan that fails is done again.

**Fingerprints.** A fingerprint is an MD5 of the file's size, its first 64 KiB and its last 64 KiB. Quick edits also have
an MD5 of the whole file. One file reached by two paths is known by its device and inode.

## Paths

| What | Where |
|---|---|
| Library | `~/.local/share/apertiph/library.db` |
| Backups of it | `~/.local/share/apertiph/backups/` |
| Your own languages | `~/.local/share/apertiph/languages/` |
| Settings | `~/.config/apertiph/settings.toml` |
| Your own stylesheet | `~/.config/apertiph/style.css` |
| Thumbnails | `~/.cache/thumbnails/{normal,large,x-large}` (the freedesktop specification) |
| Copies to send, with quick edits | `~/.cache/apertiph/sent/`, removed after a day |
| Snaps' folders | `~/.local/share/snaps/` and `~/.config/snaps/`: copied from at the first start, and never changed |

**Backups.** The folder is readable only by the user (0700), and so are the files (0600). Times in the names are in UTC.

| Name | Is |
|---|---|
| `library-YYYY-MM-DD-HHMMSS.db` | the backup of a day |
| `library-…-before-upgrade.db` | made before a newer Apertiph changed the tables |
| `library-…-before-restore.db` | made before going back to another backup |
| `damaged-….db` | a damaged library, as it was |

SQLite's backup API makes the copy, `PRAGMA integrity_check` checks it, and then it is renamed into place.

## Settings

`settings.toml` has only what the user has chosen. Anything that is missing or can't be read has its default.

| Setting | Value | Default |
|---|---|---|
| `language` | a language code, such as `"sv"` | the system's |
| `tab` | the library tab that was shown last | Library |
| `sort` | `"taken"`, `"name"`, `"rating"` or `"added"` | `"taken"` |
| `sort-reverse` | true or false | false |
| `slideshow-interval` | seconds | 5 |
| `share-command` | a list of words: see [Send To…](design.md#send-to) | ostrobar's Share, if it is installed |
| `xmp-sidecars` | true or false: write sidecar files (XMP, and SVG for quick edits) | false |
| `places-online` | true or false: look up place names online | false |
| `import-move` | true or false: move when importing | false |
| `rename-pattern`, `import-pattern`, `export-pattern` | the name patterns that were used last | |
| `export-size` | the longest side in pixels; 0 is the file as it is | 0 |
| `export-folder` | the folder that was exported to last | |

## D-Bus

The name is `io.github.ostropunk.Apertiph` on the session bus, and the object is `/io/github/ostropunk/Apertiph`.
GApplication owns the name, and puts its own `org.gtk.Application` there too. Paths must be whole, from `/`. An error
is `io.github.ostropunk.Apertiph.Error.Failed`, with a sentence for the user.

| Member | Arguments | Does |
|---|---|---|
| `Open` | `as paths` | the same as `apertiph PATH…` |
| `ShowAlbum` | `s name` | the same as `apertiph --album` |
| `ShowFolder` | `s path` | the same as `apertiph --folder` |
| `AddToAlbum` | `s name, as files` → `u added` | the same as `apertiph add-to-album`. With the name `""` it asks which album. If the user is asked, the answer comes after that |
| `Slideshow` | `as paths, s album, u interval` | the same as `apertiph slideshow`. An empty value or 0 means not given |
| `Current` | property `s` | the picture on the screen, or `""` when there is none |
| `CurrentChanged` | signal `s path` | that picture has changed (`PropertiesChanged` is sent too) |

If Apertiph isn't running, a call starts it. For that, `data/io.github.ostropunk.Apertiph.service` is installed in
`/usr/share/dbus-1/services/`. This lists everything:

```sh
gdbus introspect --session --dest io.github.ostropunk.Apertiph --object-path /io/github/ostropunk/Apertiph
```

## Icons

The icons on Apertiph's own pages (`data/icons`) are drawn for it (MIT), so it looks the same with any icon theme. The
rest come from the user's theme.

## Memory and speed

**The viewer:**

- **Target:** a 12-megapixel JPEG shows within 150 ms on an ordinary desktop. A spinner shows only after 150 ms.
- **Measured** in a virtual machine on 2026-12-07: a 24-megapixel JPEG decodes in about 200 ms alone, and in about
  400 ms while its two neighbours are decoded too. So the picture that is opened is read alone, and its neighbours after
  it.
- **The next and the previous picture** are kept ready, as large as the screen shows them, so stepping shows them at
  once. At 2560 × 1440 that takes about 12 MB each. All pixels of a 24-megapixel picture take 96 MB.
- **All pixels of the picture that shows** are read when it is zoomed, or after 0.6 seconds on the screen (but not in a
  slideshow).
- Pictures that are animated, can be seen through, or are hardly larger than the screen are kept whole.
- **Memory, target:** under about 200 MB with 12-megapixel pictures.
- **Memory, measured** on 2026-12-25 on a desktop computer, after a grid that took 110 MB: about 260 MB with 24-megapixel
  pictures at rest. It was about 430 MB before the neighbours were made smaller. Reading a 24-megapixel picture takes
  about 170 MB more for a moment.

**The grid:**

- It asks for thumbnails only for the cells that GTK has filled, which are up to about 960. Those where the grid is
  scrolled to are made first, then those further down, then those above.
- They are made on half of the processor's cores, with 2 to 8 threads.
- Up to 600 thumbnails stay in memory (about 150 MB at 256 pixels).
- They are 256 pixels (`large`), or 512 pixels (`x-large`) if a screen is scaled 2× or more.

**The library:**

- **Target:** scanning an unchanged library of 100,000 pictures takes under 2 seconds.
- **Measured** on 2026-12-07 on a desktop computer, with 20,000 pictures in 400 folders: 0.5 seconds for the first scan,
  and 10 ms for the next. The command is `cargo test --release rescan_speed -- --ignored --nocapture`.
- The scanner waits 0.8 seconds after a change in the folders, so that copying many files gives one scan. If the changes
  go on, it scans after 30 seconds all the same.

## License

Apertiph is under the MIT license. Everything above may be used by a program under MIT. GTK, libadwaita, libheif, LibRaw
and librsvg are linked dynamically, as the LGPL asks.

- `data/places.tsv` is GeoNames' data, under CC BY 4.0. It is credited in the README and in the package's license files.
- Nominatim's answers are OpenStreetMap's data, under ODbL. They are kept only in the user's own library.
