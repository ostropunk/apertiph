# Apertiph: design

Apertiph is a picture viewer for Linux that can also organise. Your folders are your albums; a small
library on top adds what folders can't: tags, ratings, favourites and albums that gather pictures
from several folders. It stands on its own on any Wayland desktop, and offers a few plain entry
points (D-Bus, command line, `.desktop` file) that other programs, such as the ostrobar bar, can use.

It was called Snaps until 2026-12-28. The name was too close to Linux's snap packages.

Crates, versions, memory and licenses are in [specs.md](specs.md); this page says what Apertiph does
and how.

## Principles

- **Your files stay yours.** Apertiph never moves, renames, edits or deletes a picture unless you
  ask it to, and never writes into your picture folders on its own. Everything it learns lives in its
  own library file, which can be thrown away and rebuilt from the folders at any time (except what
  only it knows: tags, ratings and albums; see "Library").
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
- **Free-standing.** No part of Apertiph needs ostrobar or Hyprland. Integration is a contract Apertiph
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
- An animation plays when it shows; `p` or its button in the bar pauses it. With reduced
  motion (or no animations) chosen in the system, it stands still until it is started.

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
Each tab remembers what it showed; Apertiph opens on the tab used last (`tab` in settings.toml).
Their names are never cut short: in a narrower window, or with larger text, the names go under the
icons, then the tabs to the bottom of the grid. In still less room the sidebar and the grid take
turns, each with the tabs, the menu and the window's buttons: the grid with a Back button, and what it
shows in its header bar; a place chosen in the sidebar (a click, Return) shows its pictures. The one
with the focus is the one that shows, the focus stays where it was when the layout changes, and a
sidebar with nothing in it doesn't show alone. The viewer's information then lies over the picture,
and its bar takes two rows. Close and Maximize are always there.

