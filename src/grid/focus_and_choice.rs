//! The one rule for the focus and the choice in the grid, and for what an action is for.
//!
//! An action is for the pictures that are chosen and belong to the view shown now, else for the
//! picture with the focus. Focus and choice belong to pictures (paths), not to positions in the list:
//!
//! - The choice ends when the user goes to another view. It stays when the list of the same view
//!   changes (new files, another order).
//! - A single chosen picture has the focus: whatever moves one moves the other. Only Ctrl with an
//!   arrow parts them, on the way to choosing more; nothing is done then, and that is said.
//! - When the picture with the focus goes, the next one gets it (the one before, if it was the
//!   last), but an action isn't for that one until the user has moved or chosen. After the user's
//!   own Delete it is chosen.
//! - Undo gives the choice and the focus back to the pictures it brings back.
//!
//! Nothing here uses GTK: `focus.rs` says what happens in the grid, and carries out what is decided here.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Which pictures an action is for, or why it isn't done now.
#[derive(Debug, PartialEq)]
pub(super) enum ActionDecision {
    /// It is for these pictures.
    ActOn(Vec<PathBuf>),
    /// Not done yet: none of the `picture_count` pictures it is for is in sight. Scroll to this one.
    ScrollTo { path: PathBuf, picture_count: usize },
    /// Not done yet: of the `chosen_count` pictures that were chosen, only `left_count` are still in the list.
    /// If none of these is in sight, scroll to `scroll_to`.
    PartOfChoiceLeft { left_count: usize, chosen_count: usize, scroll_to: Option<PathBuf> },
    /// Not done: one picture is chosen, and the focus is on another.
    FocusElsewhere { chosen_path: PathBuf, focused_path: PathBuf },
    /// Not done: there is no picture that the user chose or moved to.
    Nothing,
}

/// The choice, the focus and what can be seen in the grid when an action is asked for.
pub(super) struct GridState<'a> {
    /// The pictures chosen in the list, in its order.
    pub chosen_paths: Vec<PathBuf>,
    /// The picture or folder with the focus; None with the focus elsewhere.
    pub focused_path: Option<&'a Path>,
    pub is_tile_focused: bool,
    /// The pictures that can be seen.
    pub paths_in_sight: &'a HashSet<PathBuf>,
}

/// A picture or a sub-folder in the grid's list.
#[derive(Clone, Copy)]
pub(super) struct ListedItem<'a> {
    pub path: &'a Path,
    pub is_tile: bool,
}

/// What is to be chosen in the grid's new list. (`FocusAndChoice::focus` says what is to have the focus.)
#[derive(Debug, PartialEq)]
pub(super) struct Choice {
    pub paths: HashSet<PathBuf>,
    /// Whether the focus goes to another picture than it was on.
    pub is_focus_moved: bool,
}

/// Pictures that Undo brought back.
struct RestoredPictures {
    paths: Vec<PathBuf>,
    /// They were in the trash. Then they count as brought back even if the list has them already: the
    /// scanner may have found them first.
    were_in_trash: bool,
}

/// What is remembered to apply the rule: whose the focus is, and what has happened to the user's pictures.
#[derive(Default)]
pub(super) struct FocusAndChoice {
    /// The pictures that the user chose and that aren't in the list now.
    chosen_but_gone: Vec<PathBuf>,
    /// The picture or folder the focus belongs to.
    focus: Option<PathBuf>,
    /// The picture that the user had moved to, if it left the list and the focus went to `focus` instead.
    original_focus: Option<PathBuf>,
    /// The files renamed or moved since the list was made: the new path by the old one, a map for each time.
    renames: Vec<HashMap<PathBuf, PathBuf>>,
    /// The pictures that the user's own Delete took away since the list was made.
    deleted_by_user: HashSet<PathBuf>,
    restored: Option<RestoredPictures>,
}

impl FocusAndChoice {
    /// The user goes to another view: forgets everything.
    pub fn user_left_view(&mut self) {
        *self = FocusAndChoice::default();
    }

    /// The user changed the choice. `only_chosen_path`: the picture chosen, if it is just one; `focused_path`:
    /// the one with the focus.
    pub fn user_chose(&mut self, only_chosen_path: Option<&Path>, focused_path: Option<&Path>) {
        self.chosen_but_gone.clear();
        if let Some(path) = only_chosen_path.or(focused_path) {
            self.set_focus(path);
        }
    }

    /// The user moved the focus to `path`. If it was there already (a dialog closed), nothing changes.
    pub fn user_focused(&mut self, path: &Path, is_any_chosen: bool) {
        if self.focus.as_deref() == Some(path) {
            return;
        }
        self.set_focus(path);
        if !is_any_chosen {
            self.chosen_but_gone.clear();
        }
    }

    fn set_focus(&mut self, path: &Path) {
        self.focus = Some(path.to_path_buf());
        self.original_focus = None;
        self.deleted_by_user.clear();
    }

