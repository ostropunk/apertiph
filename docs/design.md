# Snaps: design

Snaps is a picture viewer for Linux that can also organise. Your folders are your albums; a small
library on top adds what folders can't: tags, ratings, favourites and albums that gather pictures
from several folders. It stands on its own on any Wayland desktop, and offers a few plain entry
points (D-Bus, command line, `.desktop` file) that other programs, such as the ostrobar bar, can use.

Crates, versions, memory and licenses are in [specs.md](specs.md); this page says what Snaps does
and how.

## Principles

- **Your files stay yours.** Snaps never moves, renames, edits or deletes a picture unless you
  ask it to, and never writes into your picture folders on its own. Everything it learns lives in its
  own library file, which can be thrown away and rebuilt from the folders at any time (except what
  only it knows: tags, ratings and gathered albums; see "Library").
- **Fast first.** A picture opens before the library has looked at anything. The library fills in
  the background.
- **Keyboard and screen reader from the start.** Every action has a key; every control has a name
  that Orca reads. Nothing is reachable only by pointer.
- **No words in the code** (user, 2026-12-13), like ostrobar: the code holds keys, the texts are
  in a file a language, English the fallback; users add a language, or change a few texts, with a
  file of their own. Whole sentences get a key (never pieced together), numbers their language's
  plural forms.
- **Nothing that can't be done shows** (user, 2026-12-13). A control or menu item appears only
  when it would do something: the grid's rotate buttons fade in once a picture is chosen; the
  menus hold only what applies (no greyed-out items); the viewer hides stepping and the slideshow
  with one picture, zoom and rotating without one shown.
- **Free-standing.** No part of Snaps needs ostrobar or Hyprland. Integration is a contract Snaps
  offers to anyone; the bar adapts on its side.

## What it shows

### The viewer

One picture, filling the window.

- Next/previous within the folder or album it was opened from (arrows, space, backspace).
- Zoom: fit, 1:1, in/out with keys, pinch and wheel; pan by dragging or arrow keys while zoomed.
- Rotate the picture (the file, see Organising) and full screen.
- One see-through bar along the bottom holds every control (previous, the slideshow, next,
  rotate, zoom, full screen, information, ☰); the header bar only the title, nothing twice
  (user, 2026-12-13). It shows when the viewer opens and fades after 2.5 s; it comes back with
  the pointer near the bottom (not on any move), or the focus in it (it fades by opacity, so Tab
  reaches it), and stays while either is there or its menu is open. A toast lifts it.
- A click on the picture steps to the next one (not while zoomed in, where dragging pans; a
  double click zooms instead).
- The picture menu on a right click, a long press, or Menu / Shift+F10, in the viewer and on a
  grid picture (which is chosen first unless it already is).
- An info panel (key `i`): file name, size, dimensions, date taken, camera, place if the file has
  one, tags and rating.
