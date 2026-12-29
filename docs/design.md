# Apertiph: design

Apertiph is a picture viewer for Linux that can also organise. Your folders are your albums. A small
library adds what folders can't do: tags, ratings, favourites, and albums that gather pictures from several
folders.

Apertiph stands on its own on any Wayland desktop. Other programs, such as the ostrobar bar, can use it
through D-Bus, the command line and its `.desktop` file.

This page says what Apertiph does and how it behaves. Versions, licences, limits, file paths and the
structure of the code are in [specs.md](specs.md). The tables of the library file are in
[database.md](database.md).

Apertiph was called Snaps until 2026-12-28. That name was too close to Linux's snap packages.

**On this page:** [Principles](#principles) · [What it shows](#what-it-shows) · [Organising](#organising) ·
[Albums](#albums) · [Working with files](#working-with-files) · [Quick edits](#quick-edits) ·
[Library](#library) · [Integration](#integration) · [Milestones](#milestones) · [Testing](#testing)

## Principles

- **Your files stay yours.** Apertiph moves, renames, changes or deletes a picture only when you ask it to. It
  never writes into your picture folders on its own. What it learns is in its own library file. That file can
  be rebuilt from the folders at any time, except for what only the library knows, such as tags, ratings and
  albums (see [Library](#library)).
- **Fast first.** A picture opens before the library has looked at anything. The library fills in the
  background.
- **Keyboard and screen reader from the start.** Every action has a key. Every control has a name that the
  screen reader Orca can read. Nothing can be reached only with the pointer.
- **No words in the code.** The code holds only keys, and the texts are in one file for each language. A text
  that a language lacks shows in English. You can add a language, or change a few texts, with a file of your
  own. Each whole sentence has one key, as a sentence is never put together from pieces. Numbers follow the
  plural forms of the language.
- **Only what can be done shows.** A control or a menu item appears only when it would do something. The menus
  have no greyed-out items. The grid's rotate buttons fade in once a picture is chosen. The viewer hides the
  buttons for stepping and the slideshow when there is only one picture, and those for zoom and rotating when
  no picture shows.
- **Free-standing.** No part of Apertiph needs ostrobar or Hyprland. Apertiph offers the same ways in to every
  program, and the bar adapts on its side.

## What it shows

### The viewer

The viewer shows one picture, which fills the window.

- **Stepping:** the arrows, Space and Backspace go to the next or the previous picture in the folder or album
  that the picture was opened from. A click on the picture goes to the next one, except while the picture is
  zoomed in.
- **Zoom:** fit to the window, 100%, or in and out with the keys, a pinch or Ctrl and the wheel. A double
  click zooms too. While zoomed in, move the picture by dragging or with the arrows.
- **The picture menu** opens with a right click, a long press, the Menu key or Shift+F10. It works in the same
  way on a picture in the grid. That picture is then chosen first, if it isn't already.
- **The information panel** (`i`) shows the file name, size, dimensions, date taken and camera, the place if
  the file has one, and the tags and rating.
- **Rotating** changes the file itself: see [Rotating a file](#rotating-a-file).
- **An animation** plays when it shows. `p` or its button pauses it. If reduced motion or no animations is
  chosen in the system, the animation stands still until you start it.

**The controls** are all on one see-through bar along the bottom: previous, the slideshow, next, rotate, zoom,
full screen, information and the ☰ menu. The header bar has only the title, so nothing is there twice.

- The bar shows when the viewer opens, and fades after 2.5 seconds.
- It comes back when the pointer is near the bottom, or when the focus goes into it. Moving the pointer
  elsewhere doesn't bring it back. Only its opacity fades, so Tab always reaches it.
- It stays while the pointer or the focus is there, or while its menu is open.
- A message at the bottom lifts the bar, so that both can be seen.

**The slideshow** (F5) runs in full screen, and starts over after the last picture. From the grid it shows the
grid's pictures, from the chosen one on.

- Each picture shows for 3, 5, 10 or 30 seconds. Slideshow Interval in the menu sets this, and Apertiph
  remembers it.
- Space pauses. Escape or F5 stops. The arrows step, and start the count again.

### The grid

The grid shows small pictures (thumbnails) of what is in a folder, an album or another place in the library.
Choose one picture to view it, or several to do something with all of them.

**Order.** The newest picture comes first, by the date it was taken, or by the file's date if it has none.
Sort By in the menu offers:

- date taken
- file name, with numbers in their natural order (2 before 10)
- rating, with the newest first among pictures with the same rating
- date added

Reverse Order turns the whole list round. The order is the same for every folder, album and view, and
Apertiph remembers it.

**Sub-folders** come before the pictures. Each is a folder in the accent colour, with up to four small
pictures on it. These are the sub-folder's own pictures first, then those found further down.

- Opening a sub-folder shows it, just as choosing it in the sidebar would.
- Its menu (right click or the Menu key) is the folder's.
- Sub-folders can't be chosen. Select All and the actions for pictures take only pictures.

### The sidebar and its tabs

Four tabs in the middle of the header bar (Alt+1 to Alt+4) choose what the sidebar lists. The name of the
place that is shown, and how many pictures it has, are above the sidebar. Tabs in that place were
considered too, but the header bar was chosen.

| Tab | Lists |
|---|---|
| **Library** | All Pictures, favourites, recently added, by rating ("3 stars and up") and by tag. A heading shows only when there is something under it |
| **Albums** | the albums made in Apertiph, as a tree |
| **Folders** | the folders you added to the library, for example `~/Pictures`, as a tree. A folder shows only its own pictures. An album shows those of its sub-albums too |
| **Dates** | years, and the months in them, by the date taken, or by the file's date if there is none |

*Recently added* means that the file came to the computer in the last 30 days. Apertiph goes by the file's
creation time on the disk, not by when it first saw the file.

Each tab remembers what it showed. Apertiph opens on the tab that was used last.

**A tab with nothing to list** says so where the grid would be. The Albums tab then has a New Album… button.
The focus goes to that button, or else to the sidebar or the tabs, so it is always somewhere.

**Files and folders from outside.** You can open a file or a folder from a file manager or the command line
without adding it to the library. Apertiph is then only a viewer.

**In a narrow window**, or with larger text, the layout changes. The names of the tabs are never cut short.

1. First the names go under the icons.
2. Then the tabs move to the bottom of the grid.
3. With still less room, the sidebar and the grid take turns. Each has the tabs, the menu and the window's
   buttons. The grid also has a Back button, and what it shows is named in its header bar. Choosing a place in
   the sidebar (a click or Return) shows its pictures.

The part with the focus is the one that shows, and the focus stays where it was when the layout changes. A
sidebar with nothing in it doesn't show alone. In a narrow viewer, the information lies over the picture, and
the bar takes two rows. Close and Maximize are always there.

## Organising

You can give a picture tags, a rating of 0 to 5 stars, and make it a favourite. You can put it in as many
albums as you like. This page calls all of these the picture's **marks**. They are kept in the library, and the
file isn't changed.

**Where the actions are.** They have keys, and they are in the picture menu and in the ☰ menu (F10). In the
viewer they are for the picture that shows. In the grid they are for the chosen pictures. With none chosen, the
keys are for the picture that has the focus, and a frame shows which one that is.

**What Apertiph says.** After each action, a short message at the bottom says what was done, and a screen
reader reads it out. The question before the trash names the picture, or says how many there are.

- There is one message at a time: a new one takes the place of the one before.
- An offer that nobody asked for (Repair, for a file name without its ending) waits its turn, so that it doesn't
  take away an Undo button.

### Focus and choice

Normally you choose one or more pictures, and an action is for those. This section says exactly which pictures
an action is for. The aim is that nothing is done to a picture that you didn't mean.

**The rule:** an action is for the pictures that are chosen and belong to the place shown now. If none is
chosen, it is for the picture with the focus. Focus and choice belong to pictures, not to positions in the
list.

**A single chosen picture has the focus.** Whatever moves one moves the other, so what a screen reader says is
what the action is for. Only Ctrl with an arrow moves the focus alone, on the way to choosing more pictures. An
action before that does nothing, and Apertiph says which picture is chosen and which has the focus.

**When the list changes:**

| What happens | The focus and the choice |
|---|---|
| You go to another tab or place | The choice ends, and the first picture gets the focus |
| The same place is read again (new files), sorted, or changed by Undo | The choice stays |
| You delete a picture | The next picture gets the focus and is chosen, as if you had clicked it. After the last picture, it is the one before |
| The picture goes in another way: its new rating doesn't fit the place, it is taken out of the album, or its file is gone | The next picture gets the focus, but isn't chosen. An action does nothing until you have chosen or moved ("Choose a picture first"). If the picture comes back before that, it is chosen again |
| You undo | The pictures that Undo brings back get the focus and the choice |

- A place can also go away by itself, for example "5 stars" when no picture has five stars any more. That
  doesn't count as going to another place.
- After Delete, the next picture is chosen only if everything went well: not if the deletion failed in whole
  or in part, or was cancelled.
- Keys pressed right after you answer the question before the trash wait until the next picture is chosen.
  If the trash takes more than 0.3 seconds, they don't wait.

**When Apertiph asks you to press the key again.** In these cases Apertiph first says what is the matter, and
does the action when you repeat it:

- Only some of the chosen pictures are left.
- None of the pictures that the action is for is in sight. Apertiph scrolls to them, and shows the grid if the
  sidebar covers it.
- The key was pressed just as a slideshow went on to another picture.

**A key that is held down** does no more than was asked for:

- It counts once for Delete, for pressing a button, and for every action that changes a picture.
- It doesn't answer a question or a menu that came up after the key was pressed.
- It repeats when it only shows things: Space, Page Down and the arrows go on through the viewer's pictures.

### Undo

Ctrl+z takes back the latest change. The Undo button in a message takes back the change that the message is
about. Every change that you ask for goes on one list, which has the last 50 changes. Only real changes go on
it.

The list ends when Apertiph is closed, as files can be changed by other programs after that. Quick edits are
different: they are kept in the library and not in the file, as in darktable. So they survive a restart, and the
original is always there.

### Whose marks a file gets

Marks follow a file when Apertiph moves or renames it, and also when another program does.

A scan sometimes finds a file that is new, or that isn't as the library knows it. Then Apertiph decides which
marks the file gets. The first of these rules that fits is used:

1. **The same file.** The library knows this file at this place, with these contents. It keeps its marks.
2. **It was moved here.** A picture with the same contents is gone from another folder, or had another name,
   and its old folder is still there with other things in it. The file brings its marks along.
   - If several pictures fit, one that has marks goes before one that has none. After that, the one that went
     missing last goes first.
   - If the picture that was moved has no marks, and rule 3 fits too, rule 3 is used.
3. **It was saved again.** The library knows another picture at this place, which is still there or went less
   than a minute ago. The file keeps that picture's marks. (Some programs delete the old file before they save
   the new one.)
   - A picture that Apertiph itself moved away or put in the trash wasn't saved again. A file that takes its
     name is another picture.
4. **It is a copy.** A picture with the same contents is missing, but may come back: its folder is empty or not
   there, as when a disk is unplugged, or was taken out of the library. Apertiph takes the new file for a copy,
   and both have the marks.
   - If several pictures fit, one with the same file name goes first; of these, the one that went missing
     last. After that comes one that has marks.
5. **It is new.** It has no marks.

A folder that was renamed looks like an unplugged disk. By rule 4, its pictures still have their marks.

**The marks of a missing picture** are never thrown away. They wait until its contents are found again:

- A picture that you moved out of the library or put in the trash keeps its marks in the library, in case it
  comes back. If it was in an album when you moved it out, it stays as a
  [picture outside the library's folders](#pictures-outside-the-librarys-folders).
- A missing picture without any marks or quick edits is forgotten after 30 days.

## Albums

An album is a named list of pictures from anywhere. One picture can be in many albums. An album is sorted in the
same way as everything else in the grid.

### Albums point to pictures

An album only has entries in the library that point to files. Several albums can point to one file.

**Nothing done with an album copies, moves, renames or deletes a file.** This is so wherever you do it: in the
window, with `apertiph add-to-album`, over D-Bus or from the bar. All albums are in the one library file. (Before
2026-12-25, an album could have only pictures from the library's folders.)

### Pictures outside the library's folders

A picture can be in an album without lying in one of the library's folders. The library then keeps an entry for
that one file, and doesn't take in its folder. The entry has marks and quick edits like any other.

- **Where it shows:** in its albums, and with the other pictures in the Library and Dates tabs. It has a small
  sign, a frame with an arrow out of it, which is read out as "outside the library's folders". It doesn't show
  under Folders, as that tab lists the folders that you added.
- **How it comes in:** only by being put in an album.
- **How long it stays:** as long as it is in an album, has a rating, a tag or quick edits, or is a favourite.
  When the last of these is taken away, it no longer shows. It is forgotten the next time Apertiph starts, and
  until then Undo can bring it back.
- **When you take a folder out of the library,** its pictures that are in albums stay as entries of this kind.
  When you add a folder to the library, those in it become pictures like the others.
- A picture in a hidden folder inside a library folder counts as outside too, as no scan looks there.

### When a file moves

An album finds a file again after it has moved, which a link in a folder doesn't.

- **Moved or renamed in Apertiph:** the entry always follows the file, wherever it goes.
- **Moved or renamed by another program:** a scan recognises the file by its fingerprint (see
  [Library](#library)). It finds the file anywhere in the library's folders, or under another name in the
  folder where it was. For pictures outside the library, Apertiph watches their folders for changes to those
  files only.
- **Copied into the library, and then removed from the old place** (as in a move to another disk): the copy
  takes the file's place in its albums. If the first file comes back after all, it gets its place back.
  - A copy that you put in the album yourself meanwhile stays there, beside the file that is back.
  - A rating, a tag or quick edits that you gave the copy meanwhile stay with the copy. The file that is back
    has its own, as they were, as Apertiph can't tell which of the two you mean.
- **The same file reached by two paths,** because its disk is mounted in two places, is one picture.

### Missing files

If a file isn't there, because another program deleted it or its disk is away, it stays in its albums as
**Missing** for as long as it takes. Only its albums show it.

- **Find File…** lets you point out where the file is now. The file that you choose takes the missing one's
  place in all albums. It also gets its marks, if it has none itself.
- You can also take the missing picture out of the album.
- A picture that Apertiph itself put in the trash doesn't show in albums. It is back in its place when the file
  is back.

### What can't be put in an album

- **Files that won't last** are those in a temporary folder, the session's runtime folder or a program's cache.
  Apertiph says so, and offers to save copies in another folder first. The copies then go into the album. This
  doesn't apply to a folder that you have added to the library: that was your choice.
- **Files that can't be used** are refused before anything is written, and Apertiph names the file. These are
  files that aren't pictures, files whose names aren't valid text, and anything that isn't an ordinary file: a
  folder, a device, a pipe, or a link that leads nowhere.
- **More than 100,000 files at once** are refused too.

So either all the pictures are put in the album, or none is. A link outside the library counts as the file it
leads to.

### Albums in albums

An album can be in one other album, to any depth. In this section, *Comics* has the album *Hero* in it.

**What shows.** Everything in *Hero* is a part of *Comics* too. *Comics* shows its own pictures and those of
*Hero* together, each once, and every number counts them in the same way. There are no tiles for the
sub-albums, as an album is one place and not a folder to go through.

**Getting to a sub-album.** There are three ways:

- the sidebar
- a button above the pictures, which lists the outermost album and all albums in it. The list is the same in
  each of them
- Go to Album in a picture's menu, which lists the albums that the picture was put in

**Taking a picture out** of *Comics* takes it out of *Hero* too. The message says so, and Undo puts the picture
back in each place. If one of those albums has been deleted since, the picture goes back in the album that you
took it out of.

**Deleting an album** deletes the albums in it too, however deep. The question before says how many albums go,
and where the pictures stay.

- All their pictures move to the album around the deleted one.
- An outermost album has none around it. Its pictures are then only in the library, and in the other albums that
  have them.

**Moving an album.** An album can't go into itself, or into one that is in it.

**Names** need to differ only within the same place. Apertiph knows an album by its number in the library, and
lists show the full name ("Comics › Hero"). Where you type a name (on the command line, over D-Bus or in the
import window), it is read in this order:

1. as a full name, `Comics/Hero`
2. as the name of an album anywhere

If several albums have that name, Apertiph says which there are, and does nothing.

**Export and import.** An export of the library says where each album is, and an import puts it there. Exports
from before there were sub-albums have only names, so those albums are found by name alone.

## Working with files

Copy File To…, Move File To…, Rename File…, Import, Export and Move File to Trash are about files, and their
names say so. Nothing is done until you ask.

- **The trash** is the desktop's. Apertiph never deletes a picture at once. If a file is in albums, the question
  before the trash says in how many.
- **Setting a wallpaper** is done through [Send To…](#send-to), if the program that takes the pictures offers it.
- **A name without a picture's ending** can be repaired. Apertiph knows such a picture by its first bytes, and
  offers **Repair**, which adds the right ending.
- **Closing the window** never stops work on files. The window closes, Apertiph ends when the work is done, and
  a desktop notification says how it went.

### A move never loses a picture

A move to another disk is a copy, after which the original is removed. The copy has the file's date and extended
attributes. It is written to the disk, read back and compared, and only then does the original go.

- If the original can't be removed, as on a write-protected card, both stay and Apertiph says so.
- If the move is stopped in the middle, there may be one file too many. There is never one missing, and never a
  half-written file under a picture's name.
- What was half written lies in a hidden file, `.apertiph-….part`. Apertiph removes it after a day, when it next
  scans that folder or writes in it.
- A link that would lead nowhere from its new place isn't moved.

### Rotating a file

`r` rotates to the right and Shift+r to the left. The file itself is changed, so every program shows it rotated.
Ctrl+z undoes it. The picture turns from the way it is shown, so a camera's orientation tag counts.

| Format | How it is rotated |
|---|---|
| JPEG | without loss, by moving the picture's blocks. If the size isn't a whole number of blocks, a strip of a few pixels at the edge is lost |
| PNG, lossless WebP, BMP | the pixels are saved rotated, and the file's other data is kept |
| Lossy WebP, TIFF | only the orientation tag changes |

- When the pixels are rotated, the orientation tag is set to normal, and the link to the small preview in the
  camera's data (EXIF) is cut.
- Files that have a second picture or a video in them (motion photos and MPF files) are refused.
- The viewer turns the picture on the screen at once. It writes the file 0.7 seconds after the last key, or when
  you go to another picture or close the window.
- The thumbnails are made again. [Quick edits](#quick-edits) turn with their picture.

### Names by a pattern

Renaming one picture or many, importing and exporting all name files by the same kind of pattern. A pattern is
plain text with tokens in it:

| Token | Becomes |
|---|---|
| `{date}`, `{date:%Y%m%d}` | the date taken, or the file's date if there is none; after the colon, any strftime format |
| `{time}` | the time |
| `{place}`, `{country}` | the town at the picture's GPS position, and the country's ISO code |
| `{camera}` | the camera |
| `{name}` | the old name |
| `{n}`, `{n:3}` | a counter; with `:3`, in three digits |

- Date and place come from each picture. You can also type them in the dialog, for all the pictures.
- If a token has nothing to fill it, it is left out, together with the separator next to it.
- The file's ending always stays.
- Names that would clash get " (2)" and so on.
- The dialog shows the new names before anything happens, and Undo takes back all of it.
- In an import or export, `/` makes folders. `{date:%Y}/{date}_{n}` makes one for each year.

**Place names** come from GeoNames' list of towns with 5,000 people or more, which is built into Apertiph.
Nothing leaves the computer. If you switch on Look Up Places Online, Apertiph asks OpenStreetMap's Nominatim
instead. That sends the pictures' coordinates, at most once a second, and the answers are kept in the library.
It is off by default.

### Import and export

**Import** brings pictures from a folder, a camera card or a phone into one of the library's folders, named by
the pattern. If you name an album, they are then put in it.

- Pictures that the library already has are left out. Apertiph finds them by their fingerprint, and then
  compares every byte.
- The pictures are copied. Move When Importing, a setting in the ☰ menu, moves them instead.

**Export** copies the chosen pictures to a folder, named by the pattern. The originals stay as they are. For
sharing, the copies can be smaller, with a longest side of 3840, 2048 or 1280 pixels. They are then JPEG files
without the location and the camera's data. A copy in full size is the same as the file, so it still has these.

### What Apertiph leaves to others

For now, Apertiph has no retouching, no recognising of faces, no maps and no search by what is in a picture. It
shows the camera's preview of a RAW file, and doesn't develop the file. Editing beyond the quick edits belongs to other programs.

## Quick edits

Quick edits are for a screenshot or a picture that you are about to send. You can write text, hide a part, draw
freehand, add arrows and shapes, and crop. **The picture's file is never changed.** The library keeps the edits,
and you can come back and change them.

### The edit page

Edit… (`e`, or the picture menu) opens the edit page, from the viewer or from the grid with one picture chosen.
The page has its own bar of tools. Done or Escape goes back to where you were, on the same picture. Animated
pictures can't be edited.

**The tools** are Select, Text, Hide (blurred or solid), Draw, Arrow, Shape (box, ellipse or line) and Crop.

- A tool stays until you take another.
- What the tool made is chosen, so that you can move, size or change it at once. Freehand lines aren't, so that
  the next line can start anywhere.
- A click chooses what is already there.
- The bar also has the colour, the size, blurred or solid, and which shape. These are for the chosen item, and
  for the next one.
- Everything except freehand drawing can be done with the keys alone.

**Text** is typed in a small field beside it, and shows on the picture meanwhile. Leaving the field keeps the
text, in whatever way you leave it. Text has an outline, so that it can be read on any background.

**Colours** are amber, blue, white and black. They can be told apart by how bright they are, not only by hue.

**Sizes** go by the picture's longer side, so they look the same on a small picture and a large one.

**A large picture** is shown no larger than the screen, as in the viewer. The edits are made on all its pixels.

**Leaving with unfinished edits** brings up a question: keep them, discard them or go on. It also comes when
another picture is opened from outside, or when the window is closed.

**A picture without an entry in the library** has nowhere to keep edits, so there you can only use Save a Copy….
A picture outside the library's folders has an entry once it is in an album.

### Cropping

You crop in whole pixels, with the pointer, a finger or the keys. The crop is free, or in a fixed shape: the
original's, 1:1, 4:3, 3:2 or 16:9.

- The edit page always shows the whole picture, dark where it is cropped away, so that you can get that part
  back. The viewer shows only what is left.
- A fixed shape is cut from the middle of the crop that you made by hand, not from the shape before it. A crop
  that stands upright stays upright.
- The shape isn't kept. When you open the edits again, it starts with Free.
- A screen reader is told the size and the position.

### What is hidden stays hidden

A cover replaces the picture's own pixels, in whole pixels, before anything else is drawn. Somebody may be able
to undo a blur, but not a solid cover.

- **If another program changed a cover, or the picture has another size than when it was edited,** the edits
  can't be used. The viewer shows the picture without them and says so. The picture can't be sent or exported.
- **If the file has changed since it was edited,** Apertiph asks you to check what is hidden. It sees this by a
  hash of the whole file. It doesn't go by the file's date, which changes when a file is copied or touched
  though the edits are still right.

### Copies with the edits

**Send To… and Export…** give the picture with its edits. The copy has only pixels: no metadata, and no small
preview of the original. Copy To, Move To and Rename are for the original file.

- **If a copy can't be made safely,** because the file has changed since it was edited or the edits can't be
  read, it isn't given. Send To… then sends none of the pictures.
- **Formats.** Send To… gives a photo (JPEG, HEIC, AVIF or RAW) as JPEG, and any other picture as PNG. Export…
  keeps JPEG, PNG and WebP, and does the same as Send To… with the formats that Apertiph can't write.
- **Colours.** A copy has no colour profile, so its colours are converted to sRGB. Most phones' pictures have
  such a profile. On the screen, Apertiph doesn't use colour profiles yet.
- **Copies to send** can be read only by you. They are removed after a day, the next time something is sent.

### In the grid and in files

**The grid** shows a picture with its edits and a small pencil. These thumbnails are made again each time Apertiph
starts, and kept only in memory. The shared thumbnail cache is about the file, so it shows the file without
edits.

**The format** is one SVG drawing for each picture, not a format of Apertiph's own. The picture is a link in the
drawing, and the crop is its `viewBox`. Something that another program added is shown, and kept as it is.

**A file beside the picture** (`photo.jpg.svg`) is written if Write Sidecar Files is on. It is the same drawing,
linked to the picture. It is only for other programs: Apertiph doesn't read it back.

- Its last line says that Apertiph wrote it, with a hash of the rest. So Apertiph doesn't write over or remove one
  that somebody else made or changed.
- It follows its picture when Apertiph moves, copies, renames or trashes that.

## Library

The library is one SQLite file (see [where it is](specs.md#paths) and [what is in it](database.md)).

**What it remembers about each picture:** its path, size, file date, date taken and a *fingerprint*. The
fingerprint is made from the file's size and a hash of its first and last bytes. With it, a file that was moved
or renamed is found again and keeps its marks.

**What only the library knows:** tags, ratings, favourites, albums and quick edits. There are three ways to keep
these safe or share them:

- **Export and import** write them to one TOML file, and read them again. An import finds a picture by its path,
  or else by its fingerprint. It adds, and never takes away. A picture that already has quick edits keeps those.
- **Sidecar files** are small files beside the pictures, for other programs to read. Tags and ratings go into XMP
  files (`NAME.EXT.xmp`), and quick edits into SVG files. This is off by default, as it writes into your
  folders. If an XMP file is there already, only its rating and tags are changed.
- **Backups** are made by Apertiph itself, as below.

### Keeping up with the folders

Apertiph scans the folders when it starts, and watches them while it runs. A scan looks only into the folders
whose dates have changed since the last time.

- A file that is gone isn't shown, but stays in the library for 30 days, in case it was moved and comes back.
- If it has a rating, a tag, quick edits, or is in an album or a favourite, it stays for as long as it takes. Its
  disk may just be unplugged.
- If one of the library's folders isn't there, Apertiph looks for it every 30 seconds while it runs.

### Thumbnails

Apertiph uses the freedesktop thumbnail cache, which file managers and other viewers share. Apertiph uses the
thumbnails that they made, and they use Apertiph's.

### Backups

Apertiph makes a backup of the library once a day, if something has changed. It keeps the last 7, and one a month
for the 6 months before them. It also makes one before a newer Apertiph changes the library's tables, and one
before you go back to another backup.

**Going back.** `apertiph backups` lists the backups, and `apertiph restore BACKUP` goes back to one. The library
that was there is kept as a backup too. If it is damaged, SQLite can't copy it, so its files are kept as they are.
The last 3 such damaged libraries are kept.

**If the library file is damaged,** or is gone while there are backups, Apertiph says so when it starts. It offers
to go back to the newest good backup. It never starts with an empty library without telling you.

**How a backup is made:**

- SQLite makes it, as a plain copy of a file in use could be half old and half new.
- The daily one is made in the background, so the window doesn't wait for it.
- Only you can read it.
- It is checked before it counts as a backup. One backup is never written over another.

**How long the others are kept:**

- **Before an upgrade:** the last 3. If several were made less than a day after each other, the first of them is
  kept too.
- **Before going back:** all of them for 30 days, as each may have work that is nowhere else. If a backup already
  has the same as the present library, no new one is made, and that one is kept for the 30 days.
  After the 30 days, these are kept like those before an upgrade.
- The newest good backup is never removed.
- A backup from a time to come, made when the clock was ahead, isn't counted and isn't removed.

How much room they can take is in [database.md](database.md#backups-and-disk-space).

**Upgrades.** Without a backup, a newer Apertiph doesn't change the library's tables. The upgrade is done in one
step by one Apertiph while others wait: either all of it is done, or nothing. A library from a newer Apertiph
isn't opened.

## Integration

Apertiph offers other programs ways to use it, and doesn't depend on any of them. It hands something on in only
one case: the pictures that you send with [Send To…](#send-to).

### The command line

There is one Apertiph in each session. A second `apertiph` hands its command to the one that is running, and waits
for its answer and exit status.

| Command | Does |
|---|---|
| `apertiph [FILE\|FOLDER]…` | opens them in the running window, or starts one |
| `apertiph --album NAME` | shows the album in the grid |
| `apertiph --folder PATH` | shows the folder in the grid. A folder outside the library opens in the viewer |
| `apertiph add-to-album NAME FILE…` | puts pictures in an album without opening a window. The album is made if it isn't there. `Comics/Hero` means the album *Hero* in *Comics* |
| `apertiph add-to-album --choose FILE…` | asks which album, in Apertiph's window. The bar's "Send to → Apertiph album" uses this |
| `apertiph slideshow [FOLDER\|FILE…\|--album NAME] [--interval SECONDS]` | starts a slideshow. Without folder, files or album, it shows what the window shows, or else all pictures |
| `apertiph export FILE`, `apertiph import FILE` | write and read what only the library knows |
| `apertiph backups`, `apertiph restore BACKUP` | list the backups, and go back to one |

`add-to-album` moves and copies nothing: see [Albums point to pictures](#albums-point-to-pictures). Its older
options `--copy`, `--add-folder` and `--to` are gone, and so are `how` and `to` on D-Bus. `--move` is still
accepted, as the bar sends it, but does nothing.

### D-Bus

The D-Bus interface `io.github.ostropunk.Apertiph`, on the session bus, offers showing pictures, albums and
folders, putting pictures in an album, and slideshows. It also has the picture on the screen (`Current`), and a
signal when that changes (`CurrentChanged`), for programs that want to show or share what you are looking at. The
members are listed in [specs.md](specs.md#d-bus).

### The desktop and the theme

- **The `.desktop` file** names the picture types that Apertiph opens, so that "Open with" and `xdg-open` find it.
- **The theme:** Apertiph follows the desktop's light or dark style and accent colour. It also loads a stylesheet
  of your own, if there is one ([where](specs.md#paths)). So a bar or a theme switcher can change its colours
  without knowing anything else about it. The stylesheet may be a link, and Apertiph then also watches the file
  that it leads to.

### Send To…

Send To… (Ctrl+Shift+s, or the picture menu) hands the chosen pictures to a *share hub*: a program that asks where
they are to go, such as the phone or the clipboard. By default, this is the Share of the ostrobar bar, if ostrobar
is installed. Without a share hub, the menu doesn't have Send To….

The setting `share-command` in `settings.toml` names another program. It is a list, with each word on its own, and
these are filled in:

| In the command | Becomes |
|---|---|
| `{uris}` | the pictures as `file:` URIs, one on each line |
| `{paths}` | the pictures' full paths, one on each line |
| `{label}` | a name for them |

- Not set: `ostrobar share send picture {paths} {label}`, if `ostrobar` is installed.
- `[]`: Send To… is off.

### On the ostrobar side

These parts are in ostrobar, not in Apertiph:

- **The theme:** ostrobar's list `themeApps` has an entry `apertiph`. It makes Apertiph's stylesheet a link to
  the bar's file, so that open windows follow a change of theme.
- **Share:** its type `picture` takes full paths. The bar asks which of its parts takes the pictures, such as the
  phone.
- **Wallpaper:** Send To… → Wallpaper makes one picture the wallpaper of the bar's current theme. The bar calls
  this receiver `bar.wallpaper`, saves the picture as `wallpaper.pictures` in its `config.json`, and shows it with
  hyprpaper. Apertiph needs nothing of its own for it.
- **An idea for later:** a part of the bar with the controls of the slideshow, or the latest album.

## Milestones

All of these are done.

| Milestone | Contents | Done |
|---|---|---|
| 1. Viewer | opening a file or folder, stepping, zoom, full screen, the information panel, keys and screen reader names; JPEG, PNG, WebP, GIF, BMP and TIFF | 2026-12-07 |
| 2. Library and grid | adding folders, scanning and watching, thumbnails, the grid, folders in the sidebar | 2026-12-07 |
| 3. Organising | tags, ratings, favourites, albums, views; copy, move, rename and trash | 2026-12-07 |
| 4. For other programs | the command line, D-Bus, a single window, the slideshow, the user's stylesheet, pictures from outside the library in albums (where they lie since 2026-12-25) | 2026-12-07 |
| 5. ostrobar | Send To… and `add-to-album --choose` in Apertiph; the theme, Share and the wallpaper in ostrobar | 2026-12-13 |
| 6. More formats | HEIC and AVIF, RAW by the camera's preview, export and import of the library, XMP sidecars | 2026-12-13 |
| 7. Names, import, export | names by a pattern, place names, importing and exporting pictures | 2026-12-13 |
| 8. Quick edits | the edit page, its tools and the crop | 2026-12-28 |

## Testing

- **Unit tests** check the core: scanning, fingerprints and moves, missing files, albums, export and import, and
  more. They use pictures that they make themselves, so there are no real photos in the repository.
- **Window tests** open Apertiph's own window without showing it on the desktop. Some of them press real keys.
- **Tests in a Wayland session** are scripts for a test machine. They drive Apertiph with keys, the pointer and
  D-Bus, and check the library, the files and what a screen reader hears.
- **For every push,** GitHub runs the unit tests, the window tests and the tests of the commands. It doesn't run
  those that press real keys or those in a Wayland session.

How to run them is in the [README](../README.md#testing).
