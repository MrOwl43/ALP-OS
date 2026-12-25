// SPDX-License-Identifier: AGPL-3.0-or-later
//! A list of things that end by themselves (icons on the screen), kept
//! without its dead entries. Home builds its tiles again with every changed
//! number, and each old icon stayed in the list for good: after days the
//! screen searched hundreds of thousands (review 2026-12-25, R24).

/// Adds `e`. When the list would have to grow, the dead go first; so it is
/// never longer than about twice what is alive, and adding stays cheap.
pub fn push<E>(v: &mut Vec<E>, e: E, alive: impl Fn(&E) -> bool) {
    if v.len() == v.capacity() {
        v.retain(&alive);
        // Room for as many again before the next look.
        v.reserve(v.len().max(64));
    }
    v.push(e);
}

#[cfg(test)]
mod tests {
    use super::push;
    use std::rc::{Rc, Weak};

    #[test]
    fn the_dead_do_not_pile_up_and_the_living_stay() {
        let keep: Vec<Rc<usize>> = (0..100).map(Rc::new).collect();
        let mut list: Vec<Weak<usize>> = Vec::new();
        for k in &keep {
            push(&mut list, Rc::downgrade(k), |w| w.strong_count() > 0);
        }
        for n in 0..100_000 {
            let short = Rc::new(n);
            push(&mut list, Rc::downgrade(&short), |w| w.strong_count() > 0);
        }
        assert!(list.len() < 1000, "{}", list.len());
        assert_eq!(list.iter().filter(|w| w.strong_count() > 0).count(), 100);
    }
}
