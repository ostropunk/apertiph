//! The library's tabs and the rows ("entries") that the sidebar has in each: Library (All Pictures,
//! Favourites, Recently Added, ratings, tags), Albums, Folders (the folder tree), Dates. And what the
//! grid's list holds: pictures, and tiles for sub-folders.

use super::*;

/// A row in the sidebar, with the rows below it.
#[derive(Clone, Debug)]
pub(super) enum SidebarEntry {
    View {
        view: View,
        label: String,
        count: usize,
        children: Vec<SidebarEntry>,
    },
    /// A heading that only holds other rows: Ratings, Tags.
    Group {
        /// Which heading it is, the same in all languages: "ratings" or "tags".
        group_id: &'static str,
        label: String,
        children: Vec<SidebarEntry>,
    },
    Folder {
        node: FolderNode,
        is_root: bool,
    },
}

pub(super) fn pictures_text(count: usize) -> String {
    tn!("count.pictures", count)
}

impl SidebarEntry {
    pub(super) fn view(&self) -> Option<View> {
        match self {
            SidebarEntry::View { view, .. } => Some(view.clone()),
            SidebarEntry::Folder { node, .. } => Some(View::Folder(node.path.clone())),
            SidebarEntry::Group { .. } => None,
        }
    }

    pub(super) fn label(&self) -> String {
        match self {
            SidebarEntry::View { label, .. } | SidebarEntry::Group { label, .. } => label.clone(),
            SidebarEntry::Folder { node, .. } => node
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "/".into()),
        }
    }

    pub(super) fn count(&self) -> Option<usize> {
        match self {
            SidebarEntry::View { count, .. } => Some(*count),
            SidebarEntry::Folder { node, .. } => Some(node.own_count),
            SidebarEntry::Group { .. } => None,
        }
    }

    pub(super) fn children(&self) -> Vec<SidebarEntry> {
        match self {
            SidebarEntry::View { children, .. } | SidebarEntry::Group { children, .. } => children.clone(),
            SidebarEntry::Folder { node, .. } => node
                .children
                .iter()
                .map(|child| SidebarEntry::Folder { node: child.clone(), is_root: false })
                .collect(),
        }
    }

    /// Whether it shows this view, or a row below it does.
    pub(super) fn contains_view(&self, view: &View) -> bool {
        match self {
            SidebarEntry::View { view: own_view, children, .. } => {
                own_view == view || children.iter().any(|child| child.contains_view(view))
            }
            _ => self.view().as_ref() == Some(view),
        }
    }

    /// A text that stays the same for the row when the sidebar is made again, so that open rows stay open.
    pub(super) fn row_id(&self) -> String {
        match self {
            SidebarEntry::Group { group_id: id, .. } => format!("group:{id}"),
            _ => format!("{:?}", self.view()),
        }
    }

    /// What a screen reader says of the row.
    pub(super) fn spoken_text(&self) -> String {
        match self.count() {
            Some(count) => format!("{}, {}", self.label(), pictures_text(count)),
            None => self.label(),
        }
    }
}

pub(super) fn month_name(month: u32) -> String {
    // The system's name for it (its locale's), else the language file's.
    glib::DateTime::from_local(2000, month as i32, 1, 0, 0, 0.0)
        .and_then(|date| date.format("%B"))
        .map(|name| name.to_string())
        .ok()
        .filter(|name| {
            !name.trim().is_empty() && !name.trim().chars().all(|character| character.is_ascii_digit())
        })
        .unwrap_or_else(|| t!(&format!("date.month_{month}")))
}

/// The library's tabs: each lists its own views in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryTab {
    Library,
    Albums,
    Folders,
    Dates,
}

impl LibraryTab {
    pub const ALL: [LibraryTab; 4] =
        [LibraryTab::Library, LibraryTab::Albums, LibraryTab::Folders, LibraryTab::Dates];

