# Snaps: specs

What Snaps is built from. What it does is in [design.md](design.md).

## Language and toolkit

| Part | Version (2026-12-07) | License | Why |
|---|---|---|---|
| Rust | 1.100 (edition 2024) | MIT OR Apache-2.0 | |
| GTK | 4.24 | LGPL-2.1-or-later | Wayland, AT-SPI (Orca), fast list views for the grid |
| libadwaita | 1.10 | LGPL-2.1-or-later | light/dark, accent, adaptive layout |
| crate `gtk4` | 0.11 | MIT | Rust bindings |
| crate `libadwaita` | 0.9 | MIT | Rust bindings |
| crate `glib` | 0.22 | MIT | main loop, async tasks |

## Crates

| Crate | Version | License | For |
|---|---|---|---|
| `image` | 0.25 | MIT OR Apache-2.0 | decoding JPEG, PNG, WebP, GIF, BMP, TIFF; thumbnails |
| `kamadak-exif` | 0.6 | BSD-2-Clause | date taken, camera, orientation, place |
| `rusqlite` (bundled SQLite: public domain) | 0.43 | MIT | the library |
| `notify` | 9 | CC0-1.0 | watching folders |
| `zbus` | 6 | MIT | D-Bus interface |
| `clap` | 4 | MIT OR Apache-2.0 | command line |
| `serde`, `toml` | 1 | MIT OR Apache-2.0 | export/import, settings |
| `directories` | 6 | MIT OR Apache-2.0 | XDG paths |

Later (milestone 6), each checked again before use: `libheif-rs` (HEIC/AVIF; libheif is
LGPL-3.0), a RAW preview reader such as `rawler` (LGPL-2.1).

## Paths

| What | Where |
|---|---|
| Library | `~/.local/share/snaps/library.db` |
| Settings | `~/.config/snaps/settings.toml` |
| User stylesheet | `~/.config/snaps/style.css` |
| Thumbnails | `~/.cache/thumbnails/{normal,large,x-large}` (freedesktop spec) |

## Memory and speed targets

- A picture shows within 150 ms of opening it (12 MP JPEG on an ordinary desktop).
- At most the shown picture and its two neighbours are kept decoded; a 12 MP picture is ~48 MB as
  RGBA, so the viewer stays under ~200 MB.
- The grid loads thumbnails only for rows on screen plus one screen ahead.
- A library of 100 000 pictures: rescan of an unchanged library under 2 s.

## License

Snaps: MIT. Everything above may be used by an MIT program; GTK and libadwaita are linked
dynamically (LGPL).
