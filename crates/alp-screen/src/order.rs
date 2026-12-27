// SPDX-License-Identifier: AGPL-3.0-or-later
//! Which state answers are still true (review 2026-12-25, R15 and R26). The
//! state is asked for by many threads, so answers can arrive out of order:
//! one asked for before the sign-in brought the lock page back after it, and
//! one from before a new format said "ready" for the disk being erased.
//!
//! An answer counts when it was begun after the last thing the screen
//! changed and after the last answer that counted.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Older answers count again this long after a change: a computer that
/// answers slower than the person presses must still show something.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Order(Mutex<Seen>);

#[derive(Default)]
struct Seen {
    changed: Option<Instant>,
    newest: Option<Instant>,
}

impl Order {
    fn lock(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// alpd has just answered a request to change something: answers begun
    /// before now do not know of it.
    pub fn changed(&self, now: Instant) {
        self.lock().changed = Some(now);
    }

    /// Whether an answer begun at `begun` is to be shown; `stale` is the age
    /// alpd gives for a copy it could not renew.
    pub fn accept(&self, begun: Instant, stale: Duration, now: Instant) -> bool {
        let mut s = self.lock();
        let known = begun.checked_sub(stale).unwrap_or(begun);
        let before = |t: Option<Instant>, at: Instant| t.is_some_and(|t| at < t);
        // Asked for earlier than the one on the screen: never.
        if before(s.newest, begun) {
            return false;
        }
        if before(s.changed, known) && s.changed.is_some_and(|t| now - t < PATIENCE) {
            return false;
        }
        s.newest = Some(begun);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Duration = Duration::ZERO;

    #[test]
    fn an_answer_from_before_a_change_is_not_shown() {
        let (o, t) = (Order::default(), Instant::now());
        let s = |n: u64| t + Duration::from_secs(n);
        assert!(o.accept(s(1), NONE, s(1)));
        // Signed in at 3; a question from 2 comes back at 4.
        o.changed(s(3));
        assert!(!o.accept(s(2), NONE, s(4)));
        assert!(o.accept(s(4), NONE, s(4)));
        // A copy alpd made before the change is as old as one asked for then.
        o.changed(s(6));
        assert!(!o.accept(s(7), Duration::from_secs(3), s(8)));
        assert!(o.accept(s(8), Duration::from_secs(1), s(8)));
    }

    #[test]
    fn answers_never_go_back_in_time() {
        let (o, t) = (Order::default(), Instant::now());
        let s = |n: u64| t + Duration::from_secs(n);
        assert!(o.accept(s(5), NONE, s(5)));
        assert!(!o.accept(s(4), NONE, s(60)));
        assert!(o.accept(s(5), NONE, s(5)));
    }

    #[test]
    fn a_slow_computer_still_shows_something() {
        let (o, t) = (Order::default(), Instant::now());
        let s = |n: u64| t + Duration::from_secs(n);
        o.changed(s(3));
        assert!(!o.accept(s(1), NONE, s(12)));
        assert!(o.accept(s(1), NONE, s(13)));
    }
}