- **Library:** All Pictures, favourites, recently added (files that came to the computer in the last 30 days: their creation time on disk, not when Apertiph first saw them), by rating ("3 stars and
  up"), by tag. A heading shows only when it has something in it.
- **Albums:** the albums, made in Apertiph, as a tree.
- **Folders:** the folders you added to the library (for example `~/Bilder`), as a tree.
  A folder shows its own pictures only, unlike an album.
- **Dates:** year → month, by the date taken (else the file's date).

A tab with nothing to list says so in the grid's place; the Albums tab has a New Album… button
there. The focus goes to it (else to the sidebar or the tabs): it is never nowhere.

Opening a single file or folder from outside (file manager, command line) works without adding it to
the library: Apertiph then is just a viewer.

## Organising

- **Tags, rating (0–5), favourite:** on one picture or a selection.
- **Gathered albums:** a named list of pictures from anywhere; one picture can be in many. An album never
  touches a file: see "Albums point to pictures". It shows in the grid's sort, like everything else.
- **Albums in albums** (user, 2026-12-28): an album can be in one other album, to any depth. What is in it is a
  part of the ones around it too: they show its pictures with their own, each once, and every number counts
  so. An album is one place, not a folder to go through (user, 2026-12-29): the grid
  shows all its pictures together, without tiles for the sub-albums. The sidebar leads to those, and so do
  a button above the pictures, which lists all albums in the outermost one and stays the same in each, and
  Go to Album in a picture's menu, which lists the albums it was put in. An album can't go into itself or
  into one that is in it.
  - **Taken out** of an album, a picture is taken out of those in it too. The message says so, and Undo
    knows each place (of an album deleted since: in the one they were taken out of).
  - **Deleted** (user, 2026-12-29), an album takes the albums in it along, however deep, and all their pictures
    move to the album around it. An outermost one has none: its pictures are then only in the library, and in
    the other albums that have them. The question says how many albums go, and where the pictures stay.
  - **Names** (user, 2026-12-28) differ only within the same place. The window knows an album by its id,
    and lists say the way (“Comics › Hero”). Where a name is typed (the command line, D-Bus, the import
    window), it is first read as the way (`Comics/Hero`), then as a name anywhere; if several have it, Apertiph
    says which there are, and does nothing.
  - **An export** says where each album is, and an import puts it there. One from before there were
    sub-albums goes by the name alone.
- **Where:** the picture menu (F10, or the ☰ button) and keys, in the grid for the chosen pictures
  (none chosen: the one with the focus, whose frame shows then) and in the viewer for the one
  shown. The question before the trash names the picture, or says how many. Each action says what it did in a short note at the bottom
  (also read out by a screen reader).
- **What an action is for** (one rule, in `grid/target.rs`): the pictures that are chosen and belong
  to the place shown now, else the picture with the focus. Focus and choice belong to pictures, not
  to places in the list.
  - The choice ends when the user goes to another tab or place, where the first picture gets the
    focus. It stays when the same place is read again (new files), sorted, or changed by Undo. (A
    place that goes away by itself, such as "5 stars" without any, isn't the user's doing.)
  - A single chosen picture has the focus: whatever moves one moves the other, so that what a screen
    reader says is what is hit. Only Ctrl with an arrow moves the focus alone, on the way to choosing
    more; an action before that does nothing, and Apertiph says which picture is chosen and which has the
    focus.
  - After the user's own Delete, the next picture has the focus and is chosen (the one before, after
    the last), as if it had been clicked. Not after one that failed, in whole or in part, or was
    cancelled. Keys pressed right after the answer wait for that, unless the trash takes more than
    0.3 s.
  - When the picture goes otherwise (rated out of the filter, taken out of the album, gone from the
    disk), the next one gets the focus but isn't chosen: an action does nothing until the user has
    chosen or moved ("Choose a picture first"). If the picture comes back before that, so does its
    choice.
  - Undo gives both to the pictures it brings back.
  - With only a part of the choice left, or none of it in sight (it is scrolled to, and shown if the
    sidebar covers it), Apertiph says so and does it when the key is pressed again; likewise for a key
    pressed just as a slideshow went on.
  - A key held down counts once for Delete, for what presses a button, and for every action that
    changes a picture, so that no more is done than was asked for. A question or a menu isn't
    answered by a press that began before it came up. Held keys that only show things go on: Space,
    Page Down and the arrows through the viewer's pictures.
- **One message at a time:** the latest takes the place of the one before.
  Only an offer nobody asked for (Repair) waits its turn, so that it doesn't take an Undo away.
- **Marks follow the file** when Apertiph moves or renames it, and when it is moved outside Apertiph.
  A picture moved out of the library or trashed keeps its marks in the library, in case it comes
  back (moved out while it is in an album, it stays as one outside the library's folders); one without any is forgotten after 30 days.
- **Whose marks a file gets** when a scan finds it new, or not as the library knows it (marks:
  rating, favourite, tags, albums). The first of these that fits:
  1. The library knows it at this place, with these contents: its own.
  2. A picture with the same contents is gone from another folder, or had another name, and that
     folder is still there with other things in it: it was moved here, and brings its marks. Of
     several, one that has marks goes before one that has none, then the one gone last. (If it has
     no marks, and rule 3 fits too, rule 3 is followed.)
  3. The library knows another picture at this place, which is there, or went less than a minute
     ago: it was saved again, and keeps its marks. (Some programs delete the old file first.) A
     picture that Apertiph itself put in the trash or moved away isn't saved again: what gets its name
     is another picture.
  4. A picture with the same contents may be back: its folder is empty or not there (an unplugged
     disk looks so), or was taken out of the library. This file is taken for a copy: both have the
     marks. Of several, one with the same file name goes first, the one gone last before the others;
     then one that has marks.
  5. Else it is new, and has none.

  The marks of a picture that is gone are never thrown away; they wait for its contents to be found.
  A renamed folder looks like an unplugged disk too: by rule 4 its pictures have their marks all the
  same.
- **Undo** (2026-12-13): every change Apertiph makes when asked goes on one list for the session
  (50 kept): Ctrl+z takes back the latest, a toast's Undo its own. Only real changes go on it.
  Files can change outside Apertiph, so file operations aren't kept past the session. Edits (below,
  and developing RAW if that comes) are kept in the library, not in the file, like darktable: they
  survive a restart, and the original is always there.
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
  go (a write-protected card), both stay and Apertiph says so. Stopped in the middle, there may be a
  file too many, never one missing or half written under a picture's name. What was half written then
  (a hidden `.apertiph-….part`) is removed a day later, when Apertiph scans the folder or writes in it.
  A link that would lead nowhere from its new place isn't moved.
- **Closing the window** never stops work on files: the window goes, Apertiph ends when the work is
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
  (CC BY 4.0, shipped with Apertiph, offline; `{country}` its ISO code). Optional, off by default:
  OpenStreetMap's Nominatim online (ODbL; sends the coordinates, one a second, answers kept in the
  library).
- **Import** (user, 2026-12-13): pictures from a folder, camera card or phone into a library
  folder, named by the pattern, skipping those the library already has (the fingerprint finds
  them, then every byte is compared), into an album if asked. Copies by default; ☰ → Move When Importing (a setting) moves them instead.
