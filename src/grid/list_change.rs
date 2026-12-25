//! What changes in the grid's list, so that only that is given to GTK: what stays keeps its cell,
//! its choice, the focus and its place on screen.

use std::collections::HashSet;
use std::hash::Hash;
use std::ops::Range;

/// More places than this are given as one: each costs GTK some time.
const MOST_PLACES: usize = 16;

/// In place of `removed` items of the old list at `at`, the new list's `added`.
#[derive(Debug, PartialEq)]
pub(super) struct Replace {
    pub at: usize,
    pub removed: usize,
    pub added: Range<usize>,
}

/// The changes that make the list `old` into `new`, the last place first (so each `at` holds while
/// they are made in turn). No item is in a list twice.
pub(super) fn changes<T: Eq + Hash>(old: &[T], new: &[T]) -> Vec<Replace> {
    let (in_old, in_new): (HashSet<&T>, HashSet<&T>) = (old.iter().collect(), new.iter().collect());
    let is_same_order =
        old.iter().filter(|t| in_new.contains(t)).eq(new.iter().filter(|t| in_old.contains(t)));
    if !is_same_order {
        let before = old.iter().zip(new).take_while(|(o, n)| o == n).count();
        let after =
            old[before..].iter().rev().zip(new[before..].iter().rev()).take_while(|(o, n)| o == n).count();
        let removed = old.len() - before - after;
        return vec![Replace { at: before, removed, added: before..new.len() - after }];
    }
    let mut found = vec![];
    let (mut i, mut j) = (0, 0);
    loop {
        let (at, from) = (i, j);
        while i < old.len() && !in_new.contains(&old[i]) {
            i += 1;
        }
        while j < new.len() && !in_old.contains(&new[j]) {
            j += 1;
        }
        if (i, j) != (at, from) {
            found.push(Replace { at, removed: i - at, added: from..j });
        }
        if i == old.len() && j == new.len() {
            break;
        }
        (i, j) = (i + 1, j + 1);
    }
    if found.len() > MOST_PLACES {
        let (first, last) = (&found[0], &found[found.len() - 1]);
        let removed = last.at + last.removed - first.at;
        return vec![Replace { at: first.at, removed, added: first.added.start..last.added.end }];
    }
    found.reverse();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(old: &str, new: &str) -> Vec<Replace> {
        let (old, new): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
        let changes = changes(&old, &new);
        let mut list = old.clone();
        for c in &changes {
            list.splice(c.at..c.at + c.removed, new[c.added.clone()].iter().copied());
        }
        assert_eq!(list, new, "{old:?}: {changes:?}");
        changes
    }

    #[test]
    fn only_what_differs_changes() {
        assert_eq!(made("abc", "abc"), []);
        assert_eq!(made("abc", "xabc"), [Replace { at: 0, removed: 0, added: 0..1 }]);
        assert_eq!(made("abc", "ac"), [Replace { at: 1, removed: 1, added: 1..1 }]);
        assert_eq!(
            made("abcd", "xbcyd"),
            [Replace { at: 3, removed: 0, added: 3..4 }, Replace { at: 0, removed: 1, added: 0..1 }]
        );
        assert_eq!(made("", "ab").len(), 1);
        assert_eq!(made("ab", "").len(), 1);
        assert_eq!(made("ab", "xy").len(), 1);
    }

    #[test]
    fn another_order_or_many_places_are_one_change() {
        assert_eq!(made("abcde", "adcbe"), [Replace { at: 1, removed: 3, added: 1..4 }]);
        assert_eq!(made("abcde", "xedcba").len(), 1);
        let old: String = ('a'..='z').chain('A'..='Z').collect();
        let new: String = old.chars().step_by(2).collect();
        assert_eq!(made(&old, &new), [Replace { at: 1, removed: 51, added: 1..26 }]);
    }
}
