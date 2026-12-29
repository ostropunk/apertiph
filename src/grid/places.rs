//! The library's tabs and the sidebar's rows ("places") in each: Library (All Pictures,
//! Favourites, Recently Added, ratings, tags), Albums, Folders (the folder tree), Dates.

use super::*;

#[derive(Clone, Debug)]
pub(super) enum Place {
    View {
        view: View,
        label: String,
        count: usize,
        children: Vec<Place>,
    },
    /// A heading that only holds other rows: Ratings, Albums, Tags, Dates, Folders.
    Group {
        /// What it is, whatever the language: "ratings", "tags".
        id: &'static str,
        label: String,
        children: Vec<Place>,
    },
    Folder {
        node: FolderNode,
        root: bool,
    },
}

pub(super) fn pictures_text(n: usize) -> String {
    tn!("count.pictures", n)
}

impl Place {
    pub(super) fn view(&self) -> Option<View> {
        match self {
            Place::View { view, .. } => Some(view.clone()),
            Place::Folder { node, .. } => Some(View::Folder(node.path.clone())),
            Place::Group { .. } => None,
        }
    }

    pub(super) fn label(&self) -> String {
        match self {
            Place::View { label, .. } | Place::Group { label, .. } => label.clone(),
            Place::Folder { node, .. } => {
                node.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
            }
        }
    }

    pub(super) fn count(&self) -> Option<usize> {
        match self {
            Place::View { count, .. } => Some(*count),
            Place::Folder { node, .. } => Some(node.count),
            Place::Group { .. } => None,
        }
    }

    pub(super) fn children(&self) -> Vec<Place> {
        match self {
            Place::View { children, .. } | Place::Group { children, .. } => children.clone(),
            Place::Folder { node, .. } => {
                node.children.iter().map(|c| Place::Folder { node: c.clone(), root: false }).collect()
            }
        }
    }

    /// Whether it is this view, or has it further down.
    pub(super) fn holds(&self, view: &View) -> bool {
        match self {
            Place::View { view: own, children, .. } => own == view || children.iter().any(|c| c.holds(view)),
            _ => self.view().as_ref() == Some(view),
        }
    }

    /// Names the row across rebuilds, to keep open what was open.
    pub(super) fn key(&self) -> String {
        match self {
            Place::Group { id, .. } => format!("group:{id}"),
            _ => format!("{:?}", self.view()),
        }
    }

    pub(super) fn spoken(&self) -> String {
        match self.count() {
            Some(n) => format!("{}, {}", self.label(), pictures_text(n)),
            None => self.label(),
        }
    }
}

pub(super) fn month_name(m: u32) -> String {
    // The system's name for it (its locale's), else the language file's.
    glib::DateTime::from_local(2000, m as i32, 1, 0, 0, 0.0)
        .and_then(|d| d.format("%B"))
        .map(|s| s.to_string())
        .ok()
        .filter(|s| !s.trim().is_empty() && !s.trim().chars().all(|c| c.is_ascii_digit()))
        .unwrap_or_else(|| t!(&format!("date.month_{m}")))
}

/// The library's tabs: each lists its own places in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Library,
    Albums,
    Folders,
    Dates,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Library, Tab::Albums, Tab::Folders, Tab::Dates];

    pub fn key(self) -> &'static str {
        match self {
            Tab::Library => "library",
            Tab::Albums => "albums",
            Tab::Folders => "folders",
            Tab::Dates => "dates",
        }
    }

    pub fn from_key(k: &str) -> Option<Tab> {
        Tab::ALL.into_iter().find(|t| t.key() == k)
    }

    pub fn title(self) -> String {
        match self {
            Tab::Library => t!("tab.library"),
            Tab::Albums => t!("tab.albums"),
            Tab::Folders => t!("tab.folders"),
            Tab::Dates => t!("tab.dates"),
        }
    }

    /// Apertiph's own (data/icons).
    pub fn icon(self) -> &'static str {
        match self {
            Tab::Library => "apertiph-library-symbolic",
            Tab::Albums => "apertiph-album-symbolic",
            Tab::Folders => "apertiph-folder-symbolic",
            Tab::Dates => "apertiph-calendar-symbolic",
        }
    }

    /// The tab a view is listed in.
    pub fn of(view: &View) -> Tab {
        match view {
            View::Album(_) => Tab::Albums,
            View::Folder(_) => Tab::Folders,
            View::Year(_) | View::Month(..) => Tab::Dates,
            _ => Tab::Library,
        }
    }

    /// What the sidebar says while the tab has nothing to list.
    pub fn empty_text(self) -> (String, String) {
        match self {
            Tab::Albums => (t!("empty.no_albums"), t!("empty.no_albums_note")),
            Tab::Dates => (t!("empty.no_dates"), t!("empty.no_dates_note")),
            _ => (t!("empty.nothing"), String::new()),
        }
    }
}

