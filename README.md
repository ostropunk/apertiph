# Snaps

A picture viewer for Linux that can also organise. Your folders are your albums; a small library on
top adds tags, ratings and albums gathered from several folders. It never changes your files unless
you ask.

Early days: the viewer, the library and organising work (milestones 1–3). See
[docs/design.md](docs/design.md) for what it will do and [docs/specs.md](docs/specs.md) for what
it is built from.

## Use

**The library.** Add the folders your pictures are in (the + above the folder list); Snaps finds
the pictures in them and their sub-folders, and keeps watching them. The folder list on the left,
with All Pictures on top, chooses what the grid shows, newest first (by the date the picture was
taken, else the file's date). Return or a double click opens a picture; Escape goes back. Removing
a folder from the library (−) leaves its pictures where they are.

**Organising.** Choose pictures in the grid (Ctrl+click, Shift+click, Ctrl+a) or open one, then
use the picture menu (☰ or F10) or its keys. Ratings, favourites, tags and albums live in the
library only; the files stay as they are. Copy, move, rename and trash do change files, and only
when you ask. The sidebar gathers Favourites, Recently Added, Ratings, Albums, Tags and Dates;
+ makes a new album.

| Key | Does |
|---|---|
| Ctrl+1 … Ctrl+5 / Ctrl+0 | rate 1–5 stars / no rating |
| Ctrl+d | favourite (again: not a favourite) |
| Ctrl+t | tags |
| Ctrl+l | add to an album |
| F2 | rename |
| Ctrl+Shift+c / Ctrl+Shift+m | copy / move to a folder |
| Delete | move to the trash (asks first) |

Snaps keeps what it knows in `~/.local/share/snaps/library.db` and its thumbnails in the shared
thumbnail cache (`~/.cache/thumbnails`), which file managers use too.

**The viewer.** `snaps [FILE|FOLDER]…`: a file opens with its folder's other pictures around it; a folder opens at
its first picture. Pictures can also be dropped onto the window.

| Key | Does |
|---|---|
| Right, Space, Page Down | next picture |
| Left, Backspace, Page Up | previous picture |
| Home / End | first / last picture |
| + / − | zoom in / out (around the pointer, if it's over the picture) |
| 0 | fit to the window |
| 1 | show at 100% |
| arrows (zoomed in) | move the picture |
| r / Shift+r | turn right / left (the view, not the file) |
| f, F11 | full screen (Escape leaves) |
| i | information about the picture |
| Ctrl+o / Ctrl+Shift+o | open a picture / a folder |
| ? | all keys |
| Escape, Alt+Left | back to the library |
| q, Ctrl+w | close |

With the pointer: Ctrl+wheel or pinch zooms, the wheel steps through pictures (scrolls when zoomed
in), dragging moves a zoomed picture, a double click switches between fit and 100%.

Formats: JPEG, PNG (also animated), WebP (also animated), GIF (also animated), BMP, TIFF, ICO,
TGA, QOI, PNM.

## Build

Needs Rust 1.85 or newer, GTK 4.14+ and libadwaita 1.8+ (with their development files).

```sh
cargo build --release      # → target/release/snaps
cargo test
```

`data/io.github.ostropunk.Snaps.desktop` makes it show up under "Open with".

## Testing

- `cargo test`: decoding, EXIF, folder order, zoom arithmetic, the library (scanning, moved and
  missing pictures, the folder tree, marks, tags, albums, views) and the thumbnail cache. It makes its own pictures.
- In a Wayland session on a test machine (it types into the session):
  `tests/make-pictures.sh DIR`, then `tests/screenshots.sh target/release/snaps DIR OUT` takes a
  screenshot of every viewer screen; `tests/library-shots.sh target/release/snaps DIR OUT` goes
  through the library in a home of its own (from the empty start to a restart) and prints `FAIL:`
  lines for what didn't work; `tests/organise-shots.sh target/release/snaps DIR OUT` rates, tags,
  makes an album, renames, copies, moves and trashes, checking the library file and the disk (it
  also needs ydotool); `tests/a11y.py`, with Snaps open, prints what a screen reader sees.
  `G_MESSAGES_DEBUG=snaps` logs how long each picture took to decode.

License: MIT. The icons in `data/icons` are drawn for Snaps, under the same license.
