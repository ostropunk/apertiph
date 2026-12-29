//! An album that has others in it shows the pictures of all of them together. A button above the pictures
//! lists those albums, to show the pictures of just one (`library.narrow-to`). A picture's menu can go to the
//! albums the picture is in (`library.go-to-album`, in `album_actions.rs`). Both do the same as choosing the
//! album in the sidebar, so the sidebar always shows where the user is.

use super::*;

impl LibraryPage {
    pub(super) fn add_sub_album_action(self: &Rc<Self>, group: &gio::SimpleActionGroup) {
        // (The action's state is the id of the album shown, so the menu puts its mark at that one.)
        let weak = Rc::downgrade(self);
        self.sub_album_action.connect_activate(move |_, target| {
            if let (Some(library_page), Some(album_id)) =
                (weak.upgrade(), target.and_then(|target| target.get::<i64>()))
            {
                library_page.go_to_album(album_id);
            }
        });
        group.add_action(&self.sub_album_action);
    }

    fn go_to_album(&self, album_id: i64) {
        if let Some((name, _)) = self.find_album_or_tell_user(album_id) {
            self.show_view(View::Album(album_id), name);
        }
    }

    /// Shows the album, with the picture that is chosen now chosen there too.
    pub(super) fn go_to_album_keeping_choice(&self, album_id: i64) {
        let chosen_picture = self.first_chosen_pictures(1).pop();
        self.go_to_album(album_id);
        if let Some(position) = chosen_picture.and_then(|picture| self.position_in_grid(&picture.path)) {
            self.grid.scroll_to(position, gtk::ListScrollFlags::FOCUS | gtk::ListScrollFlags::SELECT, None);
        }
    }

    /// If one picture is chosen: the albums it was put in, without the album shown now.
    pub(super) fn albums_to_go_to(&self) -> Vec<library::ListedAlbum> {
        let [picture] = &self.first_chosen_pictures(2)[..] else { return vec![] };
        let mut albums = library::albums_of(&self.conn, &picture.path).unwrap_or_default();
        albums.retain(|album| View::Album(album.id) != self.shown_view.borrow().0);
        albums
    }

    /// Updates the button above the pictures and its menu, which lists the outermost album and all those in it.
    /// Hides the button if an album without others, or no album, shows.
    pub(super) fn update_sub_album_button(&self) {
        let shown_album_id = match self.shown_view.borrow().0 {
            View::Album(album_id) => Some(album_id),
            _ => None,
        };
        let album_tree = shown_album_id
            .and_then(|_| library::album_tree_without_counts(&self.conn).ok())
            .unwrap_or_default();
        let outermost_album = shown_album_id
            .and_then(|album_id| album_tree.iter().find(|album| album.find(album_id).is_some()));
        let Some((shown_album_id, outermost_album)) =
            shown_album_id.zip(outermost_album.filter(|album| !album.children.is_empty()))
        else {
            return self.sub_album_button.set_visible(false);
        };
        let albums = library::flat_album_list(std::slice::from_ref(outermost_album), None);
        let button_label = |album: &library::ListedAlbum| match album.names.len() {
            1 => t!("albums.all_in", name = outermost_album.name),
            _ => album.full_name_without_outermost(1),
        };
        if let Some(label) = albums.iter().find(|album| album.id == shown_album_id).map(button_label) {
            self.sub_album_button.set_label(&label);
            self.sub_album_button.set_tooltip_text(Some(&label)); // (it may be cut short)
            let spoken_text = t!("albums.narrow_spoken", album = label);
            let inner_button = self.sub_album_button.first_child(); // (this is the one that gets the focus)
            for widget in [Some(self.sub_album_button.clone().upcast()), inner_button].into_iter().flatten() {
                widget.update_property(&[gtk::accessible::Property::Label(&spoken_text)]);
            }
        }
        self.sub_album_action.set_state(&shown_album_id.to_variant());
        // (A new menu closes the old one, which may be open.)
        if *self.sub_album_choices.borrow() != albums {
            let menu = gio::Menu::new();
            for album in &albums {
                let item = gio::MenuItem::new(Some(&button_label(album).replace('_', "__")), None);
                item.set_action_and_target_value(Some("library.narrow-to"), Some(&album.id.to_variant()));
                menu.append_item(&item);
            }
            self.sub_album_button.set_menu_model(Some(&menu));
            self.sub_album_choices.replace(albums);
        }
        self.sub_album_button.set_visible(true);
    }
}