fn album_place(album: library::AlbumNode) -> Place {
    Place::View {
        view: View::Album(album.id),
        label: album.name,
        count: album.count,
        children: album.children.into_iter().map(album_place).collect(),
    }
}

/// The sidebar's rows for `tab`, from the library as it is now; and whether the library has no
/// folders and nothing else either.
pub(super) fn places(conn: &Connection, tab: Tab) -> (Vec<Place>, bool) {
    let tree = library::folder_tree(conn).unwrap_or_default();
    let counts = library::view_counts(conn).unwrap_or_default();
    let view = |view: View, label: &str, count: usize| Place::View {
        view,
        label: label.into(),
        count,
        children: vec![],
    };
    let roots: Vec<Place> = tree.into_iter().map(|node| Place::Folder { node, root: true }).collect();
    let empty = roots.is_empty() && counts.all == 0 && !library::has_albums(conn).unwrap_or(false);
    match tab {
        Tab::Folders => return (roots, empty),
        Tab::Albums => {
            let albums = library::album_tree(conn).unwrap_or_default();
            return (albums.into_iter().map(album_place).collect(), empty);
        }
        Tab::Dates => {
            let years = library::dates(conn)
                .unwrap_or_default()
                .into_iter()
                .map(|(y, months)| Place::View {
                    view: View::Year(y),
                    label: y.to_string(),
                    count: months.iter().map(|m| m.1).sum(),
                    children: months
                        .into_iter()
                        .map(|(m, n)| view(View::Month(y, m), &month_name(m), n))
                        .collect(),
                })
                .collect();
            return (years, empty);
        }
        Tab::Library => {}
    }
    let mut out = vec![view(View::All, &t!("place.all"), counts.all)];
    if counts.favourites > 0 {
        out.push(view(View::Favourites, &t!("place.favourites"), counts.favourites));
    }
    if counts.recent > 0 {
        out.push(view(View::Recent, &t!("place.recent"), counts.recent));
    }
    let ratings: Vec<Place> = (1..=5u8)
        .rev()
        .filter(|&r| counts.rated[r as usize - 1] > 0)
        .map(|r| {
            let label = if r == 5 { tn!("menu.stars", r) } else { tn!("place.stars_and_up", r) };
            view(View::Rated(r), &label, counts.rated[r as usize - 1])
        })
        .collect();
    if !ratings.is_empty() {
        out.push(Place::Group { id: "ratings", label: t!("place.ratings"), children: ratings });
    }
    let tags: Vec<Place> = library::tags(conn)
        .unwrap_or_default()
        .into_iter()
        .map(|t| view(View::Tag(t.id), &t.name, t.count))
        .collect();
    if !tags.is_empty() {
        out.push(Place::Group { id: "tags", label: t!("tags.tags"), children: tags });
    }
    (out, empty)
}

pub(super) fn place_of(obj: &glib::Object) -> Option<Place> {
    let row = obj.downcast_ref::<gtk::TreeListRow>()?;
    let item = row.item()?.downcast::<glib::BoxedAnyObject>().ok()?;
    Some(item.borrow::<Place>().clone())
}

/// A sub-folder in the grid, or an album in the album shown, before the pictures: shown by up to four of
/// the pictures in it or further down.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Tile {
    /// What tells it from the others: the folder's path; for an album one that no file has.
    pub path: PathBuf,
    pub name: String,
    /// Where it leads.
    pub view: View,
    /// Pictures in it and below.
    pub total: usize,
    pub own: bool,
    pub below: bool,
    pub previews: Vec<PathBuf>,
}

/// The grid's picture in a model item; None for a tile.
pub(super) fn picture_of(obj: &glib::Object) -> Option<Picture> {
    obj.downcast_ref::<glib::BoxedAnyObject>()?.try_borrow::<Picture>().ok().map(|p| p.clone())
}

/// What a grid item shows, to compare the grid with what it should show.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Shown {
    Tile(Tile),
    Picture(Picture),
}

impl Shown {
    pub fn of(obj: &glib::Object) -> Option<Shown> {
        picture_of(obj).map(Shown::Picture).or_else(|| tile_of(obj).map(Shown::Tile))
    }

    pub fn path(&self) -> &Path {
        match self {
            Shown::Tile(f) => &f.path,
            Shown::Picture(p) => &p.path,
        }
    }

    pub fn object(self) -> glib::BoxedAnyObject {
        match self {
            Shown::Tile(f) => glib::BoxedAnyObject::new(f),
            Shown::Picture(p) => glib::BoxedAnyObject::new(p),
        }
    }
}

/// The grid's tile in a model item; None for a picture.
pub(super) fn tile_of(obj: &glib::Object) -> Option<Tile> {
    obj.downcast_ref::<glib::BoxedAnyObject>()?.try_borrow::<Tile>().ok().map(|f| f.clone())
}

pub fn date_text(unix: i64) -> String {
    glib::DateTime::from_unix_local(unix)
        .and_then(|d| d.format("%Y-%m-%d"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}
