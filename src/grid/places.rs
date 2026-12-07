//! The sidebar's rows ("places"): All Pictures, Favourites, ratings, albums, tags, dates and the
//! folder tree, read from the library.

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
        label: String,
        children: Vec<Place>,
    },
    Folder {
        node: FolderNode,
        root: bool,
    },
}

pub(super) fn pictures_text(n: usize) -> String {
    if n == 1 { "1 picture".into() } else { format!("{n} pictures") }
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
            Place::Group { label, .. } => format!("group:{label}"),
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
    glib::DateTime::from_local(2000, m as i32, 1, 0, 0, 0.0)
        .and_then(|d| d.format("%B"))
        .map(|s| s.to_string())
        .unwrap_or_else(|_| m.to_string())
}

/// The sidebar's rows, from the library as it is now.
pub(super) fn places(conn: &Connection) -> (Vec<Place>, bool) {
    let tree = library::folder_tree(conn).unwrap_or_default();
    let total: usize = tree.iter().map(FolderNode::total).sum();
    let (fav, recent, rated) = library::view_counts(conn).unwrap_or_default();
    let view = |view: View, label: &str, count: usize| Place::View {
        view,
        label: label.into(),
        count,
        children: vec![],
    };
    let mut out = vec![view(View::All, "All Pictures", total)];
    if fav > 0 {
        out.push(view(View::Favourites, "Favourites", fav));
    }
    if recent > 0 {
        out.push(view(View::Recent, "Recently Added", recent));
    }
    let ratings: Vec<Place> = (1..=5u8)
        .rev()
        .filter(|&r| rated[r as usize - 1] > 0)
        .map(|r| {
            let label = match r {
                5 => "5 stars".to_string(),
                1 => "1 star and up".to_string(),
                _ => format!("{r} stars and up"),
            };
            view(View::Rated(r), &label, rated[r as usize - 1])
        })
        .collect();
    if !ratings.is_empty() {
        out.push(Place::Group { label: "Ratings".into(), children: ratings });
    }
    let albums: Vec<Place> = library::albums(conn)
        .unwrap_or_default()
        .into_iter()
        .map(|a| view(View::Album(a.id), &a.name, a.count))
        .collect();
    if !albums.is_empty() {
        out.push(Place::Group { label: "Albums".into(), children: albums });
    }
    let tags: Vec<Place> = library::tags(conn)
        .unwrap_or_default()
        .into_iter()
        .map(|t| view(View::Tag(t.id), &t.name, t.count))
        .collect();
    if !tags.is_empty() {
        out.push(Place::Group { label: "Tags".into(), children: tags });
    }
    let years: Vec<Place> = library::dates(conn)
        .unwrap_or_default()
        .into_iter()
        .map(|(y, months)| Place::View {
            view: View::Year(y),
            label: y.to_string(),
            count: months.iter().map(|m| m.1).sum(),
            children: months.into_iter().map(|(m, n)| view(View::Month(y, m), &month_name(m), n)).collect(),
        })
        .collect();
    if !years.is_empty() {
        out.push(Place::Group { label: "Dates".into(), children: years });
    }
    let roots: Vec<Place> = tree.into_iter().map(|node| Place::Folder { node, root: true }).collect();
    let empty = roots.is_empty();
    if !empty {
        out.push(Place::Group { label: "Folders".into(), children: roots });
    }
    (out, empty)
}

pub(super) fn place_of(obj: &glib::Object) -> Option<Place> {
    let row = obj.downcast_ref::<gtk::TreeListRow>()?;
    let item = row.item()?.downcast::<glib::BoxedAnyObject>().ok()?;
    Some(item.borrow::<Place>().clone())
}

pub(super) fn picture_of(obj: &glib::Object) -> Option<Picture> {
    obj.downcast_ref::<glib::BoxedAnyObject>().map(|b| b.borrow::<Picture>().clone())
}

pub fn date_text(unix: i64) -> String {
    glib::DateTime::from_unix_local(unix)
        .and_then(|d| d.format("%Y-%m-%d"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}
