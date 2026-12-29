//! Finds what differs between the grid's old list and its new one, so that GTK is told of nothing else. A
//! picture that stays then keeps its cell, the choice, the focus and its position on the screen.

use std::collections::HashSet;
use std::hash::Hash;
use std::ops::Range;

/// If there are more changes than this, they are given as one: each costs GTK some time.
const MAX_CHANGES: usize = 16;

/// `removed_count` items of the old list, from `position` on, give way to the items `added_range` of the new
/// list.
#[derive(Debug, PartialEq)]
pub(super) struct ListChange {
    pub position: usize,
    pub removed_count: usize,
    pub added_range: Range<usize>,
}

/// The changes that make `old_list` into `new_list`. The one furthest down the list comes first, so that each
/// `position` is still right when they are made one after the other. No item may be in a list twice.
pub(super) fn changes_between<Item: Eq + Hash>(old_list: &[Item], new_list: &[Item]) -> Vec<ListChange> {
    let (old_item_set, new_item_set): (HashSet<&Item>, HashSet<&Item>) =
        (old_list.iter().collect(), new_list.iter().collect());
    let is_same_order = old_list
        .iter()
        .filter(|item| new_item_set.contains(item))
        .eq(new_list.iter().filter(|item| old_item_set.contains(item)));
    if !is_same_order {
        let same_start_count =
            old_list.iter().zip(new_list).take_while(|(old_item, new_item)| old_item == new_item).count();
        let same_end_count = old_list[same_start_count..]
            .iter()
            .rev()
            .zip(new_list[same_start_count..].iter().rev())
            .take_while(|(old_item, new_item)| old_item == new_item)
            .count();
        let removed_count = old_list.len() - same_start_count - same_end_count;
        return vec![ListChange {
            position: same_start_count,
            removed_count,
            added_range: same_start_count..new_list.len() - same_end_count,
        }];
    }
    let mut changes = vec![];
    let (mut old_index, mut new_index) = (0, 0);
    loop {
        let (old_start, new_start) = (old_index, new_index);
        while old_index < old_list.len() && !new_item_set.contains(&old_list[old_index]) {
            old_index += 1;
        }
        while new_index < new_list.len() && !old_item_set.contains(&new_list[new_index]) {
            new_index += 1;
        }
        if (old_index, new_index) != (old_start, new_start) {
            changes.push(ListChange {
                position: old_start,
                removed_count: old_index - old_start,
                added_range: new_start..new_index,
            });
        }
        if old_index == old_list.len() && new_index == new_list.len() {
            break;
        }
        (old_index, new_index) = (old_index + 1, new_index + 1);
    }
    if changes.len() > MAX_CHANGES {
        let (first_change, last_change) = (&changes[0], &changes[changes.len() - 1]);
        let removed_count = last_change.position + last_change.removed_count - first_change.position;
        return vec![ListChange {
            position: first_change.position,
            removed_count,
            added_range: first_change.added_range.start..last_change.added_range.end,
        }];
    }
    changes.reverse();
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The changes from one list to another, after checking that they give the new list. Each letter is an
    /// item.
    fn applied_changes(old_list: &str, new_list: &str) -> Vec<ListChange> {
        let (old_list, new_list): (Vec<char>, Vec<char>) =
            (old_list.chars().collect(), new_list.chars().collect());
        let changes = changes_between(&old_list, &new_list);
        let mut list = old_list.clone();
        for change in &changes {
            list.splice(
                change.position..change.position + change.removed_count,
                new_list[change.added_range.clone()].iter().copied(),
            );
        }
        assert_eq!(list, new_list, "{old_list:?}: {changes:?}");
        changes
    }

    #[test]
    fn only_what_differs_changes() {
        assert_eq!(applied_changes("abc", "abc"), []);
        assert_eq!(
            applied_changes("abc", "xabc"),
            [ListChange { position: 0, removed_count: 0, added_range: 0..1 }]
        );
        assert_eq!(
            applied_changes("abc", "ac"),
            [ListChange { position: 1, removed_count: 1, added_range: 1..1 }]
        );
        assert_eq!(
            applied_changes("abcd", "xbcyd"),
            [
                ListChange { position: 3, removed_count: 0, added_range: 3..4 },
                ListChange { position: 0, removed_count: 1, added_range: 0..1 }
            ]
        );
        assert_eq!(applied_changes("", "ab").len(), 1);
        assert_eq!(applied_changes("ab", "").len(), 1);
        assert_eq!(applied_changes("ab", "xy").len(), 1);
    }

    #[test]
    fn another_order_or_many_places_are_one_change() {
        assert_eq!(
            applied_changes("abcde", "adcbe"),
            [ListChange { position: 1, removed_count: 3, added_range: 1..4 }]
        );
        assert_eq!(applied_changes("abcde", "xedcba").len(), 1);
        let old_list: String = ('a'..='z').chain('A'..='Z').collect();
        let new_list: String = old_list.chars().step_by(2).collect();
        assert_eq!(
            applied_changes(&old_list, &new_list),
            [ListChange { position: 1, removed_count: 51, added_range: 1..26 }]
        );
    }
}
