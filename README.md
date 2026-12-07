# Snaps

A picture viewer for Linux that can also organise. Your folders are your albums; a small library on
top adds tags, ratings and albums gathered from several folders. It never changes your files unless
you ask.

Early days: the viewer works (milestone 1); the library and organising come next. See
[docs/design.md](docs/design.md) for what it will do and [docs/specs.md](docs/specs.md) for what
it is built from.

## Use

`snaps [FILE|FOLDER]…`: a file opens with its folder's other pictures around it; a folder opens at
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

- `cargo test`: decoding, EXIF, folder order, zoom arithmetic. It makes its own pictures.
- In a Wayland session on a test machine (it types into the session):
  `tests/make-pictures.sh DIR`, then `tests/screenshots.sh target/release/snaps DIR OUT` takes a
  screenshot of every screen; `tests/a11y.py`, with Snaps open, prints what a screen reader sees.
  `G_MESSAGES_DEBUG=snaps` logs how long each picture took to decode.

License: MIT. The icons in `data/icons` are drawn for Snaps, under the same license.