    /// Files were renamed or moved. From the next list on, the same pictures have these new paths.
    pub fn files_renamed(&mut self, renamed: &[(PathBuf, PathBuf)]) {
        if !renamed.is_empty() {
            self.renames.push(renamed.iter().cloned().collect());
        }
    }

    /// The user deleted these: all the pictures that Delete was for are in the trash.
    pub fn user_deleted(&mut self, paths: &[PathBuf]) {
        self.deleted_by_user.extend(paths.iter().cloned());
    }

    /// Undo brought these back: from the trash, or into the view shown.
    pub fn undo_restored(&mut self, paths: &[PathBuf], were_in_trash: bool) {
        self.restored = Some(RestoredPictures { paths: paths.to_vec(), were_in_trash });
    }

    /// Whether the next list may change the choice or the focus even if it is the same as now.
    pub fn is_waiting_for_list(&self) -> bool {
        !self.renames.is_empty() || !self.deleted_by_user.is_empty() || self.restored.is_some()
    }

    /// The list `old_items`, with `chosen_paths` chosen in it, is about to become `new_items`. Decides what has
    /// the focus then, and gives what is to be chosen.
    pub fn update_for_new_list(
        &mut self,
        old_items: &[ListedItem],
        chosen_paths: Vec<PathBuf>,
        new_items: &[ListedItem],
    ) -> Choice {
        let renames = std::mem::take(&mut self.renames);
        let current_path = |path: PathBuf| {
            renames
                .iter()
                .fold(path, |path, new_path_by_old| new_path_by_old.get(&path).cloned().unwrap_or(path))
        };
        let old_paths: Vec<PathBuf> =
            old_items.iter().map(|item| current_path(item.path.to_path_buf())).collect();
        let chosen_paths: Vec<PathBuf> = chosen_paths.into_iter().map(current_path).collect();
        self.chosen_but_gone =
            std::mem::take(&mut self.chosen_but_gone).into_iter().map(current_path).collect();
        self.original_focus = self.original_focus.take().map(current_path);
        let old_focus = self.focus.take().map(current_path);
        self.focus = old_focus.clone();
        let deleted_by_user = std::mem::take(&mut self.deleted_by_user);

        let paths_to_choose = self.choose_restored(&old_paths, new_items).unwrap_or_else(|| {
            self.keep_or_choose_next(&old_paths, chosen_paths, new_items, &deleted_by_user)
        });
        Choice { is_focus_moved: self.focus != old_focus, paths: paths_to_choose }
    }

    /// If Undo brought pictures back: gives them, to be chosen, and gives the first of them the focus.
    fn choose_restored(
        &mut self,
        old_paths: &[PathBuf],
        new_items: &[ListedItem],
    ) -> Option<HashSet<PathBuf>> {
        let restored = self.restored.take()?;
        let old_paths: HashSet<&PathBuf> = old_paths.iter().filter(|_| !restored.were_in_trash).collect();
        let restored_paths: HashSet<PathBuf> =
            restored.paths.into_iter().filter(|path| !old_paths.contains(path)).collect();
        let restored_in_list: Vec<&Path> =
            new_items.iter().map(|item| item.path).filter(|path| restored_paths.contains(*path)).collect();
        self.set_focus(restored_in_list.first()?);
        self.chosen_but_gone.clear();
        Some(restored_in_list.into_iter().map(Path::to_path_buf).collect())
    }

