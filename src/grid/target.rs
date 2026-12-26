//! The one rule for the focus and the choice in the grid, and for what an action is for.
//!
//! An action is for the pictures that are chosen and belong to the place shown now, else for the
//! picture with the focus. Focus and choice belong to pictures (paths), not to places in the list:
//!
//! - The choice ends when the user goes to another place. It stays when the list of the same place
//!   changes (new files, another order).
//! - A single chosen picture has the focus: whatever moves one moves the other. Only Ctrl with an
//!   arrow parts them, on the way to choosing more; nothing is done then, and that is said.
//! - When the picture with the focus goes, the next one gets it (the one before, if it was the
//!   last), but an action isn't for that one until the user has moved or chosen. After the user's
//!   own Delete it is chosen.
//! - Undo gives the choice and the focus back to the pictures it brings back.
//!
//! Nothing here knows of GTK: `focus.rs` tells what happens in the grid, and does what is decided.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What an action is to do.
#[derive(Debug, PartialEq)]
pub(super) enum ActionFor {
    /// These pictures.
    These(Vec<PathBuf>),
    /// Nothing yet: none of the `count` pictures it is for is in sight. This one is to be scrolled
    /// to.
    ScrollTo { path: PathBuf, count: usize },
    /// Nothing yet: only `left` of the `chosen` pictures are in the list. If none of them is in sight,
    /// this one is to be scrolled to.
    PartLeft { left: usize, chosen: usize, scroll_to: Option<PathBuf> },
    /// Nothing: this one picture is chosen, and the focus is on another.
    FocusElsewhere { chosen: PathBuf, focused: PathBuf },
    /// Nothing: there is no picture that the user chose or moved to.
    Nothing,
}

/// What the grid has at the time of an action.
pub(super) struct InGrid<'a> {
    /// The pictures chosen in the list, in its order.
    pub chosen: Vec<PathBuf>,
    /// The picture or folder with the focus; None with the focus elsewhere.
    pub focused: Option<&'a Path>,
    pub is_folder_focused: bool,
    /// The pictures that can be seen.
    pub in_sight: &'a HashSet<PathBuf>,
}

/// A picture or a sub-folder in the grid's list.
#[derive(Clone, Copy)]
pub(super) struct Listed<'a> {
    pub path: &'a Path,
    pub is_folder: bool,
}

/// What the grid is to have chosen in its new list. (`Target::focus`: what is to have the focus.)
#[derive(Debug, PartialEq)]
pub(super) struct Choice {
    pub paths: HashSet<PathBuf>,
    /// The focus is to go to another picture than it was on.
    pub is_focus_moved: bool,
}

/// Pictures that Undo brought back.
struct BroughtBack {
    paths: Vec<PathBuf>,
    /// They were in the trash: they are back also if the list has them already (the scanner may
    /// have been first).
    were_in_trash: bool,
}

#[derive(Default)]
pub(super) struct Target {
    /// Pictures the user chose that the list doesn't have now.
    gone: Vec<PathBuf>,
    /// The picture or folder the focus belongs to.
    focus: Option<PathBuf>,
    /// The focus came to `focus` because the user's picture (this one) went.
    instead_of: Option<PathBuf>,
    /// Files renamed or moved since the list was made: from, to.
    renamed: Vec<HashMap<PathBuf, PathBuf>>,
    /// The pictures that the user's own Delete took away since the list was made.
    deleted: HashSet<PathBuf>,
    brought_back: Option<BroughtBack>,
}

impl Target {
    /// The user went to another place.
    pub fn place_changes(&mut self) {
        *self = Target::default();
    }

    /// The user changed the choice. `single`: the picture chosen, if it is one; `focused`: the
    /// one with the focus.
    pub fn user_chose(&mut self, single: Option<&Path>, focused: Option<&Path>) {
        self.gone.clear();
        if let Some(path) = single.or(focused) {
            self.goes_to(path);
        }
    }

    /// The user moved the focus to `path`. Coming back to the same one (from a dialog) isn't a move.
    pub fn user_focused(&mut self, path: &Path, is_any_chosen: bool) {
        if self.focus.as_deref() == Some(path) {
            return;
        }
        self.goes_to(path);
        if !is_any_chosen {
            self.gone.clear();
        }
    }

