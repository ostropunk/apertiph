# Apertiph

A picture viewer for Linux that can also organise. Your folders are your albums; a small library on
top adds tags, ratings and albums of pictures from anywhere. It never changes your files unless
you ask.

Early days: the viewer, the library, organising and the command line work (milestones 1–4). See
[docs/design.md](docs/design.md) for what it will do and [docs/specs.md](docs/specs.md) for what
it is built from.

**The name** is aperture and aperitif, with the *ph* of photograph, and is said like "aperitif" without its
middle *i*: *apertif*. Both words come from the Latin *aperire*, to open.

## If you used Snaps

Apertiph was called Snaps before. **Quit Snaps before you install Apertiph.** The first time Apertiph starts,
it copies your library, its backups, your settings, your style and your own languages from Snaps' folders.
That is done once: what you do in Snaps after that doesn't come along. If something can't be copied, such as
when the disk is full, Apertiph says so, doesn't start, and tries again the next time.

- **The command** is `apertiph`, not `snaps`. On D-Bus it is `io.github.ostropunk.Apertiph`.
- **Your pictures** aren't touched. The files with edits beside them (`photo.jpg.svg`) and libraries that
  you exported from Snaps work as before.
- **A style from a theme** that is there already, such as ostrobar's, goes before the one you had in Snaps.
- **Opening pictures:** if pictures opened in Snaps, let them open in Apertiph, all types at once:

  ```sh
  app=io.github.ostropunk.Apertiph.desktop
  xdg-mime default $app $(sed -n 's/^MimeType=//p' /usr/share/applications/$app | tr ';' ' ')
  ```

- **With pacman,** Apertiph takes the place of Snaps. If you have the local repository `[snaps]`, either go
  on using it (`APERTIPH_PACMAN_REPO=/srv/pacman/snaps packaging/arch/local-repo.sh`), or take `[snaps]` out of
  `/etc/pacman.conf` when you add `[apertiph]`. With both, pacman keeps Snaps.
- **To go back to Snaps,** install its package again (`sudo pacman -U …/snaps-….pkg.tar.zst`). Its library is as
  you left it. Then update with `--ignore snaps`, or Apertiph takes its place again.
- **When you are sure that you have everything,** you can remove Snaps' own files: `~/.local/share/snaps`,
  `~/.config/snaps` and `~/.cache/snaps`.

## Use

