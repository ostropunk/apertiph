# Apertiph

A picture viewer for Linux that can also organise. Your folders are your albums. A small library adds tags,
ratings, and albums of pictures from anywhere. Apertiph never changes your files unless you ask it to.

**What works today:** viewing, the library, organising, albums, quick edits, renaming, importing, exporting and the
command line. Apertiph is young, and there is no released version yet: you [build it yourself](#build). On Arch
Linux you can build a package.

**The name** is aperture and aperitif, with the *ph* of photograph, and is said like "aperitif" without its
middle *i*: *apertif*. Both words come from the Latin *aperire*, to open.

## More to read

- [docs/design.md](docs/design.md): what Apertiph does, and how it behaves in every case
- [docs/specs.md](docs/specs.md): what it is built from, its limits, file paths and D-Bus
- [docs/database.md](docs/database.md): what is in the library file
- [data/languages/README.md](data/languages/README.md): adding a language

**On this page:** [If you used Snaps](#if-you-used-snaps) · [The library](#the-library) · [The viewer](#the-viewer) ·
[Organising](#organising) · [Albums](#albums) · [Rotating](#rotating) · [Editing](#editing) ·
[Renaming, importing and exporting](#renaming-importing-and-exporting) · [Send To](#send-to) ·
[Keeping your marks safe](#keeping-your-marks-safe) · [Commands](#commands) · [Formats](#formats) ·
[Languages](#languages) · [Build](#build) · [Testing](#testing) · [License](#license)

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

## The library

Add the folders that your pictures are in, with the + button. Apertiph finds the pictures in them and in their
sub-folders, and keeps watching for new ones. If you remove a folder from the library (the − button), its pictures stay
where they are.

**The tabs** at the top choose what the list on the left holds:

| Tab | Lists |
|---|---|
| **Library** (Alt+1) | All Pictures, Favourites, Recently Added, Ratings and Tags |
| **Albums** (Alt+2) | your albums |
| **Folders** (Alt+3) | the folders, as a tree |
| **Dates** (Alt+4) | years and months |

What you choose in the list shows in the grid. Each tab remembers what it showed, and Apertiph opens on the tab that you
used last.

**In the grid,** the newest pictures come first, by the date taken, or by the file's date if there is none. ☰ → Sort By
sorts by date taken, file name, rating or date added, and Reverse Order turns the list round. Apertiph remembers your
choice. A folder's sub-folders come before its pictures, each as a folder with up to four small pictures on it.

**Opening a picture:** press Return or double click. Escape goes back.

| Key in the library | Does |
|---|---|
| Alt+1 … Alt+4 | the tabs |
| Return | open the picture |
| Ctrl+Space, Shift+arrows | choose more pictures |
| Ctrl+a | choose all |
| Right / Left in the list on the left (also + / −) | open a folder or go into it / close it or go up |
| Tab / Shift+Tab | to the other parts of the window (the arrows move inside a part) |

## The viewer

`apertiph [FILE|FOLDER]…` opens pictures. With a file, you can step to the other pictures in its folder. A folder opens at
its first picture. You can also drop pictures onto the window.

**The controls** are on a see-through bar along the bottom: previous, the slideshow, next, rotate, zoom, full screen,
information and the ☰ menu. The bar shows when a picture opens, and then fades. To get it back, move the pointer to the
bottom of the picture, or press Tab.

**With the pointer:**

- A click goes to the next picture. A double click switches between fitting the window and 100%.
- The wheel steps through the pictures. Ctrl+wheel or a pinch zooms.
- While zoomed in, drag the picture or use the wheel to move it.

| Key | Does |
|---|---|
| Right, Space, Page Down | next picture |
| Left, Backspace, Page Up | previous picture |
| Home / End | first / last picture |
| + / − | zoom in / out (around the pointer, if it is over the picture) |
| 0 | fit to the window |
| 1 | show at 100% |
| arrows (zoomed in) | move the picture |
| p | pause an animation, or play it |
| F5 | start the slideshow, or stop it |
| f, F11 | full screen (Escape leaves) |
| i | information about the picture |
| Ctrl+o / Ctrl+Shift+o | open a picture / a folder (also in ☰) |
| F10 | the ☰ menu |
| ? | all keys |
| Escape, Alt+Left | back to the library |
| q, Ctrl+w | close |

**The slideshow** (F5, or ☰ → Slideshow) shows the pictures in full screen, and starts over after the last one. From the
grid it begins with the chosen picture. Space pauses it, and Escape or F5 stops it. ☰ → Slideshow Interval sets the time
for each picture: 3, 5, 10 or 30 seconds.

## Organising

Choose pictures in the grid (Ctrl+click, Shift+click or Ctrl+a), or open one. Then use the keys below or the picture menu.
The picture menu opens with a right click, a long press, the Menu key or Shift+F10. Its items are also in the ☰ menu.

If no picture is chosen in the grid, the keys are for the picture that has the focus. If a picture that you mean has left
the list or is out of sight, Apertiph says so first.

| Key | Does |
|---|---|
| Ctrl+1 … Ctrl+5 / Ctrl+0 | rate 1–5 stars / no rating |
| Ctrl+d | favourite (again: not a favourite) |
| Ctrl+t | tags |
| Ctrl+l | add to an album |
| r / Shift+r | rotate the file right / left |
| e | edit |
| F2 | rename |
| Ctrl+Shift+c / Ctrl+Shift+m | copy / move to a folder |
| Ctrl+Shift+s | [Send To…](#send-to) |
| Delete | move to the trash (asks first). In the grid, the next picture is then chosen |
| Ctrl+z | undo the latest change |
| Menu / Shift+F10 | the picture menu |

**What changes your files, and what doesn't.** Ratings, favourites, tags, albums and edits are only in the library, and
the files stay as they are. Rotate, move, rename and trash change your files, copy makes new ones, and all of them only
when you ask. Undo takes back any of these changes.

## Albums

**Making one:** use the + button, or press Ctrl+l to put the chosen pictures in a new album. You can also make one from a
folder. Right-click the folder in the list or the grid, press Menu on it, or use ☰ while it shows:

- **Make Album from Folder…** takes the pictures in that folder.
- **Make Album from Folder and Subfolders…** also takes those further down. So it works on a folder that has only
  sub-folders in it.

### Albums point to pictures

Nothing that you do with an album copies, moves, renames or deletes a file. Several albums can have the same picture.

- **A picture can lie anywhere.** If it is outside the library's folders, it shows with a small sign. You can rate, tag and
  edit it like the others. The rest of its folder isn't added.
- **If a file is moved or renamed,** Apertiph finds it again. It always does if you moved it in Apertiph. If another program
  did, it looks in the same folder and in the library's folders.
- **If a file is gone,** or its disk isn't connected, the picture stays in the album as **Missing**. **Find File…** in its
  menu lets you point out where it is now.
- **If a file is in a folder for temporary files,** it wouldn't last. Apertiph then asks where to save a copy first.

### Albums in albums

An album can have sub-albums, in as many levels as you like: *Comics* with *Hero* and *Robots* in it.

- **Make one:** show an album and choose ☰ → **New Sub-Album…**, or right-click the album in the list (or press Menu on it).
- **Move one:** **Move to Another Album…** puts an album into another, with all that is in it, or takes it out again.
- **What shows:** *Comics* shows its own pictures and those of its sub-albums together, each once. So does its slideshow.
  To see only those of *Hero*, choose it in the list, or with the button above the pictures (**All in “Comics”**).
- **Which album is it in?** Right-click a picture and choose **Go to Album**.
- **Take a picture out:** **Remove from This Album** in *Comics* takes the picture out of *Hero* too, or it would still
  show. Undo puts it back in both.
- **Names:** *Hero* and *Robots* can both have a *Covers*. Only albums side by side need different names.
- **Delete one:** its sub-albums go too, and all their pictures stay in the album around it. If you delete *Hero*, its
  pictures and those of its *Covers* are in *Comics*. If you delete *Comics*, they are still in the library, and in any other
  album that has them. No file is touched.

## Rotating

`r` and Shift+r rotate the file itself, so every program shows it rotated. In the viewer, the picture rotates at once, and
its file when you stop pressing the key. In the grid, the chosen pictures are rotated, and the header bar has two buttons
for it.

A picture rotates from the way it is shown, so a camera's orientation tag counts. What happens to the file depends on its
format:

| Format | How |
|---|---|
| JPEG | without loss, as libjpeg-turbo moves the picture's blocks. If the size isn't a whole number of blocks, a strip of a few pixels at the edge is lost, and Apertiph says so |
| PNG, lossless WebP, BMP | the pixels are saved rotated, and the other data is kept. (Not the rare compressed BMP files) |
| Lossy WebP, TIFF (every page) | only the orientation tag is changed, which some programs ignore |
| GIF and the others | on the screen only |

Pictures that hold a second picture or a video (motion photos and depth maps) aren't rotated. Other data that a program has
put after the picture in its file stays there.

## Editing

`e`, or Edit… in the picture menu, opens the edit page. You can write text, hide a part, draw freehand, add an arrow, a box,
an ellipse or a line, and crop. **Your file is never changed.** The library keeps the edits, and you can come back and change
them.

- **Use a tool:** take it, then drag or click on the picture. With Shift you get a square, a circle or a straight line.
- **Change something:** a click chooses what is there, to move, size, change or remove it.
- **Crop:** drag out the part to keep. Then drag its corners, or move it from inside. The crop is free or in a fixed shape:
  the original's, 1:1, 4:3, 3:2 or 16:9.
- **Finish:** Done or Escape goes back.

**Hiding passwords and the like:** choose Solid. Others can sometimes undo a blur.

**Giving the picture away:** use one of these. The copies have nothing of what is hidden or cropped away, and no metadata.

- **Save a Copy…** on the edit page writes a new picture (JPEG, PNG or WebP).
- **Send To…** and **Export…** give a copy with the edits. If the file has changed since you edited it, they give nothing
  and say so.

**Copy To and Move To use the picture without its edits.** File managers show it without them too. Apertiph's grid shows the
edits, and a small pencil. Animated pictures can't be edited.

| Key on the edit page | Does |
|---|---|
| s, t, h, d, a, b, c | the tools: Select, Text, Hide, Draw, Arrow, Shape, Crop |
| Return | put one in the middle, or change the chosen text; with Crop: the middle half |
| Space | choose the next item |
| arrows / Shift+arrows | move / size the chosen item, or the crop with the Crop tool (with Ctrl by one pixel) |
| Delete | remove the chosen item; with Crop: show all of the picture again |
| Ctrl+z / Ctrl+Shift+z | undo / redo |
| Ctrl+s | save a copy |
| Ctrl+Return | done |
| Escape | leave the choice, then the page |

## Renaming, importing and exporting

**Rename File…** (F2), **Import Pictures…** and **Export…** name the files by a pattern. A pattern is plain text with tokens in
it. The dialog has a button for each token:

| Token | Becomes |
|---|---|
| `{date}` | the date taken, or the file's date if there is none. `{date:%Y%m%d}` takes any strftime format |
| `{time}` | the time |
| `{place}` | the town at the picture's GPS position |
| `{country}` | the country's code, such as `SE` |
| `{camera}` | the camera |
| `{n}` | a counter. `{n:3}` has three digits |
| `{name}` | the old name |

- You can type in a date and a place for all the pictures.
- A token with nothing to fill it is left out, with its separator.
- The file's ending always stays, and names that would clash get " (2)".
- The dialog shows the new names before anything happens, and Ctrl+z takes it back.

**Rename many:** choose them, and use F2 or **Rename Files…** in the grid's header bar. For all pictures in a folder, use
**Rename Pictures…** in the folder's menu in the list (right click, or the Menu key).

**Import Pictures…** (☰) brings pictures from a folder, a camera card or a phone into one of the library's folders, and into
an album if you like.

- A card or phone with a `DCIM` folder that is mounted is chosen for you.
- `/` in the pattern makes folders. The default, `{date:%Y}/{name}`, sorts the pictures by year.
- Pictures that the library already has are left out.
- The pictures are copied. **Move When Importing** (in ☰, or the switch in the dialog) moves them instead.

**Export…** (the picture menu, or the grid's header bar with several pictures chosen) copies the chosen pictures to a folder.
**Export Pictures…** in a folder's menu does it for the whole folder. The copies are like the originals, or smaller for
sharing: JPEG with 3840, 2048 or 1280 pixels on the longest side, without the camera's data and the place.

**Place names** come from GeoNames' list of towns of 5,000 people or more, which is built into Apertiph. Nothing leaves the
computer. **Look Up Places Online** (☰, off by default) asks OpenStreetMap's Nominatim instead. It gives finer names, in your
language. It sends the pictures' positions, one a second, and keeps the answers in the library. It needs `curl`.

## Send To

**Send To…** (Ctrl+Shift+s, or the picture menu) hands the chosen pictures to a *share hub*, a program that asks where they
are to go. With the ostrobar bar installed, that is its Share. It offers the phone, the clipboard and, for one picture, the
wallpaper of the bar's current theme.

For another program, add this to `~/.config/apertiph/settings.toml`:

```toml
share-command = ["my-share", "{uris}", "{label}"]
```

`{uris}` is the pictures as `file:` URIs, one on each line, and `{label}` a name for them. Use `{paths}` for full paths
instead. `share-command = []` turns Send To… off.

A picture with edits is sent as a copy that is kept for only a day. For a wallpaper, save a copy of your own and send that.

## Keeping your marks safe

Your *marks* (ratings, favourites, tags and albums) and your edits are only in the library,
`~/.local/share/apertiph/library.db`. Apertiph makes backups of it, and you can export it.

**Backups** are in `~/.local/share/apertiph/backups`, and only you can read them. Apertiph makes one a day if something has
changed. It keeps the last 7, and one a month for the 6 months before them. It also makes one before a newer Apertiph changes
the library.

- `apertiph backups` lists them.
- `apertiph restore latest`, or a name from the list, goes back to one. The library that was there is kept too.
- If the library file is damaged or gone, Apertiph says so when it starts, and offers the newest good backup.

**Export and import.** ☰ → **Export Library…** (or `apertiph export FILE`) writes the marks and edits to one TOML file.
**Import Library…** (or `apertiph import FILE`) adds them to a library, on this computer or another. Pictures are found by
their path, or else by their contents, so files that were moved or renamed since are still found. A picture that already has
edits in the library keeps those.

**Sidecar files.** With **Write Sidecar Files** (☰, off by default), Apertiph also writes files beside your pictures when you
change something:

| File | Holds | For |
|---|---|---|
| `NAME.EXT.xmp` | rating and tags | darktable, digiKam and others. If the file is already there, everything else in it is kept |
| `NAME.EXT.svg` | the edits, as a drawing over the picture | a browser or Inkscape. Apertiph doesn't read it back, and leaves alone an SVG that it didn't write or that was changed since |

**The SVG file links to your picture, so what you hid is still in the picture beside it.** To give a picture away, use Send
To… or Export….

An XMP file goes with its picture when Apertiph renames, moves, copies, imports or trashes that, and comes back with Undo. It
doesn't matter which program wrote it. An SVG goes along if Apertiph wrote it.

**Thumbnails** are in the shared cache, `~/.cache/thumbnails`, which file managers use too.

## Commands

A running Apertiph gets the command. `apertiph --help` shows all of them.

| Command | Does |
|---|---|
| `apertiph [FILE\|FOLDER]…` | show them in the viewer |
| `apertiph --album NAME` / `--folder PATH` | show an album / a library folder in the grid |
| `apertiph add-to-album NAME FILE…` | put pictures into an album, without a window. The album is made if it isn't there |
| `apertiph add-to-album --choose FILE…` | the same, but Apertiph asks which album, in its window |
| `apertiph slideshow [FOLDER\|FILE…\|--album NAME] [--interval SECONDS]` | a slideshow |
| `apertiph export FILE` | write ratings, favourites, tags, albums and edits to a TOML file |
| `apertiph import FILE` | add what is in such a file to the library. Nothing is taken away |
| `apertiph backups` | list the backups of the library |
| `apertiph restore BACKUP` | go back to one of them (`latest`: the newest good one). The library there is now is kept |

- **A sub-album** is written with the album around it: `apertiph --album Comics/Hero`. Its name alone finds an album that is
  in no other, or the only one with that name.
- **Without a screen,** as over ssh or in a timer, you can use `add-to-album`, `export`, `import`, `backups` and `restore`.

**Other programs** can do the same over D-Bus (`io.github.ostropunk.Apertiph`), and read which picture is on the screen: see
[docs/specs.md](docs/specs.md#d-bus).

**Your own colours:** a stylesheet in `~/.config/apertiph/style.css` goes over the theme. Apertiph reads it again whenever it
changes. It can also be a link, and then the file that it points to counts.

## Formats

- **Pictures:** JPEG, PNG, WebP, GIF, BMP, TIFF, ICO, TGA, QOI, PNM, and HEIC and AVIF (through libheif). PNG, WebP and GIF
  can be animated.
- **Camera RAW:** CR2, CR3, NEF, ARW, DNG, RAF, ORF, RW2, PEF and more (through LibRaw). Apertiph shows the preview that the
  camera put in the file, and reads its date and camera. To develop the raw data, use a program such as darktable.

Apertiph knows a picture by the ending of its name, or else by its first bytes. So a download that lost its `.jpg` is still
found. A message then offers **Repair**, which adds the right ending. **Repair File Name** in the picture menu does the same.
Undo puts the old name back.

## Languages

English and Swedish are built in. Apertiph follows the system's language, or `language = "sv"` in
`~/.config/apertiph/settings.toml`. To add a language, or to change a few texts, make one file in
`~/.local/share/apertiph/languages/<code>.toml`: see [data/languages/README.md](data/languages/README.md).

## Build

You need Rust 1.85 or newer, GTK 4.14 or newer and libadwaita 1.8 or newer. You also need libheif, LibRaw, librsvg,
libjpeg-turbo and cairo. All of them with their development files.

```sh
cargo build --release      # → target/release/apertiph
cargo test
```

Two files make Apertiph a part of the desktop:

| File | Goes to | For |
|---|---|---|
| `data/io.github.ostropunk.Apertiph.desktop` | `/usr/share/applications/` | "Open with" in other programs |
| `data/io.github.ostropunk.Apertiph.service` | `/usr/share/dbus-1/services/` | starting Apertiph for a D-Bus call |

### On Arch

**One package, by hand:** `cd packaging/arch && makepkg -si`, in a terminal. `packaging/arch/PKGBUILD` builds the committed
`main` of `~/src/apertiph` and installs everything above to `/usr`. For another checkout, set `APERTIPH_REPO=/path`.

**A local pacman repository** lets pacman (and yay) install and update Apertiph like any other package. Set it up once. It
lies outside the home folder, as pacman downloads as the user `alpm`:

```sh
sudo install -d -o "$USER" -g "$USER" /srv/pacman/apertiph
printf '\n[apertiph]\nSigLevel = Optional TrustAll\nServer = file:///srv/pacman/apertiph\n' | sudo tee -a /etc/pacman.conf
```

Then, after each change on `main`:

```sh
packaging/arch/local-repo.sh   # build, into the repository
sudo pacman -Syu               # or yay: installs or updates Apertiph with the rest
```

### Going back to an older version

A newer Apertiph may change the library file the first time it starts. (The file has your ratings, tags, albums and edits, but
no pictures.) An older Apertiph refuses a library that it doesn't know. A backup from before the change is kept, so you can go
back:

1. Quit Apertiph.
2. Install the older package without starting it: `sudo pacman -U /var/cache/pacman/pkg/apertiph-….pkg.tar.zst`. Pacman keeps
   the packages that were installed there. The repository has only the newest, as `local-repo.sh` removes the one before.
3. Copy `~/.local/share/apertiph/backups/library-…-before-upgrade.db` to `~/.local/share/apertiph/library.db`, in place of the
   file there. Remove `library.db-wal` and `library.db-shm` beside it.

**You lose what you did since the update:** ratings, tags, albums and edits. Keep a copy of the newer `library.db` first if you
may want it.

The next `sudo pacman -Syu` installs the newer Apertiph again, which changes the library again. `sudo pacman -Syu --ignore
apertiph` keeps the older one.

## Testing

Run these three before each commit. GitHub runs them for every push:

| Command | Tests |
|---|---|
| `cargo test` | everything that needs no window: reading pictures, the library, albums, backups, rotating, sidecars, names, the command line, D-Bus calls and thumbnails |
| `tests/grid.sh` | the tests that need a window (`window_…`), which shows nothing on the desktop (GTK's broadway backend): what an action is for while the list changes, Delete and Undo, large text and little room, the slideshow, messages, and closing the window while there is work to finish |
| `tests/commands.sh` | the commands where there is no screen, with and without a D-Bus session, and one for an Apertiph that is open |

- `cargo test` makes its own pictures. To check RAW previews too, give it camera files: `APERTIPH_RAW_SAMPLES=DIR cargo test`.
  There are free ones at raw.pixls.us (CC0).
- If `cage` is installed, `tests/grid.sh` also runs the tests that press real keys (`keys_…`, with `tests/keyboard.py`), in a
  Wayland session without a screen. GitHub skips those.

### In a Wayland session

**Run these on a test machine,** as they type into the session, and some move the pointer. Each uses a home folder of its own,
apart from `screenshots.sh`. The top of each script says which programs it needs. First make the pictures, then run a script:

```sh
tests/make-pictures.sh DIR
tests/library-shots.sh target/release/apertiph DIR OUT
```

They put screenshots in `OUT`, and print a line with `FAIL` for each thing that didn't work.

| Script | Goes through |
|---|---|
| `screenshots.sh` | every screen of the viewer, for looking at |
| `library-shots.sh` | the library, from the empty start to a restart |
| `folders-shots.sh` | sub-folders in the grid, and albums made from folders |
| `organise-shots.sh` | rating, tags, an album, rename, copy, move and trash, checked in the library file and on the disk |
| `albums-shots.sh` | pictures outside the library, a missing one, Find File… and a damaged library, also with large text in a narrow window |
| `sub-albums-shots.sh` | albums in albums |
| `turn-shots.sh` | rotating and undoing, with the files checked by ImageMagick |
| `controls-shots.sh` | the viewer's bar, the picture menu and the grid's rotate buttons |
| `edit-shots.sh` | hiding parts, keeping, undoing and discarding edits, and saving a copy |
| `edit-tools-shots.sh` | each tool on the edit page |
| `crop-shots.sh` | cropping by the pointer and the keys, rotating and exporting the result, large text, and keys held down |
| `names-shots.sh` | renaming many by a pattern, exporting smaller copies and importing from a card, each with Undo |
| `asking-shots.sh` | the settings in ☰, and the questions before an album is deleted or a folder removed |
| `menus-shots.sh` | the picture menu with quick keys and clicks on a busy machine, the albums' questions in Swedish, and going back to a backup with the window open |
| `language-shots.sh` | the Swedish texts, a language file of the user's own, and the `language` setting |
| `formats-shots.sh` | HEIC, AVIF and RAW, XMP sidecars, export and import. It takes `DIR RAWDIR OUT` |
| `contract-shots.sh` | the command line, `add-to-album`, D-Bus, the slideshow and the stylesheet |

- For `contract-shots.sh` to test starting by D-Bus, the `.service` file must be in `~/.local/share/dbus-1/services`, with its
  `Exec` pointing at the program.
- `tests/a11y.py` prints what a screen reader sees in an Apertiph that is open.
- `G_MESSAGES_DEBUG=apertiph` logs how long each picture took to decode.

## License

MIT. The icons in `data/icons` are drawn for Apertiph, under the same license. `data/places.tsv` is made from
[GeoNames](https://www.geonames.org) (`packaging/places.sh`), under CC BY 4.0.
