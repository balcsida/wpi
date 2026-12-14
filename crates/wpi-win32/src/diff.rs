//! Which controls stay alive when a new frame arrives.
//!
//! A control stays when the key and the class of its leaf are the same in
//! the new tree: it keeps its window, its focus, its caret and its scroll
//! position, and only gets its new values. A control whose key is gone, or
//! whose class changed, is destroyed, and a new one is made for a new key.

use std::collections::HashMap;

use crate::plan::{Class, Leaf};

/// What happens to the controls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// For each wanted control, in order: the index of the old control that
    /// is kept, or `None` for a new one.
    pub keep: Vec<Option<usize>>,
    /// The old controls that go away.
    pub drop: Vec<usize>,
}

/// Matches wanted controls (key and class) with the old ones.
pub fn plan<K: AsRef<str>>(old: &[(K, Class)], wanted: &[(K, Class)]) -> Plan {
    let mut by_key: HashMap<&str, usize> = HashMap::new();
    for (index, (key, _)) in old.iter().enumerate() {
        by_key.entry(key.as_ref()).or_insert(index);
    }
    let mut taken = vec![false; old.len()];
    let keep = wanted
        .iter()
        .map(|(key, class)| {
            let index = *by_key.get(key.as_ref())?;
            (!taken[index] && old[index].1 == *class).then(|| {
                taken[index] = true;
                index
            })
        })
        .collect();
    let drop = taken
        .iter()
        .enumerate()
        .filter_map(|(index, taken)| (!taken).then_some(index))
        .collect();
    Plan { keep, drop }
}

/// The values of a control that it shows by itself, to compare with the new
/// leaf: when they are equal, the control is not touched.
pub fn same_text(old: &Leaf, new: &Leaf) -> bool {
    old.text() == new.text()
}

/// Whether the controls that are kept stand in the wanted order already, so
/// that the order of the keyboard needs no change. `kept` are the old
/// indexes, in the wanted order, with new controls as `None`.
pub fn in_order(kept: &[Option<usize>]) -> bool {
    let mut last = None;
    for index in kept {
        match index {
            None => return false,
            Some(index) => {
                if last.is_some_and(|last| last >= *index) {
                    return false;
                }
                last = Some(*index);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_the_same_key_and_class_stays() {
        let old = [
            ("a", Class::Label),
            ("b", Class::Edit),
            ("c", Class::Button),
        ];
        let wanted = [
            ("c", Class::Button),
            ("x", Class::Label),
            ("a", Class::Label),
            ("b", Class::Check),
        ];
        let plan = plan(&old, &wanted);
        assert_eq!(plan.keep, [Some(2), None, Some(0), None]);
        // "b" changed its class: the old one goes, a new one is made.
        assert_eq!(plan.drop, [1]);
    }

    #[test]
    fn a_bar_that_learns_its_end_is_made_again() {
        let old = [("bar", Class::Bar { marquee: true })];
        let wanted = [("bar", Class::Bar { marquee: false })];
        assert_eq!(plan(&old, &wanted).keep, [None]);
    }

    #[test]
    fn the_order_check_sees_a_move_and_a_new_control() {
        assert!(in_order(&[Some(0), Some(2), Some(5)]));
        assert!(in_order(&[]));
        assert!(!in_order(&[Some(2), Some(0)]));
        assert!(!in_order(&[Some(0), None]));
    }
}