    fn goes_to(&mut self, path: &Path) {
        self.focus = Some(path.to_path_buf());
        self.instead_of = None;
        self.deleted.clear();
    }

    /// Files were renamed or moved: the same pictures by other paths from the next list on.
    pub fn files_renamed(&mut self, renamed: &[(PathBuf, PathBuf)]) {
        if !renamed.is_empty() {
            self.renamed.push(renamed.iter().cloned().collect());
        }
    }

    /// The user's own Delete put these in the trash, all it was asked to.
    pub fn user_deleted(&mut self, paths: &[PathBuf]) {
        self.deleted.extend(paths.iter().cloned());
    }

    /// Undo brought these back, from the trash or into the place shown.
    pub fn undo_brought_back(&mut self, paths: &[PathBuf], were_in_trash: bool) {
        self.brought_back = Some(BroughtBack { paths: paths.to_vec(), were_in_trash });
    }

    /// Whether the next list may change the choice or the focus even if it is the same as now.
    pub fn is_waiting_for_list(&self) -> bool {
        !self.renamed.is_empty() || !self.deleted.is_empty() || self.brought_back.is_some()
    }

    /// The list `old`, with `chosen` chosen in it, is about to become `new`.
    pub fn list_changes(&mut self, old: &[Listed], chosen: Vec<PathBuf>, new: &[Listed]) -> Choice {
        let renamed = std::mem::take(&mut self.renamed);
        let now = |path: PathBuf| renamed.iter().fold(path, |p, names| names.get(&p).cloned().unwrap_or(p));
        let old: Vec<PathBuf> = old.iter().map(|l| now(l.path.to_path_buf())).collect();
        let chosen: Vec<PathBuf> = chosen.into_iter().map(now).collect();
        self.gone = std::mem::take(&mut self.gone).into_iter().map(now).collect();
        self.instead_of = self.instead_of.take().map(now);
        let before = self.focus.take().map(now);
        self.focus = before.clone();
        let deleted = std::mem::take(&mut self.deleted);

        let paths = self
            .choose_brought_back(&old, new)
            .unwrap_or_else(|| self.keep_or_choose_next(&old, chosen, new, &deleted));
        Choice { is_focus_moved: self.focus != before, paths }
    }

    /// The pictures that Undo brought back, if there are any: chosen, and the first has the focus.
    fn choose_brought_back(&mut self, old: &[PathBuf], new: &[Listed]) -> Option<HashSet<PathBuf>> {
        let back = self.brought_back.take()?;
        let old: HashSet<&PathBuf> = old.iter().filter(|_| !back.were_in_trash).collect();
        let back: HashSet<PathBuf> = back.paths.into_iter().filter(|p| !old.contains(p)).collect();
        let back: Vec<&Path> = new.iter().map(|l| l.path).filter(|p| back.contains(*p)).collect();
        self.goes_to(back.first()?);
        self.gone.clear();
        Some(back.into_iter().map(Path::to_path_buf).collect())
    }