**The library.** Add the folders your pictures are in (the +); Apertiph finds the pictures in them
and their sub-folders, and keeps watching them. Tabs at the top (Alt+1 to Alt+4) choose what the
list on the left holds: **Library** (All Pictures, Favourites, Recently Added, Ratings, Tags),
**Albums**, **Folders** (the folder tree) or **Dates** (years and months); each tab remembers what
it showed, and Apertiph opens on the tab used last. The list chooses what the grid shows, newest first (by the date the picture was
taken, else the file's date); ☰ → Sort By sorts by date taken, file name, rating or date added,
with Reverse Order to turn it round (remembered). Return or a double click opens a picture; Escape goes back. The viewer's controls are on one see-through bar
along the bottom (previous, the slideshow, next, rotate, zoom, full screen, information, ☰); the
header holds only the title. The bar shows when a picture opens, then fades; move the pointer to
the bottom (or Tab into it) to bring it back. A click on the picture goes to the next one; a
double click zooms. Removing
a folder from the library (−) leaves its pictures where they are.

**Organising.** Choose pictures in the grid (Ctrl+click, Shift+click, Ctrl+a) or open one, then
use the picture menu (☰ or F10; or right-click a picture, long-press it, or press Menu or
Shift+F10) or its keys. With none chosen, the keys act on the picture with the focus;
when the picture they are for has left the list, or is out of sight, Apertiph says so first. Ratings, favourites, tags and albums live in the
library only; the files stay as they are. Rotate, copy, move, rename and trash do change files, and only
when you ask. + makes a new album; **Make Album from Folder…** (a right click or the Menu key on a
folder in the sidebar or the grid, or ☰ with the folder shown) makes one holding that folder's
pictures; **Make Album from Folder and Subfolders…** takes the pictures further down too, folder by
folder, so it works on a folder that holds only sub-folders. In the grid a folder's sub-folders come
first, as folders with four of their pictures on them.

**Albums in albums.** An album can have sub-albums, as many levels as you like: *Comics* with *Hero* and
*Robots* in it. Show an album and choose ☰ → **New Sub-Album…**, or right-click the album in the sidebar
(or press Menu on it). **Move to Another Album…** puts an album that you have already into another, with
all that is in it, or takes it out again.

- **Pictures** in a sub-album are in the album around it too: *Comics* shows all pictures in it and in its
  sub-albums together, each once. So does its slideshow. To see only those of *Hero*, choose it in the
  sidebar, or with the button above the pictures (**All in “Comics”**). Right-click a picture and choose
  **Go to Album** for the album it was put in. **Remove from This Album** in *Comics*
  takes a picture out of *Hero* too, or it would still show; Undo puts it back in both.
- **Names:** *Hero* and *Robots* can both have a *Covers*. Only albums side by side need different names.
- **Deleting** an album deletes its sub-albums too. All their pictures stay in the album around it: with
  *Hero* deleted, its pictures and those of its *Covers* are in *Comics*. With *Comics* deleted, they are
  still in the library, and in any other album that has them. No file is touched.
- **In a command,** write the way to the album: `apertiph --album Comics/Hero`. Its name alone
  finds an album that is in no other, or the only one with that name.

**Rotating** (r, Shift+r) rotates the file itself, so every app shows it rotated: in the viewer the
picture rotates at once and its file once you stop pressing; in the grid, the chosen pictures (also
the two rotate buttons at the left of the header bar). A
camera's orientation tag counts: a picture rotates from the way it is shown. Nothing is lost:
JPEG is rotated losslessly (libjpeg-turbo moves its blocks; a picture whose size isn't a whole
number of blocks loses a strip of a few pixels at one edge, and Apertiph says so); PNG, lossless
WebP and BMP (not the rare compressed ones) have their pixels saved rotated, keeping their other
data; lossy WebP and TIFF, every page of it, get only their orientation tag changed, which some apps
ignore. What another program put behind the picture in its file stays there. GIF and the rest rotate on screen only.
Pictures holding a second picture or a video (motion photos, depth maps) aren't rotated.

| Key | Does |
|---|---|
| Ctrl+1 … Ctrl+5 / Ctrl+0 | rate 1–5 stars / no rating |
| Ctrl+d | favourite (again: not a favourite) |
| r / Shift+r | rotate the file right / left |
| Ctrl+z | undo the latest change (rotating, ratings, tags, albums, renaming, moving, copying, the trash) |
| Menu / Shift+F10 | the picture menu |
| Ctrl+t | tags |
| Ctrl+l | add to an album |
| F2 | rename |
| Ctrl+Shift+c / Ctrl+Shift+m | copy / move to a folder |
| Ctrl+Shift+s | send to (the phone, the clipboard …): see Send To below |
| Delete | move to the trash (asks first); in the grid the next picture is chosen then |

Apertiph keeps what it knows in `~/.local/share/apertiph/library.db` (what is in it:
[docs/database.md](docs/database.md)) and its thumbnails in the shared
thumbnail cache (`~/.cache/thumbnails`), which file managers use too.

**The viewer.** `apertiph [FILE|FOLDER]…`: a file opens with its folder's other pictures around it; a folder opens at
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
| p | pause an animation, or play it |
| f, F11 | full screen (Escape leaves) |
| i | information about the picture |
| Ctrl+o / Ctrl+Shift+o | open a picture / a folder (also in ☰) |
| ? | all keys |
| Escape, Alt+Left | back to the library |
| Alt+1 … Alt+4 (library) | tabs: Library, Albums, Folders, Dates |
| Right / Left (sidebar) | open a folder or go into it / close it or go up (also + and −) |
| Tab / Shift+Tab (library) | out of the grid or the sidebar, to the other parts (arrows move in them) |
| q, Ctrl+w | close |

**Editing.** `e` (or Edit… in the picture menu), in the viewer or on one picture chosen in the grid,
opens the edit page; Done or Escape goes back. Take a tool and drag or click on the picture: text, a
part to hide, freehand drawing, an arrow, or a box, an ellipse or a line (Shift: a square, a circle,
a straight line). Crop shows only a part: drag it out, then its corners, or move it from inside; free
or in a fixed shape (the original's, 1:1, 4:3, 3:2, 16:9). A click chooses what is there, to move, size, change or remove it. A blur can
sometimes be undone by others, so take Solid for passwords and the like. Your file is never changed:
the library keeps the edits, and you can come back and change them. **Save a Copy…** writes a new
picture (JPEG, PNG or WebP, without metadata). Send To… and Export… give such a copy too, with
nothing of what is hidden or cropped away; if the file has changed since it was edited, they give
nothing and say so. **Copy To, Move To and Open With use the picture without its
edits.** The grid shows the picture with its edits, and a small pencil; file managers, which share the
other thumbnails, show the file as it is.

| Key (edit page) | Does |
|---|---|
| s, t, h, d, a, b, c | the tools: Select, Text, Hide, Draw, Arrow, Shape, Crop |
| Return | put one in the middle, or change the chosen text; Crop: the middle half |
| Space | choose the next item |
| arrows / Shift+arrows | move / size the chosen item, or the crop with the Crop tool (with Ctrl by one pixel) |
| Delete | remove it; Crop: show all of the picture again |
| Ctrl+z / Ctrl+Shift+z | undo / redo |
| Ctrl+s | save a copy |
| Ctrl+Return | done |

**Slideshow.** F5 (or ☰ → Slideshow) shows the viewer's pictures, or the grid's from the chosen
one, in full screen, round and round. Space pauses, Escape or F5 stops; ☰ → Slideshow Interval
sets the seconds (3, 5, 10 or 30, remembered).

With the pointer: Ctrl+wheel or pinch zooms, the wheel steps through pictures (scrolls when zoomed
in), dragging moves a zoomed picture, a double click switches between fit and 100%.

**From the command line** (a running Apertiph gets it; `apertiph --help` for all):

| Command | Does |
|---|---|
| `apertiph [FILE\|FOLDER]…` | show them in the viewer |
| `apertiph --album NAME` / `--folder PATH` | show an album / a library folder in the grid |
| `apertiph add-to-album NAME FILE…` | put pictures into an album (made if needed, also in another: `Comics/Hero`), no window |
| `apertiph slideshow [FOLDER\|FILE…\|--album NAME] [--interval SECONDS]` | a slideshow |
| `apertiph export FILE` | write ratings, favourites, tags and albums to a TOML file |
| `apertiph import FILE` | add the marks in such a file to the library (nothing is taken away) |
| `apertiph backups` | list the backups of the library |
| `apertiph restore BACKUP` | go back to one of them (`latest`: the newest good one); the library there is now is kept |

`add-to-album`, `export`, `import`, `backups` and `restore` also work where there is no screen, as over ssh or in a timer.

**Albums point to pictures.** Nothing done with an album copies, moves, renames or deletes a file, and
several albums can have the same picture. It can lie anywhere: one outside the library's folders gets an
entry of its own (its folder isn't taken in), with ratings, tags and edits like the others, and shows
with a small mark. If the file is moved or renamed, Apertiph finds it again: always when Apertiph did it, else
in the same folder or in the library's folders. If it is gone, or its disk isn't connected, it stays in
the album as **Missing**; **Find File…** in its menu points it out. A picture in a folder for temporary
files wouldn't last: Apertiph asks where to save a copy of it first.

Other programs can do the same over D-Bus (`io.github.ostropunk.Apertiph`, see
[docs/specs.md](docs/specs.md#d-bus)), and read the picture on screen. A stylesheet in
`~/.config/apertiph/style.css` goes over the theme, and is read again whenever it changes (a link
too: the file it points to). `apertiph add-to-album --choose FILE…` asks which album, in the window.

**Send To…** (Ctrl+Shift+s, in the picture menu) hands the chosen pictures to a share hub, which
asks where they go: with the ostrobar bar installed its Share (the phone, the clipboard, and
Wallpaper for one picture: the wallpaper of the bar's current theme). Another
hub: `share-command = ["my-share", "{uris}", "{label}"]` in `~/.config/apertiph/settings.toml`
(`{uris}`: file: URIs, one a line; `{paths}`: full paths instead); `share-command = []` turns it off. A picture with edits goes as a
copy that is kept for a day only: for a wallpaper, save a copy of your own and send that.

Pictures are known by their ending, else by their first bytes (a download that lost its `.jpg`
is still found); a toast then offers **Repair**, which gives it the right ending (also **Repair File
Name** in the picture menu; Undo puts the old name back). Formats: JPEG, PNG (also animated), WebP (also animated), GIF (also animated), BMP, TIFF, ICO,
TGA, QOI, PNM, HEIC and AVIF (through libheif), and camera RAW (CR2, CR3, NEF, ARW, DNG, RAF, ORF,
RW2, PEF and more), shown by the preview the camera put in the file (through LibRaw); developing
the raw data is left to a raw developer such as darktable. The info panel and the Dates tab read
a RAW's date and camera through LibRaw too, so RAF and CR3 files (which the EXIF reader doesn't
know) get them as well.

**Names by a pattern.** **Rename File…** (F2), on one picture or many, names them by a pattern: plain
text around tokens, which the dialog's buttons put in: `{date}` (when it was taken, else the file's
date; `{date:%Y%m%d}` takes any strftime format), `{time}`, `{place}` (the town at the picture's
GPS position), `{country}` (its code, `SE`), `{camera}`, `{n}` (a counter; `{n:3}` three digits)
and `{name}` (the old name). Date and place can be typed in for all. A token with nothing to fill
it is left out with its separator, the ending stays the picture's own, names that would clash get
" (2)", and the preview shows the new names before anything happens. Undo (Ctrl+z) takes it back.
With more than one picture chosen, **Rename Files…** and **Export…** also show in the grid's header bar;
a folder's menu in the sidebar (right click, or the Menu key) has **Rename Pictures…** and
**Export Pictures…** for all its pictures.

- **Import Pictures…** (☰) brings pictures from a folder, a camera card or a phone (one with a
  `DCIM` folder that is mounted is chosen for you) into a library folder, named by a pattern
  (`/` makes folders: `{date:%Y}/{name}`, the default, sorts them by year), optionally into an
  album. Pictures the library has already are left out. It copies; **Move When Importing** (☰, or
  the switch in the dialog) moves them instead.
- **Export…** (the picture menu) copies the chosen pictures to a folder, named by a pattern, as
  they are or smaller (3840, 2048 or 1280 px on the longest side) as JPEG, without the camera's
  data and the place, for sharing.
- **Places** come from GeoNames' list of towns of 5,000 people or more, built into Apertiph: nothing
  leaves the computer. **Look Up Places Online** (☰, off by default) asks OpenStreetMap's
  Nominatim instead (finer names, in your language; it sends the pictures' positions, one a
  second, needs `curl`, and keeps the answers in the library).

**Languages.** English and Swedish are built in; Apertiph follows the system's language, or
`language = "sv"` in `~/.config/apertiph/settings.toml`. Every text is looked up by a key in a file a
language (`data/languages/`), so another language, or your own wording of a few texts, is one file
in `~/.local/share/apertiph/languages/<code>.toml`: see [data/languages/README.md](data/languages/README.md).

**Keeping your marks.** Ratings, favourites, tags, albums and edits live only in the library. ☰ →
**Export Library…** (or `apertiph export FILE`) writes them to one TOML file; **Import Library…** (or
`apertiph import FILE`) adds them to a library again, on this computer or another. Pictures are found
by their path, else by their fingerprint, so files moved or renamed since are still found. A picture
that has edits in the library already keeps those.

**Write Sidecar Files** (☰, off by default) also writes each picture's rating and tags to `NAME.EXT.xmp`
next to it when you change them, where darktable, digiKam and others read them; a sidecar that is
already there (darktable's, say) keeps everything else in it. A picture's edits go to `NAME.EXT.svg`
when you change them: a drawing over the picture, which a browser or Inkscape opens. It links to your
file, so what you hid is still in the picture beside it. To give a picture away, use Send To… or Export….
Apertiph doesn't read the drawing back, and leaves an SVG alone that it didn't write or that was changed since.
Whoever wrote it, an XMP sidecar goes with its picture when Apertiph renames, moves, copies, imports or
trashes that, and back with Undo. So does an SVG that Apertiph wrote.

Apertiph also keeps **backups** of the library file, in `~/.local/share/apertiph/backups` (for you only):
one a day when something has changed (the last 7, and one a month for 6 months before them), and one
before a newer Apertiph changes it. `apertiph backups` lists them, `apertiph restore latest` (or a name from the
list) goes back to one; the library there was is kept too. If the file is damaged or gone, Apertiph says so
when it starts and offers the newest good backup.

## Build

Needs Rust 1.85 or newer, GTK 4.14+ and libadwaita 1.8+ (with their development files).

```sh
cargo build --release      # → target/release/apertiph
cargo test
```

`data/io.github.ostropunk.Apertiph.desktop` (to `/usr/share/applications/`) makes it show up under
"Open with"; `data/io.github.ostropunk.Apertiph.service` (to `/usr/share/dbus-1/services/`) starts it
for a D-Bus call.

On Arch, `packaging/arch/PKGBUILD` builds a package from the committed `main` of `~/src/apertiph`
(another checkout: `APERTIPH_REPO=/path`) that installs all of the above to `/usr`.
`packaging/arch/local-repo.sh` builds it into a local pacman repository, so pacman (and yay)
install and update Apertiph like any other package. Once, set up the repository (outside the home
folder: pacman downloads as the `alpm` user):

```sh
sudo install -d -o "$USER" -g "$USER" /srv/pacman/apertiph
printf '\n[apertiph]\nSigLevel = Optional TrustAll\nServer = file:///srv/pacman/apertiph\n' | sudo tee -a /etc/pacman.conf
```

Then, after each change on `main`:

```sh
packaging/arch/local-repo.sh   # build, into the repository
sudo pacman -Syu               # or yay: installs or updates Apertiph with the rest
```

**Going back to an older version:** a newer Apertiph may change the library file (your ratings, tags, albums and
edits; no picture) the first time it starts, and an older one refuses a library it doesn't know. A copy from
before the change is kept, so:

1. Quit Apertiph.
2. Install the older package without starting it: `sudo pacman -U /var/cache/pacman/pkg/apertiph-….pkg.tar.zst`.
   Pacman keeps those that were installed there; the repository has only the newest, as `local-repo.sh`
   removes the one before.
3. Put a copy of the file `~/.local/share/apertiph/backups/library-…-before-upgrade.db` in the place of
   `~/.local/share/apertiph/library.db`, and remove `library.db-wal` and `library.db-shm` next to it.

What was done since the update (ratings, tags, albums, edits) is lost by that; keep a copy of the
`library.db` there was if you may want it. The next `sudo pacman -Syu` installs the newer Apertiph again, and that
changes the library again. `sudo pacman -Syu --ignore apertiph` leaves the older one.

Or straight from the PKGBUILD, in a terminal: `cd packaging/arch && makepkg -si`.

## Testing

- `cargo test`: decoding, EXIF, name patterns and place names, folder order, zoom arithmetic, the library (scanning, moved and
  missing pictures, the folder tree, marks, tags, albums, views, export and import), putting
  pictures into albums (every file stays where it is, byte for byte), backups of the library and going back to one, rotating files, XMP sidecars, HEIC/AVIF, the command line, the D-Bus calls
  and the thumbnail cache. It makes its own pictures. RAW previews are checked on camera files:
  `APERTIPH_RAW_SAMPLES=DIR cargo test` (free samples: raw.pixls.us, CC0).
- `tests/grid.sh`: the tests that need a window (`window_…`), on GTK's broadway backend, which shows nothing on the
  desktop: what an action is for while the list changes, Delete and Undo, large text and little room, the slideshow,
  messages, and closing the window while there is work to finish. With `cage` installed it also runs those that press
  real keys (`keys_…`, with `tests/keyboard.py`), in a Wayland session without a screen. `cargo test` leaves all of
  these out, so run it too before each commit, as the CI does.
- `tests/commands.sh`: the commands where there is no screen, with and without a D-Bus session, and one for an Apertiph that is open.
- In a Wayland session on a test machine (it types into the session):
  `tests/make-pictures.sh DIR`, then `tests/screenshots.sh target/release/apertiph DIR OUT` takes a
  screenshot of every viewer screen; `tests/library-shots.sh target/release/apertiph DIR OUT` goes
  through the library in a home of its own (from the empty start to a restart) and prints `FAIL:`
  lines for what didn't work; `tests/organise-shots.sh target/release/apertiph DIR OUT` rates, tags,
  makes an album, renames, copies, moves and trashes, checking the library file and the disk (it
  also needs ydotool); `tests/turn-shots.sh target/release/apertiph DIR OUT` rotates pictures in the
  grid and the viewer and undoes, checking the files with ImageMagick; `tests/controls-shots.sh
  target/release/apertiph DIR OUT` checks the viewer's bar (fading in and out, its buttons, making
  room for a toast), the picture menu on a right click and the Menu key, and the grid's rotate
  buttons (it moves the pointer with Hyprland and ydotool);
  `tests/names-shots.sh target/release/apertiph DIR OUT` renames many by a pattern (also from the header buttons and a folder's right-click menu), exports (smaller)
  and imports from a card, each with Undo;
  `tests/crop-shots.sh target/release/apertiph DIR OUT` crops by the pointer and the keys, rotates and
  exports what is cropped, tiles the edit page with large text, and holds Return and Ctrl+Z down;
  `tests/asking-shots.sh target/release/apertiph DIR OUT` turns the settings in ☰ on and off, and
  deletes an album and removes a folder, each first cancelled;
  `tests/sub-albums-shots.sh target/release/apertiph DIR OUT` has albums in albums;
  `tests/albums-shots.sh target/release/apertiph DIR OUT` has pictures outside the library, a missing one,
  Find File… and a damaged library, also with large text in a narrow window;
  `tests/menus-shots.sh target/release/apertiph DIR OUT` opens the picture menu with quick keys and clicks on
  a busy machine, shows the albums' questions in Swedish, and goes back to a backup with the window open;
  `tests/language-shots.sh target/release/apertiph DIR OUT` checks the Swedish texts, a language
  file of the user's own and the `language` setting (the other tests run Apertiph in English);
  `tests/formats-shots.sh target/release/apertiph DIR RAWDIR OUT` shows HEIC, AVIF and RAWs, writes
  XMP sidecars, and exports and imports; `tests/contract-shots.sh target/release/apertiph DIR OUT` drives the command
  line, add-to-album (from outside the library, refusals, the question, cancel; no file touched), D-Bus, the slideshow and
  the stylesheet (for starting by D-Bus it needs the `.service` file in
  `~/.local/share/dbus-1/services`, with its `Exec` pointing at the binary); `tests/a11y.py`, with Apertiph open, prints what a screen reader sees.
  `G_MESSAGES_DEBUG=apertiph` logs how long each picture took to decode.

License: MIT. The icons in `data/icons` are drawn for Apertiph, under the same license.
`data/places.tsv` is made from [GeoNames](https://www.geonames.org) (`packaging/places.sh`),
under CC BY 4.0.
