// ────────────────────────────────────────────────────────────────────────
// crates/alp-screen/src/updatecheck.rs
// ────────────────────────────────────────────────────────────────────────

use std::time::{Duration, Instant};

/// How the updater should act now.
#[derive(Debug, PartialEq, Eq)]
pub enum NextAction {
    /// Perform a check immediately.
    CheckNow,
    /// Wait until the supplied instant before checking again.
    WaitUntil(Instant),
    /// Auto‑check is disabled by the user.
    Disabled,
}

/// Minimal state that the scheduler needs.
///
/// * `last_success` – the instant of the last **successful** check, if any.
/// * `backoff_until` – a deadline that the scheduler must respect before trying again
///   after a failure. `None` means “no back‑off in effect”.
#[derive(Debug, Clone, Copy, Default)]
pub struct LastCheck {
    pub last_success: Option<Instant>,
    pub backoff_until: Option<Instant>,
}

/// Pure scheduler.
///
/// * `now` – current instant.
/// * `last` – state from the previous run.
/// * `network_up` – whether a network connection is available.
/// * `user_setting` – whether the user has enabled automatic checks.
///
/// Returns a `NextAction` describing what the updater should do *right now*.
pub fn schedule(now: Instant, last: LastCheck, network_up: bool, user_setting: bool) -> NextAction {
    // 1. User disabled auto‑checks → nothing to do.
    if !user_setting {
        return NextAction::Disabled;
    }

    // 2. No network → wait a short period before retrying.
    if !network_up {
        // 5 minutes is a reasonable “retry‑after‑network” interval.
        return NextAction::WaitUntil(now + Duration::from_secs(5 * 60));
    }

    // 3. Back‑off in effect → honour it.
    if let Some(deadline) = last.backoff_until
        && now < deadline
    {
        return NextAction::WaitUntil(deadline);
    }

    // 4. Determine when the next normal check is due.
    const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60); // 1 h

    match last.last_success {
        None => NextAction::CheckNow, // never checked successfully before
        Some(success) => {
            let next_due = success + CHECK_INTERVAL;
            if now >= next_due {
                NextAction::CheckNow
            } else {
                NextAction::WaitUntil(next_due)
            }
        }
    }
}

/// Compute a new back‑off deadline after a failure.
///
/// * `now` – instant of the failure.
/// * `attempt` – how many consecutive failures have occurred (0‑based).
///
/// Returns the instant the scheduler should wait until before retrying.
///
/// The back‑off strategy is exponential with a base of 5 minutes,
/// capped at 1 hour.  This keeps the retry cadence reasonable while
/// still giving the network a chance to recover.
pub fn backoff(now: Instant, attempt: u32) -> Instant {
    const BASE: Duration = Duration::from_secs(5 * 60); // 5 min
    const MAX: Duration = Duration::from_secs(60 * 60); // 1 h

    // 2^attempt; past the fourth it is over the hour anyway.
    let exp = 1u32 << attempt.min(4);
    let dur = BASE * exp;
    now + dur.min(MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn many_failures_wait_an_hour() {
        let now = Instant::now();
        for n in [4, 31, 32, u32::MAX] {
            assert_eq!(backoff(now, n), now + Duration::from_secs(3600), "{n}");
        }
    }

    #[test]
    fn user_setting_disabled() {
        let now = Instant::now();
        let last = LastCheck::default();
        let act = schedule(now, last, true, false);
        assert_eq!(act, NextAction::Disabled);
    }

    #[test]
    fn network_down_wait() {
        let now = Instant::now();
        let last = LastCheck::default();
        let act = schedule(now, last, false, true);
        match act {
            NextAction::WaitUntil(deadline) => {
                assert!(deadline > now);
                assert!(deadline <= now + Duration::from_secs(5 * 60));
            }
            _ => panic!("expected WaitUntil"),
        }
    }

    #[test]
    fn never_checked_check_now() {
        let now = Instant::now();
        let last = LastCheck::default(); // last_success == None
        let act = schedule(now, last, true, true);
        assert_eq!(act, NextAction::CheckNow);
    }

    #[test]
    fn check_due_wait() {
        let now = Instant::now();
        let last_success = now - Duration::from_secs(30 * 60); // 30 min ago
        let last = LastCheck {
            last_success: Some(last_success),
            backoff_until: None,
        };
        let act = schedule(now, last, true, true);
        match act {
            NextAction::WaitUntil(deadline) => {
                assert_eq!(deadline, last_success + Duration::from_secs(60 * 60));
            }
            _ => panic!("expected WaitUntil"),
        }
    }

    #[test]
    fn check_due_now() {
        let now = Instant::now();
        let last_success = now - Duration::from_secs(61 * 60); // 61 min ago
        let last = LastCheck {
            last_success: Some(last_success),
            backoff_until: None,
        };
        let act = schedule(now, last, true, true);
        assert_eq!(act, NextAction::CheckNow);
    }

    #[test]
    fn backoff_wait() {
        let now = Instant::now();
        let backoff_until = now + Duration::from_secs(10 * 60); // 10 min in future
        let last = LastCheck {
            last_success: Some(now - Duration::from_secs(70 * 60)),
            backoff_until: Some(backoff_until),
        };
        let act = schedule(now, last, true, true);
        match act {
            NextAction::WaitUntil(deadline) => {
                assert_eq!(deadline, backoff_until);
            }
            _ => panic!("expected WaitUntil due to back‑off"),
        }
    }

    #[test]
    fn backoff_computation() {
        let now = Instant::now();

        // first failure → 5 min
        assert_eq!(backoff(now, 0), now + Duration::from_secs(5 * 60));

        // second failure → 10 min
        assert_eq!(backoff(now, 1), now + Duration::from_secs(10 * 60));

        // third failure → 20 min
        assert_eq!(backoff(now, 2), now + Duration::from_secs(20 * 60));

        // large attempt → capped at 1 h
        assert_eq!(backoff(now, 10), now + Duration::from_secs(60 * 60));
    }
}