    /// Keeps the choice and the focus on their pictures. If these are gone, finds the picture nearest to them:
    /// it gets the focus, and after the user's own Delete it is chosen too.
    fn keep_or_choose_next(
        &mut self,
        old_paths: &[PathBuf],
        chosen_paths: Vec<PathBuf>,
        new_items: &[ListedItem],
        deleted_by_user: &HashSet<PathBuf>,
    ) -> HashSet<PathBuf> {
        let new_paths: HashSet<&Path> = new_items.iter().map(|item| item.path).collect();
        let is_in_new_list = |path: &PathBuf| new_paths.contains(path.as_path());
        let old_chosen_count = chosen_paths.len();
        let paths_gone_before = std::mem::take(&mut self.chosen_but_gone);
        let was_deleted_by_user = |path: &PathBuf| deleted_by_user.contains(path);
        let has_user_deleted_any =
            [&self.focus, &self.original_focus].into_iter().flatten().any(was_deleted_by_user)
                || chosen_paths.iter().chain(&paths_gone_before).any(was_deleted_by_user);
        let (kept_paths, gone_paths): (Vec<_>, Vec<_>) =
            chosen_paths.into_iter().chain(paths_gone_before).partition(is_in_new_list);
        self.chosen_but_gone = gone_paths;

        let new_pictures: HashSet<&Path> =
            new_items.iter().filter(|item| !item.is_tile).map(|item| item.path).collect();
        let nearest = |lost_path: Option<&PathBuf>, is_candidate: &dyn Fn(&Path) -> bool| {
            let lost_index =
                lost_path.and_then(|lost_path| old_paths.iter().position(|path| path == lost_path))?;
            let is_match = |path: &&PathBuf| is_candidate(path);
            old_paths[lost_index + 1..]
                .iter()
                .find(is_match)
                .or_else(|| old_paths[..lost_index].iter().rev().find(is_match))
                .cloned()
        };
        let kept_set: HashSet<&Path> = kept_paths.iter().map(PathBuf::as_path).collect();
        let is_kept = |path: &Path| kept_set.contains(path);

        if has_user_deleted_any && kept_paths.is_empty() {
            self.chosen_but_gone.clear();
            // The next picture after the one with the focus, if that was deleted; else after the last of those
            // deleted. (If they had left the list before this, the focus is on the next one already.)
            let start_path = self
                .focus
                .iter()
                .chain(old_paths.iter().rev())
                .find(|path| was_deleted_by_user(path) && !is_in_new_list(path));
            let next_picture = nearest(start_path, &|path| new_pictures.contains(path)).or_else(|| {
                self.focus.clone().filter(|focused_path| new_pictures.contains(focused_path.as_path()))
            });
            if let Some(next_picture) = next_picture {
                self.set_focus(&next_picture);
                return HashSet::from([next_picture]);
            }
        }
        if let Some(original_focus) = self.original_focus.take_if(|path| is_in_new_list(path)) {
            self.focus = Some(original_focus);
        }
        if self.focus.as_ref().is_none_or(|focused_path| !is_in_new_list(focused_path)) {
            let lost_focus = self.focus.clone();
            if !kept_paths.is_empty() {
                self.focus = nearest(lost_focus.as_ref(), &is_kept).or_else(|| kept_paths.first().cloned());
            } else if let Some(first_item) = new_items.first() {
                self.focus = nearest(lost_focus.as_ref(), &|path| new_pictures.contains(path))
                    .or_else(|| nearest(lost_focus.as_ref(), &|path| new_paths.contains(path)))
                    .or_else(|| Some(first_item.path.to_path_buf()));
                if self.original_focus.is_none() {
                    self.original_focus = lost_focus;
                }
            }
        } else if let ([only_picture], true) = (&kept_paths[..], kept_paths.len() != old_chosen_count) {
            self.focus = Some(only_picture.clone());
        }
        if self.focus.as_deref().is_some_and(is_kept) {
            self.original_focus = None;
        }
        kept_paths.into_iter().collect()
    }

    /// The picture or folder that the focus belongs to.
    pub fn focus(&self) -> Option<&Path> {
        self.focus.as_deref()
    }