    fn keep_or_choose_next(
        &mut self,
        old: &[PathBuf],
        chosen: Vec<PathBuf>,
        new: &[Listed],
        deleted: &HashSet<PathBuf>,
    ) -> HashSet<PathBuf> {
        let in_new: HashSet<&Path> = new.iter().map(|l| l.path).collect();
        let has = |p: &PathBuf| in_new.contains(p.as_path());
        let had = chosen.len();
        let gone = std::mem::take(&mut self.gone);
        let was_deleted = |p: &PathBuf| deleted.contains(p);
        let were_theirs = [&self.focus, &self.instead_of].into_iter().flatten().any(was_deleted)
            || chosen.iter().chain(&gone).any(was_deleted);
        let (kept, gone): (Vec<_>, Vec<_>) = chosen.into_iter().chain(gone).partition(has);
        self.gone = gone;

        let pictures: HashSet<&Path> = new.iter().filter(|l| !l.is_folder).map(|l| l.path).collect();
        let nearest = |to: Option<&PathBuf>, among: &dyn Fn(&Path) -> bool| {
            let at = to.and_then(|to| old.iter().position(|p| p == to))?;
            let is_one = |p: &&PathBuf| among(p);
            old[at + 1..].iter().find(is_one).or_else(|| old[..at].iter().rev().find(is_one)).cloned()
        };
        let in_kept: HashSet<&Path> = kept.iter().map(PathBuf::as_path).collect();
        let is_kept = |p: &Path| in_kept.contains(p);

        if were_theirs && kept.is_empty() {
            self.gone.clear();
            // From the one with the focus, if it was among them, else from the last of them. (If the
            // list had lost them already, the focus is on the next one.)
            let from = self.focus.iter().chain(old.iter().rev()).find(|p| was_deleted(p) && !has(p));
            let next = nearest(from, &|p| pictures.contains(p))
                .or_else(|| self.focus.clone().filter(|f| pictures.contains(f.as_path())));
            if let Some(next) = next {
                self.goes_to(&next);
                return HashSet::from([next]);
            }
        }
        if let Some(theirs) = self.instead_of.take_if(|p| has(p)) {
            self.focus = Some(theirs);
        }
        if self.focus.as_ref().is_none_or(|f| !has(f)) {
            let lost = self.focus.clone();
            if !kept.is_empty() {
                self.focus = nearest(lost.as_ref(), &is_kept).or_else(|| kept.first().cloned());
            } else if let Some(first) = new.first() {
                self.focus = nearest(lost.as_ref(), &|p| pictures.contains(p))
                    .or_else(|| nearest(lost.as_ref(), &|p| in_new.contains(p)))
                    .or_else(|| Some(first.path.to_path_buf()));
                if self.instead_of.is_none() {
                    self.instead_of = lost;
                }
            }
        } else if let ([one], true) = (&kept[..], kept.len() != had) {
            self.focus = Some(one.clone());
        }
        if self.focus.as_deref().is_some_and(is_kept) {
            self.instead_of = None;
        }
        kept.into_iter().collect()
    }

    /// The picture or folder that the focus belongs to.
    pub fn focus(&self) -> Option<&Path> {
        self.focus.as_deref()
    }

