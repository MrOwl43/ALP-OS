// SPDX-License-Identifier: AGPL-3.0-or-later
// ────────────────────────────────────────────────────────────────────────
// src/updatecheck.rs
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
///   after a failure.  `None` means “no back‑off in effect”.
#[derive(Debug, Clone, Copy)]
pub struct LastCheck {
    pub last_success: Option<Instant>,
    pub backoff_until: Option<Instant>,
}

impl Default for LastCheck {
    fn default() -> Self {
        Self {
            last_success: None,
            backoff_until: None,
        }
    }
}

/// Pure scheduler.
///
/// * `now` – current instant.
/// * `last` – state from the previous run.
/// * `network_up` – whether a network connection is available.
/// * `user_setting` – whether the user has enabled automatic checks.
///
/// Returns a `NextAction` describing what the updater should do *right now*.
pub fn schedule(
    now: Instant,
    last: LastCheck,
    network_up: bool,
    user_setting: bool,
) -> NextAction {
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
    if let Some(deadline) = last.backoff_until {
        if now < deadline {
            return NextAction::WaitUntil(deadline);
        }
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

    let exp = 1u32 << attempt; // 2^attempt
    let dur = BASE * exp;
    now + dur.min(MAX)
}
