//! Which pictures an action in the grid is for: the ones the user chose or moved to, by their
//! paths, whatever becomes of the list. When they aren't in it any more, no other picture takes
//! their place: nothing is done until the user has chosen, or moved.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What an action is to do.
#[derive(Debug, PartialEq)]
pub(super) enum ActionFor {
    /// These pictures.
    These(Vec<PathBuf>),
    /// Nothing yet: this picture, which it is for, isn't in sight. It is to be scrolled to.
    ScrollTo(PathBuf),
    /// Nothing yet: only `left` of the `chosen` pictures are in the list.
    PartLeft { left: usize, chosen: usize },
    /// Nothing: there is no picture that the user chose or moved to.
    Nothing,
}

/// What the grid has at the time of an action.
pub(super) struct InGrid<'a> {
    /// The pictures chosen in the list, in its order.
    pub chosen: Vec<PathBuf>,
    /// The picture or folder with the focus.
    pub focused: Option<&'a Path>,
    pub is_folder_focused: bool,
    /// Whether a picture can be seen.
    pub is_in_sight: &'a dyn Fn(&Path) -> bool,
}

#[derive(Default)]
pub(super) struct Target {
    /// Pictures the user chose that the list doesn't have now.
    gone: Vec<PathBuf>,
    /// The picture or folder the user moved the focus to.
    moved_to: Option<PathBuf>,
    /// Where the focus was seen last, whoever put it there.
    seen_at: Option<PathBuf>,
    /// Files renamed or moved since the list was made: from, to.
    renamed: Vec<HashMap<PathBuf, PathBuf>>,
}

impl Target {
    /// The user chose pictures (or none).
    pub fn choice_was_made(&mut self) {
        self.gone.clear();
    }

    /// The focus is on `path` now, other than by a change of the list: if it wasn't, the user moved
    /// it. `is_any_chosen`: in the list.
    pub fn focus_is_at(&mut self, path: &Path, is_any_chosen: bool) {
        if self.seen_at.as_deref() != Some(path) {
            self.user_moved_to(path, is_any_chosen);
        }
    }

    /// The user went to `path`.
    pub fn user_moved_to(&mut self, path: &Path, is_any_chosen: bool) {
        self.seen_at = Some(path.to_path_buf());
        self.moved_to = Some(path.to_path_buf());
        if !is_any_chosen {
            self.gone.clear();
        }
    }

    /// The list changed, and the focus came to `path` by that. It stands for a picture only if the
    /// user went there before, or hadn't been in the list at all.
    pub fn focus_landed(&mut self, path: Option<&Path>) {
        self.seen_at = path.map(Path::to_path_buf);
        if self.moved_to.is_none() && self.gone.is_empty() {
            self.moved_to = self.seen_at.clone();
        }
    }

    /// Files were renamed or moved: the same pictures by other paths from the next list on.
    pub fn files_renamed(&mut self, renamed: &[(PathBuf, PathBuf)]) {
        if !renamed.is_empty() {
            self.renamed.push(renamed.iter().cloned().collect());
        }
    }

    /// The list is about to be made of `list`, with `chosen` chosen in it until now. Gives those to
    /// choose in the new one; `focus` tells the one to focus.
    pub fn list_changes(&mut self, chosen: Vec<PathBuf>, list: &HashSet<&Path>) -> HashSet<PathBuf> {
        let renamed = std::mem::take(&mut self.renamed);
        let now = |path: PathBuf| renamed.iter().fold(path, |p, names| names.get(&p).cloned().unwrap_or(p));
        self.moved_to = self.moved_to.take().map(now);
        let gone = std::mem::take(&mut self.gone);
        let (chosen, gone): (Vec<_>, Vec<_>) =
            chosen.into_iter().chain(gone).map(now).partition(|p| list.contains(p.as_path()));
        self.gone = gone;
        chosen.into_iter().collect()
    }

    /// The picture or folder that the focus belongs to.
    pub fn focus(&self) -> Option<&Path> {
        self.moved_to.as_deref()
    }