    /// Decides which pictures an action is for now, if any. When only a part of the choice is left, this says
    /// so once: if the user repeats the action, it is done.
    pub fn decide_action(&mut self, grid_state: GridState) -> ActionDecision {
        let GridState { chosen_paths, focused_path, is_tile_focused, paths_in_sight } = grid_state;
        if !chosen_paths.is_empty() {
            // The picture to scroll to, if none of those chosen is in sight.
            let path_to_scroll_to = || {
                if chosen_paths.iter().any(|path| paths_in_sight.contains(path)) {
                    return None;
                }
                let focused_chosen_path = focused_path
                    .and_then(|focused_path| chosen_paths.iter().find(|path| path.as_path() == focused_path));
                Some(focused_chosen_path.unwrap_or(&chosen_paths[0]).clone())
            };
            if !self.chosen_but_gone.is_empty() {
                let gone_count = std::mem::take(&mut self.chosen_but_gone).len();
                // Says both at once (a part is left, and it is out of sight), so that one repeat is enough.
                let scroll_to = path_to_scroll_to();
                return ActionDecision::PartOfChoiceLeft {
                    left_count: chosen_paths.len(),
                    chosen_count: chosen_paths.len() + gone_count,
                    scroll_to,
                };
            }
            if let ([only_chosen_path], Some(focused_path)) =
                (&chosen_paths[..], focused_path.filter(|focused_path| *focused_path != chosen_paths[0]))
            {
                return ActionDecision::FocusElsewhere {
                    chosen_path: only_chosen_path.clone(),
                    focused_path: focused_path.to_path_buf(),
                };
            }
            if let Some(path) = path_to_scroll_to() {
                return ActionDecision::ScrollTo { path, picture_count: chosen_paths.len() };
            }
            return ActionDecision::ActOn(chosen_paths);
        }
        match focused_path {
            Some(path)
                if self.chosen_but_gone.is_empty()
                    && self.original_focus.is_none()
                    && !is_tile_focused
                    && self.focus() == Some(path) =>
            {
                let path = path.to_path_buf();
                if paths_in_sight.contains(&path) {
                    ActionDecision::ActOn(vec![path])
                } else {
                    ActionDecision::ScrollTo { path, picture_count: 1 }
                }
            }
            _ => ActionDecision::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid without GTK: its list, the choice and the focus. Names in capitals are folders.
    #[derive(Default)]
    struct TestGrid {
        focus_and_choice: FocusAndChoice,
        listed_paths: Vec<PathBuf>,
        chosen_paths: Vec<PathBuf>,
        focused_path: Option<PathBuf>,
        out_of_sight: Vec<PathBuf>,
    }

    fn to_paths(names: &str) -> Vec<PathBuf> {
        names.split_whitespace().map(PathBuf::from).collect()
    }

    fn is_tile(path: &Path) -> bool {
        path.to_string_lossy().chars().all(char::is_uppercase)
    }

    fn to_listed_items(paths: &[PathBuf]) -> Vec<ListedItem<'_>> {
        paths.iter().map(|path| ListedItem { path, is_tile: is_tile(path) }).collect()
    }

    impl TestGrid {
        fn with_items(names: &str) -> TestGrid {
            let mut grid = TestGrid::default();
            grid.change_list(names);
            grid
        }

        /// The user clicks a picture, or moves to it with an arrow key: it alone is chosen, with the focus.
        fn choose_only(&mut self, name: &str) {
            self.choose(name, name);
        }

        /// The user chooses `names`, with the focus on `focused_name`.
        fn choose(&mut self, names: &str, focused_name: &str) {
            self.chosen_paths = to_paths(names);
            let only_chosen_path = Some(&self.chosen_paths)
                .filter(|chosen_paths| chosen_paths.len() == 1)
                .map(|chosen_paths| chosen_paths[0].as_path());
            self.focus_and_choice.user_chose(only_chosen_path, Some(Path::new(focused_name)));
            self.focused_path = self.focus_and_choice.focus().map(Path::to_path_buf);
        }

        /// The user moves the focus alone, with Ctrl and an arrow.
        fn move_focus_to(&mut self, name: &str) {
            self.focused_path = Some(name.into());
            self.focus_and_choice.user_focused(Path::new(name), !self.chosen_paths.is_empty());
        }

        fn change_list(&mut self, names: &str) {
            let new_paths = to_paths(names);
            let was_focus_elsewhere =
                self.chosen_paths.len() == 1 && self.focused_path.as_ref() != self.chosen_paths.first();
            let choice = self.focus_and_choice.update_for_new_list(
                &to_listed_items(&self.listed_paths),
                std::mem::take(&mut self.chosen_paths),
                &to_listed_items(&new_paths),
            );
            self.chosen_paths =
                new_paths.iter().filter(|path| choice.paths.contains(*path)).cloned().collect();
            assert_eq!(self.chosen_paths.len(), choice.paths.len(), "only what the list has is chosen");
            self.listed_paths = new_paths;
            self.focused_path = self
                .focus_and_choice
                .focus()
                .filter(|focused_path| self.listed_paths.iter().any(|path| path == focused_path))
                .map(Path::to_path_buf);
            assert!(self.focused_path.is_some() || self.listed_paths.is_empty(), "the focus is somewhere");
            if let ([only_chosen_path], false) = (&self.chosen_paths[..], was_focus_elsewhere) {
                assert_eq!(
                    Some(only_chosen_path),
                    self.focused_path.as_ref(),
                    "a single choice has the focus"
                );
            }
        }

        fn go_to_view(&mut self, names: &str) {
            self.focus_and_choice.user_left_view();
            self.chosen_paths.clear();
            self.change_list(names);
        }

        fn delete(&mut self, deleted_names: &str, names_left: &str) {
            self.focus_and_choice.user_deleted(&to_paths(deleted_names));
            self.change_list(names_left);
        }

        /// The choice and the focus.
        fn state(&self) -> (String, String) {
            let chosen_names: Vec<_> = self.chosen_paths.iter().map(|path| path.to_string_lossy()).collect();
            (
                chosen_names.join(" "),
                self.focused_path.as_ref().map(|path| path.display().to_string()).unwrap_or_default(),
            )
        }

        #[track_caller]
        fn assert_state(&self, chosen_names: &str, focused_name: &str) {
            assert_eq!(self.state(), (chosen_names.into(), focused_name.into()));
        }

        fn decide_action(&mut self) -> ActionDecision {
            let is_in_sight = |path: &&PathBuf| !self.out_of_sight.contains(path);
            let paths_in_sight = self.listed_paths.iter().filter(is_in_sight).cloned().collect();
            self.focus_and_choice.decide_action(GridState {
                chosen_paths: self.chosen_paths.clone(),
                focused_path: self.focused_path.as_deref(),
                is_tile_focused: self.focused_path.as_deref().is_some_and(is_tile),
                paths_in_sight: &paths_in_sight,
            })
        }
    }

    fn act_on(names: &str) -> ActionDecision {
        ActionDecision::ActOn(to_paths(names))
    }

    #[test]
    fn a_new_file_or_order_doesnt_change_what_an_action_is_for() {
        let mut grid = TestGrid::with_items("a b c d");
        grid.move_focus_to("b");
        grid.change_list("new a b c d");
        grid.assert_state("", "b");
        assert_eq!(grid.decide_action(), act_on("b"));
        grid.choose("b c d", "d");
        grid.change_list("newer new a b c d");
        assert_eq!(grid.decide_action(), act_on("b c d"));
        grid.change_list("d c b a new newer");
        grid.assert_state("d c b", "d");
        assert_eq!(grid.decide_action(), act_on("d c b"));
    }

    #[test]
    fn another_view_has_nothing_chosen_and_its_first_picture_focused() {
        let mut grid = TestGrid::with_items("a b c d");
        grid.choose("b c", "c");
        grid.change_list("a c d");
        grid.go_to_view("d c b a");
        grid.assert_state("", "d");
        assert_eq!(grid.decide_action(), act_on("d"));
        // Back again: what was chosen there isn't any more.
        grid.go_to_view("a b c d");
        grid.assert_state("", "a");
        // An empty place, and the first pictures that come into it.
        grid.go_to_view("");
        assert_eq!(grid.decide_action(), ActionDecision::Nothing);
        grid.change_list("x y");
        assert_eq!(grid.decide_action(), act_on("x"));
    }

    /// A picture leaves the list: it got a lower rating while "3 stars and up" shows, or its file is gone.
    #[test]
    fn the_next_picture_gets_the_focus_but_no_action() {
        for is_chosen in [false, true] {
            let mut grid = TestGrid::with_items("a b c");
            if is_chosen {
                grid.choose_only("b")
            } else {
                grid.move_focus_to("b")
            }
            grid.change_list("a c");
            grid.assert_state("", "c");
            assert_eq!(grid.decide_action(), ActionDecision::Nothing);
            // Not by asking once more, nor by another change.
            assert_eq!(grid.decide_action(), ActionDecision::Nothing);
            grid.change_list("new a c");
            assert_eq!(grid.decide_action(), ActionDecision::Nothing);
            grid.change_list("new a");
            grid.assert_state("", "a");
            assert_eq!(grid.decide_action(), ActionDecision::Nothing);
            // Coming back to the same picture isn't a move (a dialog closed), choosing it is.
            grid.move_focus_to("a");
            assert_eq!(grid.decide_action(), ActionDecision::Nothing);
            grid.choose_only("a");
            assert_eq!(grid.decide_action(), act_on("a"));
        }
        // All of them gone, and others in their place.
        let mut grid = TestGrid::with_items("a");
        grid.change_list("");
        grid.change_list("x y");
        grid.assert_state("", "x");
        assert_eq!(grid.decide_action(), ActionDecision::Nothing);
    }

    #[test]
    fn a_picture_that_comes_back_is_chosen_again() {
        let mut grid = TestGrid::with_items("a b c d");
        grid.choose("b c", "b");
        grid.change_list("a d");
        assert_eq!(grid.decide_action(), ActionDecision::Nothing);
        grid.change_list("a b c d");
        grid.assert_state("b c", "b");
        assert_eq!(grid.decide_action(), act_on("b c"));
        // Not once the user has gone on.
        grid.change_list("a d");
        grid.choose_only("a");
        grid.change_list("a b c d");
        grid.assert_state("a", "a");
        // With the focus only.
        grid.choose("", "b");
        grid.change_list("a c d");
        grid.change_list("a b c d");
        grid.assert_state("", "b");
        assert_eq!(grid.decide_action(), act_on("b"));
    }

    #[test]
    fn a_part_of_the_choice_is_told_first() {
        let mut grid = TestGrid::with_items("a b c d");
        grid.choose("b c d", "b");
        grid.change_list("a c d");
        grid.assert_state("c d", "c");
        grid.change_list("a d");
        grid.assert_state("d", "d");
        assert_eq!(
            grid.decide_action(),
            ActionDecision::PartOfChoiceLeft { left_count: 1, chosen_count: 3, scroll_to: None }
        );
        assert_eq!(grid.decide_action(), act_on("d"));
        // A new choice is a whole one.
        grid.choose("a d", "a");
        grid.change_list("a");
        grid.choose_only("a");
        assert_eq!(grid.decide_action(), act_on("a"));
    }

    #[test]
    fn a_part_out_of_sight_is_told_once() {
        let mut grid = TestGrid::with_items("a b c d");
        grid.choose("a b c", "b");
        grid.change_list("b c d");
        grid.out_of_sight = to_paths("b c");
        let scroll_to = Some("b".into());
        assert_eq!(
            grid.decide_action(),
            ActionDecision::PartOfChoiceLeft { left_count: 2, chosen_count: 3, scroll_to }
        );
        // It was scrolled to.
        grid.out_of_sight.clear();
        assert_eq!(grid.decide_action(), act_on("b c"));
    }

    /// The user went on before the list came without the pictures deleted: they stay where they are.
    #[test]
    fn after_a_delete_the_next_isnt_chosen_if_the_user_has_moved() {
        let mut grid = TestGrid::with_items("a b c d e");
        grid.choose_only("b");
        grid.focus_and_choice.user_deleted(&to_paths("b"));
        grid.move_focus_to("e");
        grid.change_list("a c d e");
        grid.assert_state("", "e");
    }

    #[test]
    fn many_pictures_take_no_time() {
        let numbered_paths = |range: std::ops::Range<usize>| -> Vec<PathBuf> {
            range.map(|i| format!("/pictures/of/somewhere/p{i:05}.jpg").into()).collect()
        };
        let (all_paths, gone_paths, paths_left) =
            (numbered_paths(0..40_000), numbered_paths(0..20_000), numbered_paths(20_000..40_000));
        let mut focus_and_choice = FocusAndChoice::default();
        focus_and_choice.user_chose(None, Some(&all_paths[30_000]));
        focus_and_choice.user_deleted(&gone_paths);
        let start = std::time::Instant::now();
        focus_and_choice.update_for_new_list(
            &to_listed_items(&all_paths),
            gone_paths,
            &to_listed_items(&paths_left),
        );
        // (It takes a twentieth of this. It would take minutes if each picture were looked for among all
        // the others.)
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    #[test]
    fn a_picture_out_of_sight_is_scrolled_to_first() {
        let mut grid = TestGrid::with_items("a b c d");
        grid.move_focus_to("b");
        grid.out_of_sight = to_paths("b c");
        assert_eq!(grid.decide_action(), ActionDecision::ScrollTo { path: "b".into(), picture_count: 1 });
        grid.choose("b c", "c");
        assert_eq!(grid.decide_action(), ActionDecision::ScrollTo { path: "c".into(), picture_count: 2 });
        // One of those chosen can be seen.
        grid.choose("a b", "b");
        assert_eq!(grid.decide_action(), act_on("a b"));
    }

    #[test]
    fn a_renamed_picture_is_the_same_one() {
        let mut grid = TestGrid::with_items("a b c");
        grid.choose("a b", "b");
        // Renamed twice before the list is made again.
        grid.focus_and_choice.files_renamed(&[("a".into(), "b".into()), ("b".into(), "x".into())]);
        grid.focus_and_choice.files_renamed(&[("x".into(), "y".into())]);
        grid.change_list("b c y");
        grid.assert_state("b y", "y");
        assert_eq!(grid.decide_action(), act_on("b y"));
        // Undone: it isn't brought back, it was there.
        grid.choose_only("c");
        grid.focus_and_choice.files_renamed(&[("y".into(), "b2".into())]);
        grid.focus_and_choice.undo_restored(&to_paths("b2"), false);
        grid.change_list("b b2 c");
        grid.assert_state("c", "c");
    }

    #[test]
    fn a_folder_isnt_acted_on() {
        let mut grid = TestGrid::with_items("A a b");
        grid.assert_state("", "A");
        assert_eq!(grid.decide_action(), ActionDecision::Nothing);
    }

    #[test]
    fn the_focus_apart_from_the_choice_stops_an_action() {
        let mut grid = TestGrid::with_items("a b c");
        grid.choose_only("a");
        grid.move_focus_to("c");
        let focus_elsewhere =
            || ActionDecision::FocusElsewhere { chosen_path: "a".into(), focused_path: "c".into() };
        assert_eq!(grid.decide_action(), focus_elsewhere());
        assert_eq!(grid.decide_action(), focus_elsewhere());
        // On the way to choosing it too: a new file doesn't take the focus back.
        grid.change_list("a b c d");
        grid.assert_state("a", "c");
        grid.choose("a c", "c");
        assert_eq!(grid.decide_action(), act_on("a c"));
        // One of them taken out of the choice: the other has the focus.
        grid.choose("a", "c");
        grid.assert_state("a", "a");
        assert_eq!(grid.decide_action(), act_on("a"));
    }

    #[test]
    fn after_delete_the_next_picture_is_chosen() {
        let mut grid = TestGrid::with_items("A a b c d e");
        grid.choose_only("b");
        grid.delete("b", "A a c d e");
        grid.assert_state("c", "c");
        assert_eq!(grid.decide_action(), act_on("c"));
        // It follows its picture, not its place.
        grid.change_list("A new a c d e");
        assert_eq!(grid.decide_action(), act_on("c"));
        // Several at once: the one after that with the focus.
        grid.choose("a c", "a");
        grid.delete("a c", "A new d e");
        grid.assert_state("d", "d");
        // The last: the one before.
        grid.choose_only("e");
        grid.delete("e", "A new d");
        grid.assert_state("d", "d");
        // With the focus only.
        grid.choose("", "new");
        grid.delete("new", "A d");
        grid.assert_state("d", "d");
        // The only picture: a folder can't be chosen.
        grid.delete("d", "A");
        grid.assert_state("", "A");
        assert_eq!(grid.decide_action(), ActionDecision::Nothing);
        grid.delete("A", "");
        grid.assert_state("", "");
    }

    #[test]
    fn after_delete_the_next_is_chosen_also_if_the_list_changed_first() {
        let mut grid = TestGrid::with_items("a b c");
        grid.choose_only("b");
        grid.change_list("a c");
        grid.assert_state("", "c");
        grid.delete("b", "a c");
        grid.assert_state("c", "c");
        // The user has gone on meanwhile, or chosen: that stays.
        for is_chosen in [false, true] {
            let mut grid = TestGrid::with_items("a b c d");
            grid.choose_only("b");
            if is_chosen {
                grid.choose_only("d")
            } else {
                grid.choose("", "d")
            }
            grid.delete("b", "a c d");
            grid.assert_state(if is_chosen { "d" } else { "" }, "d");
        }
    }

    /// Delete, Right, Delete, Undo, Undo: the choice and the focus were on two pictures.
    #[test]
    fn undo_gives_the_choice_and_the_focus_back() {
        let mut grid = TestGrid::with_items("a b c d");
        grid.choose_only("b");
        grid.delete("b", "a c d");
        grid.choose_only("d");
        grid.delete("d", "a c");
        grid.assert_state("c", "c");
        grid.focus_and_choice.undo_restored(&to_paths("d"), true);
        grid.change_list("a c d");
        grid.assert_state("d", "d");
        grid.focus_and_choice.undo_restored(&to_paths("b"), true);
        grid.change_list("a b c d");
        grid.assert_state("b", "b");
        assert_eq!(grid.decide_action(), act_on("b"));
        // The scanner was first.
        grid.delete("b", "a c d");
        grid.change_list("a b c d");
        grid.focus_and_choice.undo_restored(&to_paths("b"), true);
        grid.change_list("a b c d");
        grid.assert_state("b", "b");
        // Several.
        grid.choose("b d", "d");
        grid.delete("b d", "a c");
        grid.focus_and_choice.undo_restored(&to_paths("d b"), true);
        grid.change_list("a b c d");
        grid.assert_state("b d", "b");
        // Rated out of the place shown, and the next one chosen.
        grid.choose_only("b");
        grid.change_list("a c d");
        grid.choose_only("c");
        grid.focus_and_choice.undo_restored(&to_paths("b"), false);
        grid.change_list("a b c d");
        grid.assert_state("b", "b");
        // It never went, or isn't here: what is chosen stays.
        grid.choose_only("c");
        for restored_name in ["a", "elsewhere"] {
            grid.focus_and_choice.undo_restored(&to_paths(restored_name), false);
            grid.change_list("a b c d");
            grid.assert_state("c", "c");
        }
    }

    /// Any change after any other: a single choice and the focus are the same picture, and an
    /// action is only for what is chosen or has the focus.
    #[test]
    fn choice_and_focus_stay_together_whatever_happens() {
        let mut random_state = 7u64;
        let mut random_below = |limit: usize| {
            random_state = random_state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (random_state >> 33) as usize % limit
        };
        let all_paths = to_paths("a b c d e f g");
        for _ in 0..3000 {
            let mut grid = TestGrid::with_items("a b c d e f g");
            for _ in 0..12 {
                let pick_name = |index: usize| {
                    grid.listed_paths
                        .get(index % grid.listed_paths.len().max(1))
                        .map(|path| path.display().to_string())
                };
                let (first_name, second_name) = (pick_name(random_below(7)), pick_name(random_below(7)));
                let new_names: Vec<String> = all_paths
                    .iter()
                    .filter(|_| random_below(4) > 0)
                    .map(|path| path.display().to_string())
                    .collect();
                let unchosen_names: Vec<String> = grid
                    .listed_paths
                    .iter()
                    .filter(|path| !grid.chosen_paths.contains(path))
                    .map(|path| path.display().to_string())
                    .collect();
                match (random_below(7), first_name, second_name) {
                    (0, Some(first_name), _) => grid.choose_only(&first_name),
                    (1, Some(first_name), Some(second_name)) if first_name != second_name => {
                        grid.choose(&format!("{first_name} {second_name}"), &second_name)
                    }
                    (2, Some(first_name), _) => grid.choose("", &first_name),
                    (3, ..) => {
                        let chosen_names: Vec<_> =
                            grid.chosen_paths.iter().map(|path| path.display().to_string()).collect();
                        grid.delete(&chosen_names.join(" "), &unchosen_names.join(" "));
                    }
                    (4, ..) => {
                        grid.focus_and_choice.undo_restored(&all_paths, random_below(2) == 0);
                        grid.change_list("a b c d e f g");
                    }
                    (5, ..) => grid.go_to_view(&new_names.join(" ")),
                    _ => grid.change_list(&new_names.join(" ")),
                }
                // (`change_list` checks the rest.)
                match grid.decide_action() {
                    ActionDecision::ActOn(paths) if grid.chosen_paths.is_empty() => {
                        assert_eq!(Some(&paths[0]), grid.focused_path.as_ref())
                    }
                    ActionDecision::ActOn(paths) => assert_eq!(paths, grid.chosen_paths),
                    ActionDecision::FocusElsewhere { .. } => panic!("apart: {:?}", grid.state()),
                    _ => {}
                }
            }
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum TestEvent {
        ChooseOnly(&'static str),
        ChooseBoth,
        MoveFocusTo(&'static str),
        ChangeList(&'static str),
        DeleteChosen,
        UndoBringsBack { from_trash: bool },
        Act,
    }

    /// Every order of choosing, deleting, undoing and losing pictures in a list of three. An action is only for
    /// a picture that the user chose or moved to, that came after one the user deleted, or that Undo brought
    /// back; never for one that got the focus because another left the list.
    #[test]
    fn no_way_leads_to_an_action_for_another_picture() {
        use TestEvent::*;
        let mut events = vec![ChooseBoth, DeleteChosen, Act];
        events.extend(["a", "b", "c"].map(ChooseOnly));
        events.extend(["a", "b", "c"].map(MoveFocusTo));
        events.extend(["", "a", "b", "c", "a b", "a c", "b c", "a b c", "c b a"].map(ChangeList));
        events.extend([true, false].map(|from_trash| UndoBringsBack { from_trash }));
        let run_events = |sequence: &[TestEvent]| {
            let mut grid = TestGrid::with_items("a b c");
            // The first picture of a place is what the user sees chosen by coming there.
            let mut intended_paths: HashSet<PathBuf> = to_paths("a").into_iter().collect();
            let mut last_action = None;
            for event in sequence {
                last_action = None;
                let is_listed = |grid: &TestGrid, name: &str| {
                    grid.listed_paths.iter().any(|path| path == Path::new(name))
                };
                match *event {
                    ChooseOnly(name) if is_listed(&grid, name) => {
                        grid.choose_only(name);
                        intended_paths = to_paths(name).into_iter().collect();
                    }
                    ChooseBoth if grid.listed_paths.len() > 1 => {
                        let both_paths = grid.listed_paths[..2].to_vec();
                        grid.choose(
                            &format!("{} {}", both_paths[0].display(), both_paths[1].display()),
                            &both_paths[1].to_string_lossy(),
                        );
                        intended_paths = both_paths.into_iter().collect();
                    }
                    MoveFocusTo(name) if is_listed(&grid, name) => {
                        grid.move_focus_to(name);
                        intended_paths.insert(name.into());
                    }
                    ChangeList(names) => grid.change_list(names),
                    DeleteChosen if !grid.chosen_paths.is_empty() => {
                        let deleted_paths = grid.chosen_paths.clone();
                        let paths_left: Vec<_> = grid
                            .listed_paths
                            .iter()
                            .filter(|path| !deleted_paths.contains(path))
                            .cloned()
                            .collect();
                        let join_names = |paths: &[PathBuf]| {
                            paths.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(" ")
                        };
                        grid.delete(&join_names(&deleted_paths), &join_names(&paths_left));
                        // The next one is chosen, for the user to see.
                        intended_paths.extend(grid.chosen_paths.iter().cloned());
                    }
                    UndoBringsBack { from_trash } => {
                        grid.focus_and_choice.undo_restored(&to_paths("a b"), from_trash);
                        grid.change_list("a b c");
                        intended_paths.extend(grid.chosen_paths.iter().cloned());
                    }
                    Act => {
                        let decision = grid.decide_action();
                        if let ActionDecision::ActOn(paths) = &decision {
                            assert!(
                                paths.iter().all(|path| intended_paths.contains(path)),
                                "{sequence:?}: {paths:?}"
                            );
                        }
                        last_action = Some(format!("{decision:?}"));
                    }
                    _ => {}
                }
            }
            let sorted = |paths: &mut dyn Iterator<Item = &PathBuf>| {
                let mut sorted_paths: Vec<PathBuf> = paths.cloned().collect();
                sorted_paths.sort();
                sorted_paths
            };
            let focus_and_choice = &grid.focus_and_choice;
            assert!(
                focus_and_choice.renames.is_empty() && focus_and_choice.restored.is_none(),
                "{sequence:?}: used by the list"
            );
            let rule_state = (
                sorted(&mut focus_and_choice.chosen_but_gone.iter()),
                focus_and_choice.focus.clone(),
                focus_and_choice.original_focus.clone(),
            );
            let shown_state =
                (grid.listed_paths.clone(), grid.chosen_paths.clone(), grid.focused_path.clone());
            (
                rule_state,
                sorted(&mut focus_and_choice.deleted_by_user.iter()),
                shown_state,
                sorted(&mut intended_paths.iter()),
                last_action,
            )
        };
        let reached_states = crate::testutil::explore_states(&events, run_events);
        eprintln!("{} states", reached_states.len());
    }
}