    /// What an action is to do now. Told once that something is in the way, the user can do it by
    /// repeating it.
    pub fn action_for(&mut self, now: InGrid) -> ActionFor {
        let InGrid { chosen, focused, is_folder_focused, in_sight } = now;
        if !chosen.is_empty() {
            // The one to scroll to, if there is none to be seen.
            let out_of_sight = || {
                if chosen.iter().any(|p| in_sight.contains(p)) {
                    return None;
                }
                let focused = focused.and_then(|f| chosen.iter().find(|p| p.as_path() == f));
                Some(focused.unwrap_or(&chosen[0]).clone())
            };
            if !self.gone.is_empty() {
                let gone = std::mem::take(&mut self.gone).len();
                // Both at once: repeated, it is done.
                let scroll_to = out_of_sight();
                return ActionFor::PartLeft { left: chosen.len(), chosen: chosen.len() + gone, scroll_to };
            }
            if let ([one], Some(focused)) = (&chosen[..], focused.filter(|f| *f != chosen[0])) {
                return ActionFor::FocusElsewhere { chosen: one.clone(), focused: focused.to_path_buf() };
            }
            if let Some(path) = out_of_sight() {
                return ActionFor::ScrollTo { path, count: chosen.len() };
            }
            return ActionFor::These(chosen);
        }
        match focused {
            Some(path)
                if self.gone.is_empty()
                    && self.instead_of.is_none()
                    && !is_folder_focused
                    && self.focus() == Some(path) =>
            {
                let path = path.to_path_buf();
                if in_sight.contains(&path) {
                    ActionFor::These(vec![path])
                } else {
                    ActionFor::ScrollTo { path, count: 1 }
                }
            }
            _ => ActionFor::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid of pictures with nothing on screen: its list, the choice and the focus. What is named
    /// in capitals is a folder.
    #[derive(Default)]
    struct Grid {
        target: Target,
        list: Vec<PathBuf>,
        chosen: Vec<PathBuf>,
        focus: Option<PathBuf>,
        out_of_sight: Vec<PathBuf>,
    }

    fn paths(names: &str) -> Vec<PathBuf> {
        names.split_whitespace().map(PathBuf::from).collect()
    }

    fn is_folder(path: &Path) -> bool {
        path.to_string_lossy().chars().all(char::is_uppercase)
    }

    fn listed(paths: &[PathBuf]) -> Vec<Listed<'_>> {
        paths.iter().map(|path| Listed { path, is_folder: is_folder(path) }).collect()
    }

    impl Grid {
        fn of(names: &str) -> Grid {
            let mut grid = Grid::default();
            grid.list_is(names);
            grid
        }

        /// A click, or an arrow key: chooses it alone.
        fn go_to(&mut self, name: &str) {
            self.choose(name, name);
        }

        /// The user chooses `names`, with the focus on `focus`.
        fn choose(&mut self, names: &str, focus: &str) {
            self.chosen = paths(names);
            let single = Some(&self.chosen).filter(|c| c.len() == 1).map(|c| c[0].as_path());
            self.target.user_chose(single, Some(Path::new(focus)));
            self.focus = self.target.focus().map(Path::to_path_buf);
        }

        /// Ctrl with an arrow: the focus alone.
        fn move_focus_to(&mut self, name: &str) {
            self.focus = Some(name.into());
            self.target.user_focused(Path::new(name), !self.chosen.is_empty());
        }

        fn list_is(&mut self, names: &str) {
            let new = paths(names);
            let were_apart = self.chosen.len() == 1 && self.focus.as_ref() != self.chosen.first();
            let choice = self.target.list_changes(
                &listed(&self.list),
                std::mem::take(&mut self.chosen),
                &listed(&new),
            );
            self.chosen = new.iter().filter(|p| choice.paths.contains(*p)).cloned().collect();
            assert_eq!(self.chosen.len(), choice.paths.len(), "only what the list has is chosen");
            self.list = new;
            self.focus =
                self.target.focus().filter(|f| self.list.iter().any(|p| p == f)).map(Path::to_path_buf);
            assert!(self.focus.is_some() || self.list.is_empty(), "the focus is somewhere");
            if let ([one], false) = (&self.chosen[..], were_apart) {
                assert_eq!(Some(one), self.focus.as_ref(), "a single choice has the focus");
            }
        }

        fn go_to_place(&mut self, names: &str) {
            self.target.place_changes();
            self.chosen.clear();
            self.list_is(names);
        }

        fn delete(&mut self, names: &str, list: &str) {
            self.target.user_deleted(&paths(names));
            self.list_is(list);
        }

        /// The choice and the focus.
        fn state(&self) -> (String, String) {
            let names: Vec<_> = self.chosen.iter().map(|p| p.to_string_lossy()).collect();
            (names.join(" "), self.focus.as_ref().map(|f| f.display().to_string()).unwrap_or_default())
        }

        #[track_caller]
        fn has(&self, chosen: &str, focus: &str) {
            assert_eq!(self.state(), (chosen.into(), focus.into()));
        }

        fn action(&mut self) -> ActionFor {
            let is_seen = |p: &&PathBuf| !self.out_of_sight.contains(p);
            let in_sight = self.list.iter().filter(is_seen).cloned().collect();
            self.target.action_for(InGrid {
                chosen: self.chosen.clone(),
                focused: self.focus.as_deref(),
                is_folder_focused: self.focus.as_deref().is_some_and(is_folder),
                in_sight: &in_sight,
            })
        }
    }

    fn these(names: &str) -> ActionFor {
        ActionFor::These(paths(names))
    }

    #[test]
    fn a_new_file_or_order_doesnt_change_what_an_action_is_for() {
        let mut g = Grid::of("a b c d");
        g.move_focus_to("b");
        g.list_is("new a b c d");
        g.has("", "b");
        assert_eq!(g.action(), these("b"));
        g.choose("b c d", "d");
        g.list_is("newer new a b c d");
        assert_eq!(g.action(), these("b c d"));
        g.list_is("d c b a new newer");
        g.has("d c b", "d");
        assert_eq!(g.action(), these("d c b"));
    }

    #[test]
    fn another_place_has_nothing_chosen_and_its_first_picture_focused() {
        let mut g = Grid::of("a b c d");
        g.choose("b c", "c");
        g.list_is("a c d");
        g.go_to_place("d c b a");
        g.has("", "d");
        assert_eq!(g.action(), these("d"));
        // Back again: what was chosen there isn't any more.
        g.go_to_place("a b c d");
        g.has("", "a");
        // An empty place, and the first pictures that come into it.
        g.go_to_place("");
        assert_eq!(g.action(), ActionFor::Nothing);
        g.list_is("x y");
        assert_eq!(g.action(), these("x"));
    }

    /// Rated out of "3 stars and up", or gone from the disk.
    #[test]
    fn the_next_picture_gets_the_focus_but_no_action() {
        for is_chosen in [false, true] {
            let mut g = Grid::of("a b c");
            if is_chosen {
                g.go_to("b")
            } else {
                g.move_focus_to("b")
            }
            g.list_is("a c");
            g.has("", "c");
            assert_eq!(g.action(), ActionFor::Nothing);
            // Not by asking once more, nor by another change.
            assert_eq!(g.action(), ActionFor::Nothing);
            g.list_is("new a c");
            assert_eq!(g.action(), ActionFor::Nothing);
            g.list_is("new a");
            g.has("", "a");
            assert_eq!(g.action(), ActionFor::Nothing);
            // Coming back to the same picture isn't a move (a dialog closed), choosing it is.
            g.move_focus_to("a");
            assert_eq!(g.action(), ActionFor::Nothing);
            g.go_to("a");
            assert_eq!(g.action(), these("a"));
        }
        // All of them gone, and others in their place.
        let mut g = Grid::of("a");
        g.list_is("");
        g.list_is("x y");
        g.has("", "x");
        assert_eq!(g.action(), ActionFor::Nothing);
    }

    #[test]
    fn a_picture_that_comes_back_is_chosen_again() {
        let mut g = Grid::of("a b c d");
        g.choose("b c", "b");
        g.list_is("a d");
        assert_eq!(g.action(), ActionFor::Nothing);
        g.list_is("a b c d");
        g.has("b c", "b");
        assert_eq!(g.action(), these("b c"));
        // Not once the user has gone on.
        g.list_is("a d");
        g.go_to("a");
        g.list_is("a b c d");
        g.has("a", "a");
        // With the focus only.
        g.choose("", "b");
        g.list_is("a c d");
        g.list_is("a b c d");
        g.has("", "b");
        assert_eq!(g.action(), these("b"));
    }

    #[test]
    fn a_part_of_the_choice_is_told_first() {
        let mut g = Grid::of("a b c d");
        g.choose("b c d", "b");
        g.list_is("a c d");
        g.has("c d", "c");
        g.list_is("a d");
        g.has("d", "d");
        assert_eq!(g.action(), ActionFor::PartLeft { left: 1, chosen: 3, scroll_to: None });
        assert_eq!(g.action(), these("d"));
        // A new choice is a whole one.
        g.choose("a d", "a");
        g.list_is("a");
        g.go_to("a");
        assert_eq!(g.action(), these("a"));
    }

    #[test]
    fn a_part_out_of_sight_is_told_once() {
        let mut g = Grid::of("a b c d");
        g.choose("a b c", "b");
        g.list_is("b c d");
        g.out_of_sight = paths("b c");
        let scroll_to = Some("b".into());
        assert_eq!(g.action(), ActionFor::PartLeft { left: 2, chosen: 3, scroll_to });
        // It was scrolled to.
        g.out_of_sight.clear();
        assert_eq!(g.action(), these("b c"));
    }

    /// The user went on before the list came without the pictures deleted: they stay where they are.
    #[test]
    fn after_a_delete_the_next_isnt_chosen_if_the_user_has_moved() {
        let mut g = Grid::of("a b c d e");
        g.go_to("b");
        g.target.user_deleted(&paths("b"));
        g.move_focus_to("e");
        g.list_is("a c d e");
        g.has("", "e");
    }

    #[test]
    fn many_pictures_take_no_time() {
        let names = |range: std::ops::Range<usize>| -> Vec<PathBuf> {
            range.map(|i| format!("/pictures/of/somewhere/p{i:05}.jpg").into()).collect()
        };
        let (all, gone, left) = (names(0..40_000), names(0..20_000), names(20_000..40_000));
        let mut target = Target::default();
        target.user_chose(None, Some(&all[30_000]));
        target.user_deleted(&gone);
        let start = std::time::Instant::now();
        target.list_changes(&listed(&all), gone, &listed(&left));
        // (A twentieth of it, and minutes if each is looked for among all the others.)
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    #[test]
    fn a_picture_out_of_sight_is_scrolled_to_first() {
        let mut g = Grid::of("a b c d");
        g.move_focus_to("b");
        g.out_of_sight = paths("b c");
        assert_eq!(g.action(), ActionFor::ScrollTo { path: "b".into(), count: 1 });
        g.choose("b c", "c");
        assert_eq!(g.action(), ActionFor::ScrollTo { path: "c".into(), count: 2 });
        // One of those chosen can be seen.
        g.choose("a b", "b");
        assert_eq!(g.action(), these("a b"));
    }

    #[test]
    fn a_renamed_picture_is_the_same_one() {
        let mut g = Grid::of("a b c");
        g.choose("a b", "b");
        // Renamed twice before the list is made again.
        g.target.files_renamed(&[("a".into(), "b".into()), ("b".into(), "x".into())]);
        g.target.files_renamed(&[("x".into(), "y".into())]);
        g.list_is("b c y");
        g.has("b y", "y");
        assert_eq!(g.action(), these("b y"));
        // Undone: it isn't brought back, it was there.
        g.go_to("c");
        g.target.files_renamed(&[("y".into(), "b2".into())]);
        g.target.undo_brought_back(&paths("b2"), false);
        g.list_is("b b2 c");
        g.has("c", "c");
    }

    #[test]
    fn a_folder_isnt_acted_on() {
        let mut g = Grid::of("A a b");
        g.has("", "A");
        assert_eq!(g.action(), ActionFor::Nothing);
    }

    #[test]
    fn the_focus_apart_from_the_choice_stops_an_action() {
        let mut g = Grid::of("a b c");
        g.go_to("a");
        g.move_focus_to("c");
        let apart = || ActionFor::FocusElsewhere { chosen: "a".into(), focused: "c".into() };
        assert_eq!(g.action(), apart());
        assert_eq!(g.action(), apart());
        // On the way to choosing it too: a new file doesn't take the focus back.
        g.list_is("a b c d");
        g.has("a", "c");
        g.choose("a c", "c");
        assert_eq!(g.action(), these("a c"));
        // One of them taken out of the choice: the other has the focus.
        g.choose("a", "c");
        g.has("a", "a");
        assert_eq!(g.action(), these("a"));
    }

    #[test]
    fn after_delete_the_next_picture_is_chosen() {
        let mut g = Grid::of("A a b c d e");
        g.go_to("b");
        g.delete("b", "A a c d e");
        g.has("c", "c");
        assert_eq!(g.action(), these("c"));
        // It follows its picture, not its place.
        g.list_is("A new a c d e");
        assert_eq!(g.action(), these("c"));
        // Several at once: the one after that with the focus.
        g.choose("a c", "a");
        g.delete("a c", "A new d e");
        g.has("d", "d");
        // The last: the one before.
        g.go_to("e");
        g.delete("e", "A new d");
        g.has("d", "d");
        // With the focus only.
        g.choose("", "new");
        g.delete("new", "A d");
        g.has("d", "d");
        // The only picture: a folder can't be chosen.
        g.delete("d", "A");
        g.has("", "A");
        assert_eq!(g.action(), ActionFor::Nothing);
        g.delete("A", "");
        g.has("", "");
    }

    #[test]
    fn after_delete_the_next_is_chosen_also_if_the_list_changed_first() {
        let mut g = Grid::of("a b c");
        g.go_to("b");
        g.list_is("a c");
        g.has("", "c");
        g.delete("b", "a c");
        g.has("c", "c");
        // The user has gone on meanwhile, or chosen: that stays.
        for is_chosen in [false, true] {
            let mut g = Grid::of("a b c d");
            g.go_to("b");
            if is_chosen {
                g.go_to("d")
            } else {
                g.choose("", "d")
            }
            g.delete("b", "a c d");
            g.has(if is_chosen { "d" } else { "" }, "d");
        }
    }

    #[test]
    fn after_a_delete_in_part_the_rest_stays_chosen() {
        let mut g = Grid::of("a b c d");
        g.choose("b c", "b");
        // (`user_deleted` isn't told of it.)
        g.list_is("a c d");
        g.has("c", "c");
        assert_eq!(g.action(), ActionFor::PartLeft { left: 1, chosen: 2, scroll_to: None });
    }

    /// Delete, Right, Delete, Undo, Undo: the choice and the focus were on two pictures.
    #[test]
    fn undo_gives_the_choice_and_the_focus_back() {
        let mut g = Grid::of("a b c d");
        g.go_to("b");
        g.delete("b", "a c d");
        g.go_to("d");
        g.delete("d", "a c");
        g.has("c", "c");
        g.target.undo_brought_back(&paths("d"), true);
        g.list_is("a c d");
        g.has("d", "d");
        g.target.undo_brought_back(&paths("b"), true);
        g.list_is("a b c d");
        g.has("b", "b");
        assert_eq!(g.action(), these("b"));
        // The scanner was first.
        g.delete("b", "a c d");
        g.list_is("a b c d");
        g.target.undo_brought_back(&paths("b"), true);
        g.list_is("a b c d");
        g.has("b", "b");
        // Several.
        g.choose("b d", "d");
        g.delete("b d", "a c");
        g.target.undo_brought_back(&paths("d b"), true);
        g.list_is("a b c d");
        g.has("b d", "b");
        // Rated out of the place shown, and the next one chosen.
        g.go_to("b");
        g.list_is("a c d");
        g.go_to("c");
        g.target.undo_brought_back(&paths("b"), false);
        g.list_is("a b c d");
        g.has("b", "b");
        // It never went, or isn't here: what is chosen stays.
        g.go_to("c");
        for undone in ["a", "elsewhere"] {
            g.target.undo_brought_back(&paths(undone), false);
            g.list_is("a b c d");
            g.has("c", "c");
        }
    }

    /// Any change after any other: a single choice and the focus are the same picture, and an
    /// action is only for what is chosen or has the focus.
    #[test]
    fn choice_and_focus_stay_together_whatever_happens() {
        let mut state = 7u64;
        let mut any = |n: usize| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as usize % n
        };
        let all = paths("a b c d e f g");
        for _ in 0..3000 {
            let mut g = Grid::of("a b c d e f g");
            for _ in 0..12 {
                let pick = |i: usize| g.list.get(i % g.list.len().max(1)).map(|p| p.display().to_string());
                let (one, two) = (pick(any(7)), pick(any(7)));
                let new: Vec<String> =
                    all.iter().filter(|_| any(4) > 0).map(|p| p.display().to_string()).collect();
                let without: Vec<String> = g
                    .list
                    .iter()
                    .filter(|p| !g.chosen.contains(p))
                    .map(|p| p.display().to_string())
                    .collect();
                match (any(7), one, two) {
                    (0, Some(one), _) => g.go_to(&one),
                    (1, Some(one), Some(two)) if one != two => g.choose(&format!("{one} {two}"), &two),
                    (2, Some(one), _) => g.choose("", &one),
                    (3, ..) => {
                        let chosen: Vec<_> = g.chosen.iter().map(|p| p.display().to_string()).collect();
                        g.delete(&chosen.join(" "), &without.join(" "));
                    }
                    (4, ..) => {
                        g.target.undo_brought_back(&all, any(2) == 0);
                        g.list_is("a b c d e f g");
                    }
                    (5, ..) => g.go_to_place(&new.join(" ")),
                    _ => g.list_is(&new.join(" ")),
                }
                // (`list_is` checks the rest.)
                match g.action() {
                    ActionFor::These(paths) if g.chosen.is_empty() => {
                        assert_eq!(Some(&paths[0]), g.focus.as_ref())
                    }
                    ActionFor::These(paths) => assert_eq!(paths, g.chosen),
                    ActionFor::FocusElsewhere { .. } => panic!("apart: {:?}", g.state()),
                    _ => {}
                }
            }
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Event {
        GoTo(&'static str),
        ChooseBoth,
        MoveFocusTo(&'static str),
        ListIs(&'static str),
        DeleteChosen,
        UndoBringsBack { from_trash: bool },
        Act,
    }

    /// Every way to choose, delete, undo and lose pictures in a list of three: an action is only for a
    /// picture that the user chose or moved to, that came after one the user deleted, or that Undo
    /// brought back. Never for one that got the focus because another went.
    #[test]
    fn no_way_leads_to_an_action_for_another_picture() {
        use Event::*;
        let mut events = vec![ChooseBoth, DeleteChosen, Act];
        events.extend(["a", "b", "c"].map(GoTo));
        events.extend(["a", "b", "c"].map(MoveFocusTo));
        events.extend(["", "a", "b", "c", "a b", "a c", "b c", "a b c", "c b a"].map(ListIs));
        events.extend([true, false].map(|from_trash| UndoBringsBack { from_trash }));
        let run = |way: &[Event]| {
            let mut g = Grid::of("a b c");
            // The first picture of a place is what the user sees chosen by coming there.
            let mut meant: HashSet<PathBuf> = paths("a").into_iter().collect();
            let mut out = None;
            for event in way {
                out = None;
                let has = |g: &Grid, name: &str| g.list.iter().any(|p| p == Path::new(name));
                match *event {
                    GoTo(name) if has(&g, name) => {
                        g.go_to(name);
                        meant = paths(name).into_iter().collect();
                    }
                    ChooseBoth if g.list.len() > 1 => {
                        let two = g.list[..2].to_vec();
                        g.choose(
                            &format!("{} {}", two[0].display(), two[1].display()),
                            &two[1].to_string_lossy(),
                        );
                        meant = two.into_iter().collect();
                    }
                    MoveFocusTo(name) if has(&g, name) => {
                        g.move_focus_to(name);
                        meant.insert(name.into());
                    }
                    ListIs(names) => g.list_is(names),
                    DeleteChosen if !g.chosen.is_empty() => {
                        let deleted = g.chosen.clone();
                        let left: Vec<_> = g.list.iter().filter(|p| !deleted.contains(p)).cloned().collect();
                        let names = |of: &[PathBuf]| {
                            of.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(" ")
                        };
                        g.delete(&names(&deleted), &names(&left));
                        // The next one is chosen, for the user to see.
                        meant.extend(g.chosen.iter().cloned());
                    }
                    UndoBringsBack { from_trash } => {
                        g.target.undo_brought_back(&paths("a b"), from_trash);
                        g.list_is("a b c");
                        meant.extend(g.chosen.iter().cloned());
                    }
                    Act => {
                        let action = g.action();
                        if let ActionFor::These(these) = &action {
                            assert!(these.iter().all(|p| meant.contains(p)), "{way:?}: {these:?}");
                        }
                        out = Some(format!("{action:?}"));
                    }
                    _ => {}
                }
            }
            let sorted = |paths: &mut dyn Iterator<Item = &PathBuf>| {
                let mut paths: Vec<PathBuf> = paths.cloned().collect();
                paths.sort();
                paths
            };
            let t = &g.target;
            assert!(t.renamed.is_empty() && t.brought_back.is_none(), "{way:?}: used by the list");
            let of_target = (sorted(&mut t.gone.iter()), t.focus.clone(), t.instead_of.clone());
            let of_grid = (g.list.clone(), g.chosen.clone(), g.focus.clone());
            (of_target, sorted(&mut t.deleted.iter()), of_grid, sorted(&mut meant.iter()), out)
        };
        let ways = crate::testutil::explore(&events, run);
        eprintln!("{} states", ways.len());
    }
}