    /// Its name in settings.toml, in the actions `library.tab-…` and in the tab stack.
    pub fn id(self) -> &'static str {
        match self {
            LibraryTab::Library => "library",
            LibraryTab::Albums => "albums",
            LibraryTab::Folders => "folders",
            LibraryTab::Dates => "dates",
        }
    }

    pub fn from_id(id: &str) -> Option<LibraryTab> {
        LibraryTab::ALL.into_iter().find(|tab| tab.id() == id)
    }

    pub fn title(self) -> String {
        match self {
            LibraryTab::Library => t!("tab.library"),
            LibraryTab::Albums => t!("tab.albums"),
            LibraryTab::Folders => t!("tab.folders"),
            LibraryTab::Dates => t!("tab.dates"),
        }
    }

    /// One of Apertiph's own icons (data/icons).
    pub fn icon_name(self) -> &'static str {
        match self {
            LibraryTab::Library => "apertiph-library-symbolic",
            LibraryTab::Albums => "apertiph-album-symbolic",
            LibraryTab::Folders => "apertiph-folder-symbolic",
            LibraryTab::Dates => "apertiph-calendar-symbolic",
        }
    }

    /// The tab a view is listed in.
    pub fn for_view(view: &View) -> LibraryTab {
        match view {
            View::Album(_) => LibraryTab::Albums,
            View::Folder(_) => LibraryTab::Folders,
            View::Year(_) | View::Month(..) => LibraryTab::Dates,
            _ => LibraryTab::Library,
        }
    }

    /// The title and the text on the page shown in the grid's place while the tab has nothing to list.
    pub fn empty_text(self) -> (String, String) {
        match self {
            LibraryTab::Albums => (t!("empty.no_albums"), t!("empty.no_albums_note")),
            LibraryTab::Dates => (t!("empty.no_dates"), t!("empty.no_dates_note")),
            _ => (t!("empty.nothing"), String::new()),
        }
    }
}

fn album_entry(album: library::AlbumNode) -> SidebarEntry {
    SidebarEntry::View {
        view: View::Album(album.id),
        label: album.name,
        count: album.count,
        children: album.children.into_iter().map(album_entry).collect(),
    }
}

/// The sidebar's rows for `tab`, from the library as it is now; and whether the library is empty: no folders,
/// no pictures and no albums.
pub(super) fn sidebar_entries(conn: &Connection, tab: LibraryTab) -> (Vec<SidebarEntry>, bool) {
    let root_nodes = library::folder_tree(conn).unwrap_or_default();
    let view_counts = library::view_counts(conn).unwrap_or_default();
    let view_entry = |view: View, label: &str, count: usize| SidebarEntry::View {
        view,
        label: label.into(),
        count,
        children: vec![],
    };
    let roots: Vec<SidebarEntry> =
        root_nodes.into_iter().map(|node| SidebarEntry::Folder { node, is_root: true }).collect();
    let is_library_empty =
        roots.is_empty() && view_counts.all_pictures == 0 && !library::has_albums(conn).unwrap_or(false);
    match tab {
        LibraryTab::Folders => return (roots, is_library_empty),
        LibraryTab::Albums => {
            let albums = library::album_tree(conn).unwrap_or_default();
            return (albums.into_iter().map(album_entry).collect(), is_library_empty);
        }
        LibraryTab::Dates => {
            let year_entries = library::years_and_months(conn)
                .unwrap_or_default()
                .into_iter()
                .map(|(year, months)| SidebarEntry::View {
                    view: View::Year(year),
                    label: year.to_string(),
                    count: months.iter().map(|month_and_count| month_and_count.1).sum(),
                    children: months
                        .into_iter()
                        .map(|(month, count)| view_entry(View::Month(year, month), &month_name(month), count))
                        .collect(),
                })
                .collect();
            return (year_entries, is_library_empty);
        }
        LibraryTab::Library => {}
    }
    let mut entries = vec![view_entry(View::AllPictures, &t!("place.all"), view_counts.all_pictures)];
    if view_counts.favourites > 0 {
        entries.push(view_entry(View::Favourites, &t!("place.favourites"), view_counts.favourites));
    }
    if view_counts.recent > 0 {
        entries.push(view_entry(View::Recent, &t!("place.recent"), view_counts.recent));
    }
    let rating_entries: Vec<SidebarEntry> = (1..=5u8)
        .rev()
        .filter(|&rating| view_counts.rated[rating as usize - 1] > 0)
        .map(|rating| {
            let label =
                if rating == 5 { tn!("menu.stars", rating) } else { tn!("place.stars_and_up", rating) };
            view_entry(View::Rated(rating), &label, view_counts.rated[rating as usize - 1])
        })
        .collect();
    if !rating_entries.is_empty() {
        entries.push(SidebarEntry::Group {
            group_id: "ratings",
            label: t!("place.ratings"),
            children: rating_entries,
        });
    }
    let tag_entries: Vec<SidebarEntry> = library::all_tags(conn)
        .unwrap_or_default()
        .into_iter()
        .map(|tag| view_entry(View::Tag(tag.id), &tag.name, tag.count))
        .collect();
    if !tag_entries.is_empty() {
        entries.push(SidebarEntry::Group { group_id: "tags", label: t!("tags.tags"), children: tag_entries });
    }
    (entries, is_library_empty)
}