- Slideshow (F5, also from the grid: its pictures, from the chosen one): full screen, round and
  round, 3/5/10/30 s (the menu's Slideshow Interval, remembered). Space pauses, Escape or F5 stops,
  arrows step and start the count again.

### The grid

Thumbnails of a folder or album, newest first by default (date taken, else file date). The menu's
Sort By chooses date taken, file name (natural: 2 before 10), rating (newest first within one) or
date added, and Reverse Order turns the whole list round; the same for every folder, album and
view, remembered. Choose a picture to view it; select several to act on them together.

A folder's sub-folders come first, each a folder in the accent colour with up to four small
pictures on it: its own, else (or then) those found further down. Opening one shows that folder,
as the sidebar would; its menu (right click, Menu key) is the folder's. They can't be chosen, so
Select All and the picture actions take only pictures.

### The sidebar and its tabs

Four tabs in the middle of the header bar (Alt+1 to Alt+4; chosen 2026-12-13 over tabs above the
sidebar) choose what the sidebar lists; the chosen place's name and count sit above the sidebar.
Each tab remembers what it showed; Snaps opens on the tab used last (`tab` in settings.toml).

- **Library:** All Pictures, favourites, recently added (files that came to the computer in the last 30 days: their creation time on disk, not when Snaps first saw them), by rating ("3 stars and
  up"), by tag. A heading shows only when it has something in it.
- **Albums:** the gathered albums, made in Snaps.
- **Folders:** the folders you added to the library (for example `~/Bilder`), as a tree.
  A folder is an album: it holds what is in it, nothing more.
- **Dates:** year → month, by the date taken (else the file's date).

Opening a single file or folder from outside (file manager, command line) works without adding it to
the library: Snaps then is just a viewer.

## Organising

- **Tags, rating (0–5), favourite:** on one picture or a selection.
- **Gathered albums:** a named list of pictures from anywhere in the library; one picture can be in
  many. Removing it from an album never touches the file. It shows in the grid's sort,
  like everything else.
- **Where:** the picture menu (F10, or the ☰ button) and keys, in the grid for the chosen pictures
  and in the viewer for the one shown. Each action says what it did in a short note at the bottom
  (also read out by a screen reader).
- **Marks follow the file** when Snaps moves or renames it, and when it is moved outside Snaps.
  A picture moved out of the library or trashed keeps its marks in the library, in case it comes
  back; one without any is forgotten after 30 days.
- **Whose marks a file gets** when a scan finds it new, or not as the library knows it (marks:
  rating, favourite, tags, albums). The first of these that fits:
  1. The library knows it at this place, with these contents: its own.
  2. A picture with the same contents is gone from another folder, or had another name, and that
     folder is still there with other things in it: it was moved here, and brings its marks. Of
     several, one that has marks goes before one that has none, then the one gone last. (If it has
     no marks, and rule 3 fits too, rule 3 is followed.)
  3. The library knows another picture at this place, which is there, or went less than a minute
     ago: it was saved again, and keeps its marks. (Some programs delete the old file first.) A
     picture that Snaps itself put in the trash or moved away isn't saved again: what gets its name
     is another picture.
  4. A picture with the same contents may be back: its folder is empty or not there (an unplugged
     disk looks so), or was taken out of the library. This file is taken for a copy: both have the
     marks. Of several, one with the same file name goes first, the one gone last before the others;
     then one that has marks.
  5. Else it is new, and has none.

  The marks of a picture that is gone are never thrown away; they wait for its contents to be found.
  A renamed folder looks like an unplugged disk too: by rule 4 its pictures have their marks all the
  same.
- **Undo** (2026-12-13): every change Snaps makes when asked goes on one list for the session
  (50 kept): Ctrl+z takes back the latest, a toast's Undo its own. Only real changes go on it.
  Files can change outside Snaps, so file operations aren't kept past the session. Later edit
  modes (developing RAW, quick edits) keep their edits in the library, not in the file, like
  darktable: their history survives a restart, and the original is always there.
- **Rotating the file** (r, Shift+r, Ctrl+z undoes; 2026-12-13): every app shows it rotated. JPEG
  through libjpeg-turbo's lossless transform (trimming a partial block strip if it must), PNG,
  lossless WebP and BMP by saving their pixels rotated with their other data kept, lossy WebP and
  TIFF by their orientation tag; EXIF orientation is counted, set to normal after, and the EXIF
  thumbnail's link cut. Motion photos and MPF files are refused. The viewer rotates on screen at
  once and writes after 0.7 s of rest (or when it moves on, or the window is closed); thumbnails are made again.
- **File actions, only when asked:** copy or move to a folder, rename, delete (to the trash, via the
  desktop's trash, never at once), set as wallpaper (through whatever the desktop offers; see
  "Integration").
- **A move never loses a picture:** to another disk it is a copy with the file's date and extended
  attributes, written to the disk, read back and compared; only then the original goes. If it can't
  go (a write-protected card), both stay and Snaps says so. Stopped in the middle, there may be a
  file too many, never one missing or half written under a picture's name. What was half written then
  (a hidden `.snaps-….part`) is removed a day later, when Snaps scans the folder or writes in it.
  A link that would lead nowhere from its new place isn't moved.
- **Closing the window** never stops work on files: the window goes, Snaps ends when the work is
  done, and the desktop's notification says how it went.
- **Names by a pattern** (user, 2026-12-13): renaming one picture or many, importing and exporting
  all name files by one pattern: plain text (prefix, suffix) around tokens, `{date}`
  (`{date:%Y%m%d}`: any strftime format), `{time}`, `{place}`, `{country}`, `{camera}`, `{name}` (the
  old name), `{n}` (a counter, `{n:3}` three digits). Date and place come from the pictures (EXIF:
  date taken, else the file's date; GPS) or are typed in the dialog for all; a picture without a
  place gets nothing there (and the separator next to it goes too). The ending is always the picture's own. Names that would
  clash get " (2)"…; a live preview shows the new names. Import and export also take `/` in it
  (`{date:%Y}/{date}_{n}`: folders by year). Undo for all.
- **Place names** from GPS: the nearest town in GeoNames' list of towns of 5,000 people or more
  (CC BY 4.0, shipped with Snaps, offline; `{country}` its ISO code). Optional, off by default:
  OpenStreetMap's Nominatim online (ODbL; sends the coordinates, one a second, answers kept in the
  library).
- **Import** (user, 2026-12-13): pictures from a folder, camera card or phone into a library
  folder, named by the pattern, skipping those the library already has (the fingerprint finds
  them, then every byte is compared), into an album if asked. Copies by default; ☰ → Move When Importing (a setting) moves them instead.
- **Export** (user, 2026-12-13): the chosen pictures copied to a folder, named by the pattern;
  optionally smaller (the longest side 3840, 2048 or 1280) and as JPEG, for sharing, without the
  location then. The originals stay as they are.
- **Not now:** editing pixels, faces, maps, search by content. Cropping and editing belong to other
  programs, which "Open with…" reaches.

### Pictures from outside the library

An album holds only pictures from the library, never a file somewhere else (user, 2026-12-07: no
albums of pictures from here and there). A picture from outside (a screenshot sent to an album,
one opened from a file manager) is brought in first, in one of these ways:

- **Copy** or **move** it into a library folder. Each album remembers the folder it copies into;
  the question shows it, with "Change…" to pick another library folder. The same picture already
  there isn't copied again; another file with its name gets "name (2).png".
- **Add its folder** to the library: all of that folder's pictures come in.

Without `--copy`, `--move` or `--add-folder` (or `how` over D-Bus), Snaps asks, in its window.

## Library

- One SQLite file in `~/.local/share/snaps/library.db`.
- **What it remembers about each picture:** path, size, file date, date taken, dimensions, and a
  fingerprint (size + a hash of the first and last bytes) so a moved or renamed file is found again
  and keeps its tags.
- **What only the library knows:** tags, ratings, favourites, gathered albums. These are worth
  keeping, so Snaps can export them (one TOML file) and import them again; and, when asked, write
  tags and rating into XMP sidecars next to the pictures so other programs see them (off by default,
  because it writes into your folders).
- **Keeping up with the folders:** a scan when Snaps starts (only what changed since last time, by
  folder date), and a watch on the folders while it runs. A file that is gone isn't
  shown, and stays in the library for 30 days in case it comes back from a move. One with a rating,
  a tag or an album, or a favourite, stays for as long as it takes: it may be on a disk that is
  unplugged. A library folder that isn't there is looked for every 30 seconds while Snaps runs.
- **Thumbnails:** the freedesktop thumbnail cache (`~/.cache/thumbnails`), shared with file managers
  and other viewers: what they made, Snaps reuses, and the other way round.

## Integration

Snaps offers; it calls no bar on its own. The one thing it hands on is pictures you send (Send
To…), to a share hub named by a setting: by default the ostrobar bar's Share, when it's installed.

- **`.desktop` file** with the image types it opens, so "Open with" and `xdg-open` find it.
- **Command line** (one Snaps per session: a second `snaps` hands its command line to the running
  one and waits for its answer and exit status):
  - `snaps [FILE|FOLDER]…`: open in the running window (or start one).
  - `snaps --album NAME` / `--folder PATH`: open the grid there (a folder outside the library opens
    in the viewer).
  - `snaps add-to-album NAME FILE… [--copy|--move|--add-folder] [--to FOLDER]`: put pictures into
    an album (made if needed) without opening a window. See "Pictures from outside the library".
  - `snaps slideshow [FOLDER|FILE…|--album NAME] [--interval SECONDS]`; without a target, what the
    window shows.
- **D-Bus** (`io.github.ostropunk.Snaps`, session bus): the same actions, plus `Current` (the picture on screen)
  and a `CurrentChanged` signal, for anything that wants to show or share what you're looking at.
- **Theme:** Snaps follows the desktop's light/dark and accent through libadwaita, and loads an
  optional user stylesheet (`~/.config/snaps/style.css`), so a bar or theme switcher can recolour it
  without knowing anything else about it. It may be a link: the file it points to is watched too.
- **Send To…** (Ctrl+Shift+S, the picture menu): the chosen pictures go to a share hub, which asks
  where (the phone, the clipboard …). `share-command` in `settings.toml`, each word on its own,
  `{uris}` the pictures as file: URIs one a line, `{label}` a name; not set: `ostrobar share
  sendFrom snaps picture {uris} {label}` when `ostrobar` is installed; `[]`: off.
- **`snaps add-to-album --choose FILE…`**: Snaps asks which album, in its window (a bar's "Send
  to → Snaps album" uses it).

### On the ostrobar side (lives in ostrobar, not here)

- A themeApps entry `snaps`: `~/.config/snaps/style.css` a link to the bar's file, so open windows
  follow a theme switch.
- Share's `picture` type (file: URIs): its receiver `bar.snaps` ("Snaps album":
  `snaps add-to-album --choose --move`), capture's "Send to…" under the last screenshot, the
  phone and Copy taking pictures, and `share sendFrom` (an app's own receiver left out) for
  Snaps' Send To….
- Set as wallpaper (done 2026-12-13, ostrobar d4cace6): Send To… → the bar's "Wallpaper"
  receiver (`bar.wallpaper`): one picture becomes the wallpaper of the current theme
  (`wallpaper.pictures` in the bar's config.json, shown through its hyprpaper setup); Snaps needs
  nothing of its own for it.
- Perhaps later a pill: slideshow controls, or the latest album.

## Milestones

Each one is usable on its own and ends with its tests passing.

1. **Viewer** (done 2026-12-07): open a file or folder; next/previous, zoom, pan, full screen, info panel; keys and
   screen reader names for all of it. JPEG, PNG, WebP, GIF (animated), BMP, TIFF.
2. **Library and grid** (done 2026-12-07): add folders, scan and watch, thumbnails, the grid, the sidebar's folders.
3. **Organising** (done 2026-12-07): tags, ratings, favourites, gathered albums, views;
   copy/move/rename/trash. Set as wallpaper came with the bar (milestone 5).
4. **Contract** (done 2026-12-07): command line, D-Bus, single window, slideshow, user
   stylesheet; pictures from outside the library are copied, moved or their folder added.
5. **ostrobar side:** themeApps, Share receiver and sender (in the ostrobar repo); Snaps' Send To…
   and `add-to-album --choose`. Set as wallpaper: the bar's Wallpaper receiver (2026-12-13).
6. **More formats:** HEIC/AVIF (done 2026-12-13, libheif), then RAW previews (done 2026-12-13,
   LibRaw: the camera's embedded preview; date and camera through LibRaw for RAF/CR3), export/import
   (one TOML file; pictures found by path, else fingerprint; import adds, never takes away) and XMP
   sidecars (`NAME.ext.xmp`, rating and `dc:subject` only, the rest of an existing sidecar kept):
   all done 2026-12-13.
7. **Names, import, export** (user, 2026-12-13): the name pattern for renaming one picture or
   many, place names (GeoNames, Nominatim optional), import from a folder or card, export copies
   (renamed, optionally smaller).

## Testing

- **Unit tests** for the library: scan, fingerprints and moves, missing files, albums, export/import.
  They run on a folder of generated pictures; no real photos in the repo.
- **Interface tests** in a headless Wayland session (the same kind of VM as ostrobar's), driving
  Snaps through its D-Bus interface and checking what it reports, including the accessibility tree.
- **CI** runs both on every push.