- **Export** (user, 2026-12-13): the chosen pictures copied to a folder, named by the pattern;
  optionally smaller (the longest side 3840, 2048 or 1280) and as JPEG, for sharing, without the
  location then. The originals stay as they are.
- **Not now:** retouching, faces, maps, search by content. Editing beyond the quick edits below
  belongs to other programs, which "Open with…" reaches.

### Quick edits (being built; user, 2026-12-21)

Text, hiding a part (blurred or solid), freehand drawing, arrows, shapes and a crop, for a
screenshot or a picture about to be sent. The picture's file is never changed.

- **A view of its own** (user, 2026-12-21), beside the grid and the viewer, with its own bar of
  tools. Edit… (`e`, the picture menu) opens it from the viewer, and from the grid with one picture
  chosen; Done or Escape goes back to where it was opened, on the same picture.
- **One SVG drawing a picture**, in the library (SVG: no format of Apertiph's own). The picture is a
  link in it, the crop its `viewBox`. What another program added is shown and kept as it is.
- **What is hidden stays hidden:** the cover replaces the picture's own pixels, whole ones, before
  anything else is drawn. If another program changed a cover, or the picture is another size than
  when it was edited, the edits can't be used: the viewer shows the picture without them and says
  so; nothing may be sent or exported that way. The library also keeps a hash of the file that
  was edited, all of it: if the file has changed since, Apertiph says to check the covers. The file's
  date isn't used: copying or touching a file changes it, and the edits are still right then.
  Blurring can sometimes be undone by others; a solid cover can't.
- **Tools:** Select, Text, Hide, Draw, Arrow, Shape (box, ellipse, line), Crop. A tool stays until another
  is taken; what it made is chosen, to be moved, sized or changed at once (but for freehand lines,
  so the next can start anywhere). A click chooses what is there. The choices in the bar (colour,
  size, blurred or solid, which shape) are the chosen item's, and the next one's. Everything but
  freehand drawing works by the keys alone.
- **Crop:** in whole pixels, free or in a fixed shape (the original's, 1:1, 4:3, 3:2, 16:9), by the
  pointer, a finger or the keys. The edit page always shows the whole picture, dark where it is
  taken away, so it can be had back; the viewer shows only what is left. A shape is cut from the
  middle of the crop made by hand, not from the shape before it; one that stands stays standing. The
  shape isn't kept: an edit opened again starts with Free. A screen reader is told the size and the
  place.
- **Send To… and Export…** give the picture with its edits, of pixels only: no metadata, no small
  preview of the original. One that can't be made that way (the file has changed since, the edits
  can't be read) isn't given: Send To… then sends none of the pictures. Copies to send lie in
  `~/.cache/apertiph/sent`, for the user alone, and are removed a day later, when something is sent
  again. A format Apertiph can't write (HEIC, RAW …) becomes JPEG, or PNG for one that isn't a photo.
  Copy To, Move To and Rename are for the original.
- **Colours of a copy** are sRGB's: a copy of only the pixels has no colour profile, so those of a
  picture that has one (most phones') are converted. On the screen Apertiph doesn't use profiles yet.
- **A large picture** is shown no larger than the screen, as in the viewer; the edits are made on all
  of its pixels, off the main thread.
- **Text** is typed in a small field beside it and shows on the picture meanwhile; leaving the field
  keeps it, whichever way.
- **Sizes** go by the picture's longer side, so they look the same on a small and a large one.
- **Leaving with unfinished edits asks** (keep, discard, go on), also when another picture is
  opened from outside or the window is closed.
- **Pictures the library has no entry of** have nowhere to keep edits: only Save a Copy… there. (One
  outside its folders has one once it is in an album.)
- **Colours** are told apart by brightness, not only by hue: amber, blue, white, black. Text has an
  outline, so it reads on any background.
- **Rotating the file** turns its edits with it.
- **The grid** shows the picture with its edits and a pencil. Those thumbnails are made anew each time Apertiph
  starts and are kept in memory only: the thumbnail cache is shared, and is about the file.
- **As a file** next to the picture (`photo.jpg.svg`), with sidecar files switched on: the same drawing,
  linked to the picture. It is only for other programs; Apertiph doesn't read it back. Its last line says that
  Apertiph wrote it, with a hash of the rest, so one that somebody else made or changed isn't written over or
  removed. It follows its picture when Apertiph moves, copies, renames or trashes that.

### Albums point to pictures

An album is only entries in the library that point to files (user, 2026-12-25; it replaces the rule of
2026-12-07, that an album holds only pictures from library folders). Several albums can point to one
file. **Nothing done with an album copies, moves, renames or deletes a file**, whichever way it is asked:
the window, `apertiph add-to-album`, D-Bus, the bar. All albums are in the one library file.

- **A picture outside the library's folders** can be in an album where it lies. The library keeps an
  entry for that one file; its folder isn't taken in. The entry has marks and quick edits like any
  other.
  - It shows in its albums, and with the rest in the Library and Dates tabs, with a mark (a frame with an
    arrow out of it, read out as "outside the library's folders"); not under Folders, which are the ones
    the user added. One in a hidden folder of a library folder counts as outside too: no scan looks there.
  - It comes in only by being put in an album. It stays while it is in one, or has a rating, a tag, quick
    edits or is a favourite. When the last of these is taken away it no longer shows, and it is forgotten
    the next time Apertiph starts (until then Undo can give them back).
  - A library folder that is taken out leaves its pictures that are in albums as such entries. A
    library folder added around one makes it a picture like the others.
- **An entry follows its file**, unlike a link. Moved or renamed in Apertiph: always, wherever to. By
  another program: a scan finds it by its fingerprint, in its own folder under another name or anywhere
  in the library's folders. (The folders of pictures outside are watched for what happens to those files
  only.) A file that was first copied into the library and then removed (a move to another disk) is found
  as well: the copy takes its places, and gives them back if the file comes back after all. The same file
  reached through another mount is one picture (its device and inode tell).
  - A copy that the user puts into the album meanwhile stays there beside the file that is back.
  - A rating, a tag or quick edits given to the copy meanwhile stay the copy's. The file that is back has
    its own, as they were: Apertiph can't tell which of the two the user means.
- **A file that isn't there** (deleted by another program, its disk away) stays in its albums as
  "Missing", for as long as it takes; only the album shows it. **Find File…** points it out again: the
  file chosen takes its places in all albums, and its marks if it has none itself. It can also be taken
  out of the album. What Apertiph itself put in the trash doesn't show in albums, and is back in its place
  when it is back.
- **Files that won't last** (in a temporary folder, the session's runtime folder, a program's cache)
  aren't put in: Apertiph says so and offers to save copies in a folder first (file management), and those go
  in. A library folder in such a place is the user's own choice, and is none.
- **All or nothing:** what isn't an ordinary file (a folder, a device, a pipe, a link that leads nowhere),
  isn't a picture, or has a name that isn't text is refused before anything is written, with its name;
  so are more than 100,000 at once. A link outside the library counts as the file it leads to.

### File management

Copy File To…, Move File To…, Rename File…, Import, Export, Move File to Trash: these are about files, and
say so. Before a file that is in albums goes to the trash, the question says in how many. Files are
imported by file management, then put in the album if one was named.

## Library

- One SQLite file in `~/.local/share/apertiph/library.db`.
- **Backups** (user, 2026-12-25), made by SQLite itself (never a plain copy of a file in use), readable
  by the user only, each checked before it counts, in `backups` next to the library:
  - before a newer Apertiph changes the library's tables (without one, it doesn't), and at most once a day
    when something has changed, off the window's thread;
  - the last 7 are kept, and one a month for the 6 months before them; the last 3 made before an upgrade,
    and with them the first of several made less than a day after each other;
  - those made before going back are all kept for 30 days: each may hold work that is nowhere else. None is
    made if a backup holds the same as the present library; that one is then kept for the 30 days
    ([how much it can take](database.md#backups-and-disk-space));
  - the newest good one never goes. One is never written over another, and one from a time to come (the
    clock was ahead) neither counts nor goes;
  - the upgrade is one change, made by one Apertiph while others wait: all of it, or nothing. A library from
    a newer Apertiph isn't opened;
  - `apertiph backups` lists them, `apertiph restore BACKUP` goes back to one; the library there was is kept as
    a backup too (a damaged one, which SQLite can't copy, as its files are; the last 3).
  - A library file that is damaged, or gone while there are backups, is said to be so at the start, with the
    offer to go back to the newest good backup. Apertiph never starts silently with an empty one.
- **What it remembers about each picture:** path, size, file date, date taken, dimensions, and a
  fingerprint (size + a hash of the first and last bytes) so a moved or renamed file is found again
  and keeps its tags.
- **What only the library knows:** tags, ratings, favourites, albums, quick edits. These are worth
  keeping, so Apertiph can export them (one TOML file) and import them again; and, when asked, write
  tags and rating into XMP sidecars next to the pictures, and quick edits into SVG files, so other
  programs see them (off by default, because it writes into your folders). An import never takes the place
  of quick edits that a picture has.
- **Keeping up with the folders:** a scan when Apertiph starts (only what changed since last time, by
  folder date), and a watch on the folders while it runs. A file that is gone isn't
  shown, and stays in the library for 30 days in case it comes back from a move. One with a rating,
  a tag, an album or quick edits, or a favourite, stays for as long as it takes: it may be on a disk
  that is unplugged. A library folder that isn't there is looked for every 30 seconds while Apertiph runs.
- **Thumbnails:** the freedesktop thumbnail cache (`~/.cache/thumbnails`), shared with file managers
  and other viewers: what they made, Apertiph reuses, and the other way round.

## Integration

Apertiph offers; it calls no bar on its own. The one thing it hands on is pictures you send (Send
To…), to a share hub named by a setting: by default the ostrobar bar's Share, when it's installed.

- **`.desktop` file** with the image types it opens, so "Open with" and `xdg-open` find it.
- **Command line** (one Apertiph per session: a second `apertiph` hands its command line to the running
  one and waits for its answer and exit status):
  - `apertiph [FILE|FOLDER]…`: open in the running window (or start one).
  - `apertiph --album NAME` / `--folder PATH`: open the grid there (a folder outside the library opens
    in the viewer).
  - `apertiph add-to-album NAME FILE…`: put pictures into an album (made if needed; `Comics/Hero` is the
    way to one in another) without opening a window. See "Albums point to pictures". The old `--copy`, `--add-folder` and `--to` are gone, and
    D-Bus' `how` and `to`. `--move` is still taken, and means nothing: the bar's "Apertiph album" gives it.
  - `apertiph slideshow [FOLDER|FILE…|--album NAME] [--interval SECONDS]`; without a target, what the
    window shows.
- **D-Bus** (`io.github.ostropunk.Apertiph`, session bus): the same actions, plus `Current` (the picture on screen)
  and a `CurrentChanged` signal, for anything that wants to show or share what you're looking at.
- **Theme:** Apertiph follows the desktop's light/dark and accent through libadwaita, and loads an
  optional user stylesheet (`~/.config/apertiph/style.css`), so a bar or theme switcher can recolour it
  without knowing anything else about it. It may be a link: the file it points to is watched too.
- **Send To…** (Ctrl+Shift+S, the picture menu): the chosen pictures go to a share hub, which asks
  where (the phone, the clipboard …). `share-command` in `settings.toml`, each word on its own,
  `{uris}` the pictures as file: URIs one a line, `{paths}` as full paths, `{label}` a name; not set: `ostrobar share
  send picture {paths} {label}` when `ostrobar` is installed; `[]`: off.
- **`apertiph add-to-album --choose FILE…`**: Apertiph asks which album, in its window (a bar's "Send
  to → Apertiph album" uses it). It moves nothing.

### On the ostrobar side (lives in ostrobar, not here)

- A themeApps entry `apertiph`: `~/.config/apertiph/style.css` a link to the bar's file, so open windows
  follow a theme switch.
- Share's `picture` type (full paths): the bar asks which pill takes the pictures, such as the phone.
- Set as wallpaper (done 2026-12-13, ostrobar d4cace6): Send To… → the bar's "Wallpaper"
  receiver (`bar.wallpaper`): one picture becomes the wallpaper of the current theme
  (`wallpaper.pictures` in the bar's config.json, shown through its hyprpaper setup); Apertiph needs
  nothing of its own for it.
- Perhaps later a pill: slideshow controls, or the latest album.

## Milestones

Each one is usable on its own and ends with its tests passing.

1. **Viewer** (done 2026-12-07): open a file or folder; next/previous, zoom, pan, full screen, info panel; keys and
   screen reader names for all of it. JPEG, PNG, WebP, GIF (animated), BMP, TIFF.
2. **Library and grid** (done 2026-12-07): add folders, scan and watch, thumbnails, the grid, the sidebar's folders.
3. **Organising** (done 2026-12-07): tags, ratings, favourites, albums, views;
   copy/move/rename/trash. Set as wallpaper came with the bar (milestone 5).
4. **Contract** (done 2026-12-07): command line, D-Bus, single window, slideshow, user
   stylesheet; pictures from outside the library in albums (since 2026-12-25 where they lie).
5. **ostrobar side:** themeApps, Share receiver and sender (in the ostrobar repo); Apertiph's Send To…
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
  Apertiph through its D-Bus interface and checking what it reports, including the accessibility tree.
- **CI** runs both on every push.
