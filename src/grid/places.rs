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

    /// Snaps' own (data/icons).
    pub fn icon(self) -> &'static str {
        match self {
            Tab::Library => "snaps-library-symbolic",
            Tab::Albums => "snaps-album-symbolic",
            Tab::Folders => "snaps-folder-symbolic",
            Tab::Dates => "snaps-calendar-symbolic",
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

/// The sidebar's rows for `tab`, from the library as it is now; and whether the library has no
/// folders at all.
pub(super) fn places(conn: &Connection, tab: Tab) -> (Vec<Place>, bool) {
    let tree = library::folder_tree(conn).unwrap_or_default();
    let total: usize = tree.iter().map(FolderNode::total).sum();
    let counts = library::view_counts(conn).unwrap_or_default();
    let view = |view: View, label: &str, count: usize| Place::View {
        view,
        label: label.into(),
        count,
        children: vec![],
    };
    let roots: Vec<Place> = tree.into_iter().map(|node| Place::Folder { node, root: true }).collect();
    let empty = roots.is_empty();
    match tab {
        Tab::Folders => return (roots, empty),
        Tab::Albums => {
            let albums = library::albums(conn)
                .unwrap_or_default()
                .into_iter()
                .map(|a| view(View::Album(a.id), &a.name, a.count))
                .collect();
            return (albums, empty);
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
    let mut out = vec![view(View::All, &t!("place.all"), total)];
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

/// A sub-folder in the grid, before the pictures: shown by up to four of the pictures in it or
/// further down.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FolderTile {
    pub path: PathBuf,
    /// Pictures in it and below.
    pub total: usize,
    pub own: bool,
    pub below: bool,
    pub previews: Vec<PathBuf>,
}

/// The grid's picture in a model item; None for a folder tile.
pub(super) fn picture_of(obj: &glib::Object) -> Option<Picture> {
    obj.downcast_ref::<glib::BoxedAnyObject>()?.try_borrow::<Picture>().ok().map(|p| p.clone())
}

/// What a grid item shows, to compare the grid with what it should show.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Shown {
    Folder(FolderTile),
    Picture(Picture),
}

impl Shown {
    pub fn of(obj: &glib::Object) -> Option<Shown> {
        picture_of(obj).map(Shown::Picture).or_else(|| folder_of(obj).map(Shown::Folder))
    }

    /// The same folder or picture, whatever its marks or previews.
    pub fn same_thing(&self, other: &Shown) -> bool {
        match (self, other) {
            (Shown::Folder(a), Shown::Folder(b)) => a.path == b.path,
            (Shown::Picture(a), Shown::Picture(b)) => a.path == b.path,
            _ => false,
        }
    }

    pub fn object(self) -> glib::BoxedAnyObject {
        match self {
            Shown::Folder(f) => glib::BoxedAnyObject::new(f),
            Shown::Picture(p) => glib::BoxedAnyObject::new(p),
        }
    }
}

/// The grid's folder tile in a model item; None for a picture.
pub(super) fn folder_of(obj: &glib::Object) -> Option<FolderTile> {
    obj.downcast_ref::<glib::BoxedAnyObject>()?.try_borrow::<FolderTile>().ok().map(|f| f.clone())
}

pub fn date_text(unix: i64) -> String {
    glib::DateTime::from_unix_local(unix)
        .and_then(|d| d.format("%Y-%m-%d"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}