/// The entry that a row of the sidebar's tree shows.
pub(super) fn sidebar_entry_of(row_object: &glib::Object) -> Option<SidebarEntry> {
    let row = row_object.downcast_ref::<gtk::TreeListRow>()?;
    let item = row.item()?.downcast::<glib::BoxedAnyObject>().ok()?;
    Some(item.borrow::<SidebarEntry>().clone())
}

/// A sub-folder in the grid. The tiles come before the pictures; each shows up to four of the pictures in the
/// folder or further down.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FolderTile {
    pub path: PathBuf,
    pub name: String,
    /// How many pictures are in it and in its sub-folders.
    pub picture_count: usize,
    pub has_own_pictures: bool,
    pub has_sub_folder_pictures: bool,
    pub preview_paths: Vec<PathBuf>,
}

/// The picture in an item of the grid's list; None for a tile.
pub(super) fn picture_of(item: &glib::Object) -> Option<Picture> {
    item.downcast_ref::<glib::BoxedAnyObject>()?.try_borrow::<Picture>().ok().map(|picture| picture.clone())
}

/// An item of the grid's list.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum GridItem {
    Tile(FolderTile),
    Picture(Picture),
}

impl GridItem {
    pub fn from_model_item(item: &glib::Object) -> Option<GridItem> {
        picture_of(item).map(GridItem::Picture).or_else(|| tile_of(item).map(GridItem::Tile))
    }

    pub fn path(&self) -> &Path {
        match self {
            GridItem::Tile(tile) => &tile.path,
            GridItem::Picture(picture) => &picture.path,
        }
    }

    pub fn into_model_item(self) -> glib::BoxedAnyObject {
        match self {
            GridItem::Tile(tile) => glib::BoxedAnyObject::new(tile),
            GridItem::Picture(picture) => glib::BoxedAnyObject::new(picture),
        }
    }
}

/// The tile in an item of the grid's list; None for a picture.
pub(super) fn tile_of(item: &glib::Object) -> Option<FolderTile> {
    item.downcast_ref::<glib::BoxedAnyObject>()?.try_borrow::<FolderTile>().ok().map(|tile| tile.clone())
}

/// A date as text (2024-06-19), in the computer's time zone.
pub fn date_text(unix_seconds: i64) -> String {
    glib::DateTime::from_unix_local(unix_seconds)
        .and_then(|date| date.format("%Y-%m-%d"))
        .map(|text| text.to_string())
        .unwrap_or_default()
}
