//! In an album with others in it, all pictures show together, and a button above them narrows them down to
//! one of those (`library.narrow-to`). From a picture, its menu leads to the albums it is in
//! (`library.go-to-album`, in `album_actions.rs`). Both do what a choice in the sidebar does, so that shows where one is.

use super::*;

impl LibraryView {
    pub(super) fn add_narrowing(self: &Rc<Self>, group: &gio::SimpleActionGroup) {
        // (Its state is the album shown: the menu marks that one.)
        let weak = Rc::downgrade(self);
        self.narrow_action.connect_activate(move |_, id| {
            if let (Some(v), Some(id)) = (weak.upgrade(), id.and_then(|id| id.get::<i64>())) {
                v.go_to_album(id);
            }
        });
        group.add_action(&self.narrow_action);
    }

    fn go_to_album(&self, id: i64) {
        if let Some((name, _)) = self.album_now(id) {
            self.show_view(View::Album(id), name);
        }
    }

    /// The chosen picture is the one that is chosen there too.
    pub(super) fn go_to_album_with_picture(&self, id: i64) {
        let picture = self.first_chosen(1).pop();
        self.go_to_album(id);
        if let Some(place) = picture.and_then(|p| self.place_in_grid(&p.path)) {
            self.grid.scroll_to(place, gtk::ListScrollFlags::FOCUS | gtk::ListScrollFlags::SELECT, None);
        }
    }

    /// The albums that the one chosen picture was put in, but for the one shown.
    pub(super) fn albums_to_go_to(&self) -> Vec<library::ListedAlbum> {
        let [picture] = &self.first_chosen(2)[..] else { return vec![] };
        let mut albums = library::albums_of(&self.conn, &picture.path).unwrap_or_default();
        albums.retain(|a| View::Album(a.id) != self.current.borrow().0);
        albums
    }

    /// The button's menu: all pictures of the outermost album, or those of one in it.
    pub(super) fn update_narrowing(&self) {
        let shown = match self.current.borrow().0 {
            View::Album(id) => Some(id),
            _ => None,
        };
        let tree = shown.and_then(|_| library::album_names(&self.conn).ok()).unwrap_or_default();
        let top = shown.and_then(|id| tree.iter().find(|a| a.find(id).is_some()));
        let Some((shown, top)) = shown.zip(top.filter(|a| !a.children.is_empty())) else {
            return self.narrow.set_visible(false);
        };
        let albums = library::listed(std::slice::from_ref(top), None);
        let label_of = |a: &library::ListedAlbum| match a.names.len() {
            1 => t!("albums.all_in", name = top.name),
            _ => a.way_from(1),
        };
        if let Some(label) = albums.iter().find(|a| a.id == shown).map(label_of) {
            self.narrow.set_label(&label);
            self.narrow.set_tooltip_text(Some(&label)); // (it may be cut short)
            let spoken = t!("albums.narrow_spoken", album = label);
            let button = self.narrow.first_child(); // the one with the focus
            for widget in [Some(self.narrow.clone().upcast()), button].into_iter().flatten() {
                widget.update_property(&[gtk::accessible::Property::Label(&spoken)]);
            }
        }
        self.narrow_action.set_state(&shown.to_variant());
        // (A new menu closes the old one, which may be open.)
        if *self.narrow_albums.borrow() != albums {
            let menu = gio::Menu::new();
            for album in &albums {
                let item = gio::MenuItem::new(Some(&label_of(album).replace('_', "__")), None);
                item.set_action_and_target_value(Some("library.narrow-to"), Some(&album.id.to_variant()));
                menu.append_item(&item);
            }
            self.narrow.set_menu_model(Some(&menu));
            self.narrow_albums.replace(albums);
        }
        self.narrow.set_visible(true);
    }
}