    /// What an action is to do now. Told once that something is in the way, the user can do it by
    /// repeating it.
    pub fn action_for(&mut self, now: InGrid) -> ActionFor {
        let InGrid { chosen, focused, is_folder_focused, is_in_sight } = now;
        if !chosen.is_empty() {
            if !self.gone.is_empty() {
                let gone = std::mem::take(&mut self.gone).len();
                return ActionFor::PartLeft { left: chosen.len(), chosen: chosen.len() + gone };
            }
            if !chosen.iter().any(|p| is_in_sight(p)) {
                let focused = focused.and_then(|f| chosen.iter().find(|p| p.as_path() == f));
                return ActionFor::ScrollTo(focused.unwrap_or(&chosen[0]).clone());
            }
            return ActionFor::These(chosen);
        }
        match focused {
            Some(path) if self.gone.is_empty() && !is_folder_focused && self.focus() == Some(path) => {
                if is_in_sight(path) {
                    ActionFor::These(vec![path.to_path_buf()])
                } else {
                    ActionFor::ScrollTo(path.to_path_buf())
                }
            }
            _ => ActionFor::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid of pictures with nothing on screen: its list, the choice, and the focus by place, as
    /// GTK leaves it.
    struct Grid {
        target: Target,
        list: Vec<PathBuf>,
        chosen: Vec<PathBuf>,
        focus: usize,
        out_of_sight: Vec<PathBuf>,
    }

    fn paths(names: &str) -> Vec<PathBuf> {
        names.split_whitespace().map(PathBuf::from).collect()
    }

    impl Grid {
        fn of(names: &str) -> Grid {
            let list = paths(names);
            Grid { target: Target::default(), list, chosen: vec![], focus: 0, out_of_sight: vec![] }
        }

        fn move_to(&mut self, name: &str) {
            self.focus = self.list.iter().position(|p| p == Path::new(name)).unwrap();
            self.target.focus_is_at(Path::new(name), !self.chosen.is_empty());
        }

        fn choose(&mut self, names: &str) {
            self.chosen = paths(names);
            self.target.choice_was_made();
        }

        /// The list becomes `names`; the focus stays at its place if its picture has gone.
        fn list_is(&mut self, names: &str) {
            self.list = paths(names);
            let list: HashSet<&Path> = self.list.iter().map(|p| p.as_path()).collect();
            let chosen = self.target.list_changes(std::mem::take(&mut self.chosen), &list);
            self.chosen = self.list.iter().filter(|p| chosen.contains(*p)).cloned().collect();
            let kept = self.target.focus().and_then(|f| self.list.iter().position(|p| p == f));
            self.focus = kept.unwrap_or(self.focus.min(self.list.len().saturating_sub(1)));
            self.target.focus_landed(self.list.get(self.focus).map(|p| p.as_path()));
        }

        fn action(&mut self) -> ActionFor {
            let out = &self.out_of_sight;
            self.target.action_for(InGrid {
                chosen: self.chosen.clone(),
                focused: self.list.get(self.focus).map(|p| p.as_path()),
                is_folder_focused: false,
                is_in_sight: &|p| !out.iter().any(|o| o == p),
            })
        }
    }

    fn these(names: &str) -> ActionFor {
        ActionFor::These(paths(names))
    }

    #[test]
    fn a_new_file_doesnt_change_what_an_action_is_for() {
        let mut g = Grid::of("a b c d");
        g.move_to("b");
        assert_eq!(g.action(), these("b"));
        g.list_is("new a b c d");
        assert_eq!(g.action(), these("b"));
        g.choose("b c d");
        g.list_is("newer new a b c d");
        assert_eq!(g.action(), these("b c d"));
        // Sorted the other way.
        g.list_is("d c b a new newer");
        assert_eq!(g.action(), these("d c b"));
    }

    /// Rated out of "3 stars and up": the next picture, which has its place now, isn't rated.
    #[test]
    fn nothing_takes_the_place_of_a_picture_that_has_gone() {
        for is_chosen in [false, true] {
            let mut g = Grid::of("a b c");
            g.move_to("b");
            if is_chosen {
                g.choose("b");
            }
            g.list_is("a c");
            assert_eq!(g.action(), ActionFor::Nothing);
            // Not by asking once more, nor by another change.
            assert_eq!(g.action(), ActionFor::Nothing);
            g.list_is("new a c");
            assert_eq!(g.action(), ActionFor::Nothing);
            // Coming back to the same picture isn't a move (a dialog closed), going to another is.
            g.target.focus_is_at(&g.list[g.focus].clone(), false);
            assert_eq!(g.action(), ActionFor::Nothing);
            g.move_to("c");
            assert_eq!(g.action(), these("c"));
            g.move_to("a");
            assert_eq!(g.action(), these("a"));
        }
    }

    #[test]
    fn a_picture_that_comes_back_is_chosen_again() {
        let mut g = Grid::of("a b c d");
        g.move_to("b");
        g.choose("b c");
        g.list_is("a d");
        assert_eq!(g.action(), ActionFor::Nothing);
        g.list_is("a b c d");
        assert_eq!(g.action(), these("b c"));
        assert_eq!(g.focus, 1);
    }

    #[test]
    fn a_part_of_the_choice_is_told_first() {
        let mut g = Grid::of("a b c d");
        g.move_to("b");
        g.choose("b c d");
        g.list_is("a c d");
        g.list_is("a d");
        assert_eq!(g.action(), ActionFor::PartLeft { left: 1, chosen: 3 });
        assert_eq!(g.action(), these("d"));
        // A new choice is a whole one.
        g.choose("a d");
        g.list_is("a");
        g.choose("a");
        assert_eq!(g.action(), these("a"));
    }

    #[test]
    fn a_picture_out_of_sight_is_scrolled_to_first() {
        let mut g = Grid::of("a b c d");
        g.move_to("b");
        g.out_of_sight = paths("b");
        assert_eq!(g.action(), ActionFor::ScrollTo("b".into()));
        g.choose("b");
        assert_eq!(g.action(), ActionFor::ScrollTo("b".into()));
        // One of those chosen can be seen.
        g.choose("a b");
        assert_eq!(g.action(), these("a b"));
    }

    #[test]
    fn a_renamed_picture_is_the_same_one() {
        let mut g = Grid::of("a b c");
        g.move_to("b");
        g.choose("a b");
        // Renamed twice before the list is made again.
        g.target.files_renamed(&[("a".into(), "b".into()), ("b".into(), "x".into())]);
        g.target.files_renamed(&[("x".into(), "y".into())]);
        g.list_is("b c y");
        assert_eq!(g.action(), these("b y"));
        g.choose("");
        assert_eq!(g.action(), these("y"));
    }

    #[test]
    fn the_first_list_has_its_first_picture_focused() {
        let mut g = Grid::of("");
        g.list_is("a b");
        assert_eq!(g.action(), these("a"));
    }

    #[test]
    fn a_folder_isnt_acted_on() {
        let mut target = Target::default();
        target.focus_is_at(Path::new("folder"), false);
        let now = InGrid {
            chosen: vec![],
            focused: Some(Path::new("folder")),
            is_folder_focused: true,
            is_in_sight: &|_| true,
        };
        assert_eq!(target.action_for(now), ActionFor::Nothing);
    }
}
