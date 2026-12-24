// SPDX-License-Identifier: AGPL-3.0-or-later
//! The damage check of the pool (`btrfs scrub`, spec block 4): reads every
//! block, compares it with its checksum and repairs it from the second copy
//! where there is one.
//!
//! On tens of terabytes it takes days, so it is never one run that has to
//! finish: it works only while the computer is idle, stops when it is not,
//! and goes on from where it stopped, also after a restart. This module
//! reads `btrfs scrub status` and decides; it starts nothing itself (the
//! unit `alp-pool-check@.service` does, so that a restart of alpd leaves it
//! alone and closing the archive ends it first).

use crate::pool::Run;

/// What the file system says about its last check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No check yet, or its notes are gone.
    Never,
    Running,
    /// Stopped before the end; `btrfs scrub resume` goes on from there.
    Stopped,
    Finished,
}

/// One reading of `btrfs scrub status --raw`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    /// Damaged places repaired from the other copy.
    pub repaired: u64,
    /// Damaged places without a good copy: those files are damaged.
    pub lost: u64,
    pub done_bytes: u64,
    pub total_bytes: u64,
    /// A disk's first block was old: the disk missed something. Every kernel
    /// so far (6.12 to 7.4: the end of `btrfs_scrub_dev`) then also calls a
    /// check that was stopped half way "finished".
    pub doubtful: bool,
}

impl Status {
    /// Not to be believed: read everything again, once (`again`: that was
    /// done). A disk that cannot be written to at all has its own errors.
    #[must_use]
    pub fn or_again(self, again: bool) -> Self {
        if self.phase == Phase::Finished && self.doubtful && !again {
            return Self {
                phase: Phase::Never,
                ..self
            };
        }
        self
    }

    /// 0 to 100, for the screen.
    pub fn percent(&self) -> u8 {
        if self.phase == Phase::Finished {
            return 100;
        }
        if self.total_bytes == 0 {
            return 0;
        }
        let p = u128::from(self.done_bytes) * 100 / u128::from(self.total_bytes);
        // Files added since the start can make more than the total.
        u8::try_from(p.min(99)).unwrap_or(99)
    }
}

/// `None`: not the output of `btrfs scrub status`, so nothing is known and
/// nothing is decided from it.
pub fn parse(text: &str) -> Option<Status> {
    let mut s = Status {
        phase: Phase::Never,
        repaired: 0,
        lost: 0,
        done_bytes: 0,
        total_bytes: 0,
        doubtful: false,
    };
    let mut known = false;
    let (mut seconds, mut rate) = (None, None);
    for line in text.lines() {
        let line = line.trim();
        if line == "no stats available" {
            known = true;
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let number = || {
            value
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
        };
        match name.trim() {
            "Status" => {
                s.phase = match value {
                    "running" => Phase::Running,
                    "finished" => Phase::Finished,
                    "aborted" | "interrupted" => Phase::Stopped,
                    _ => return None,
                };
                known = true;
            }
            "Error summary" => {
                s.doubtful = value.split_whitespace().any(|w| w.starts_with("super="))
            }
            "Corrected" => s.repaired = number()?,
            "Uncorrectable" => s.lost = number()?,
            "Bytes scrubbed" => s.done_bytes = number()?,
            "Total to scrub" => s.total_bytes = number()?,
            "Duration" => seconds = clock(value),
            "Rate" => {
                rate = value
                    .split_once('/')
                    .and_then(|(n, _)| n.trim().parse::<u64>().ok());
            }
            _ => {}
        }
    }
    // btrfs says how far it got only while it runs. Its average speed is
    // those bytes divided by the time, so a stopped check still tells.
    if s.phase == Phase::Stopped && s.done_bytes == 0 {
        s.done_bytes = seconds.unwrap_or(0u64).saturating_mul(rate.unwrap_or(0));
    }
    known.then_some(s)
}

/// Seconds of a `h:mm:ss`.
fn clock(value: &str) -> Option<u64> {
    let mut all = 0u64;
    for p in value.split(':') {
        all = all
            .checked_mul(60)?
            .checked_add(p.trim().parse::<u64>().ok()?)?;
    }
    Some(all)
}

/// The check's state of the pool mounted at `mnt`; `None` when it cannot be
/// read.
pub fn status(mnt: &str, r: &mut dyn Run) -> Option<Status> {
    let args = ["scrub", "status", "--raw", mnt].map(String::from);
    let out = r.run("btrfs", &args, None);
    if out.ok { parse(&out.stdout) } else { None }
}

/// Write errors a disk of the pool had, as btrfs counts them (`btrfs device
/// stats`; kept on the disks): after one, that disk may hold old data. A
/// disk that dropped out for a while (a loose cable) shows here.
pub fn missed_writes(text: &str) -> u64 {
    text.lines()
        .filter_map(|l| {
            let (name, n) = l.trim().split_once(char::is_whitespace)?;
            [".write_io_errs", ".flush_io_errs", ".generation_errs"]
                .iter()
                .any(|e| name.ends_with(e))
                .then(|| n.trim().parse::<u64>().ok())?
        })
        .sum()
}

/// [`missed_writes`] of the pool at `mnt`; `None` when it cannot be read.
pub fn device_errors(mnt: &str, r: &mut dyn Run) -> Option<u64> {
    let args = ["device", "stats", mnt].map(String::from);
    let out = r.run("btrfs", &args, None);
    out.ok.then(|| missed_writes(&out.stdout))
}

/// What to do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Leave it as it is.
    Wait,
    Start,
    Resume,
    /// Something else needs the disks: stop and keep the place.
    Stop,
    /// It reached the end: note the result.
    Note,
}

/// The facts [`next`] decides from.
#[derive(Debug, Clone, Copy)]
pub struct Facts {
    pub status: Status,
    /// A check was started and its end is not noted yet.
    pub open: bool,
    /// When the last finished check ended (seconds since 1970).
    pub last: Option<u64>,
    /// A disk missed writes since then: check now, not next month, so the
    /// good copy repairs it while there still is one.
    pub missed: bool,
    pub now: u64,
    pub every_days: u32,
    /// Nothing else worked for a while: a check may begin or go on.
    pub idle: bool,
    /// Something else works now: a running check has to stop.
    pub busy: bool,
}

const DAY: u64 = 24 * 3600;

/// Is a new check due? A last check in the future (the clock was wrong
/// then) counts as none.
pub fn due(last: Option<u64>, now: u64, every_days: u32) -> bool {
    last.is_none_or(|t| t > now + DAY || now.saturating_sub(t) >= u64::from(every_days) * DAY)
}

pub fn next(f: Facts) -> Step {
    match f.status.phase {
        Phase::Running if f.busy => Step::Stop,
        Phase::Running => Step::Wait,
        Phase::Finished if f.open => Step::Note,
        Phase::Stopped if f.open && f.idle => Step::Resume,
        // Started, but its notes are gone: from the beginning.
        Phase::Never if f.open && f.idle => Step::Start,
        _ if !f.open && f.idle && (f.missed || due(f.last, f.now, f.every_days)) => Step::Start,
        _ => Step::Wait,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNNING: &str = "UUID:             0b0c\nScrub started:    Tue Dec 22 02:00:00 2026\n\
Status:           running\nDuration:         10:00:00\nTime left:        30:00:00\n\
ETA:              Thu Dec 24 02:00:00 2026\nTotal to scrub:   8000000000000\n\
Bytes scrubbed:   2000000000000  (25.00%)\nRate:             55555555/s\n\
Error summary:    no errors found\n";
    const DAMAGED: &str = "UUID:             0b0c\nScrub resumed:    Tue Dec 22 02:00:00 2026\n\
Status:           finished\nDuration:         40:00:00\nTotal to scrub:   8000000000000\n\
Rate:             55555555/s\nError summary:    csum=5\n  Corrected:      3\n\
  Uncorrectable:  2\n  Unverified:     0\n";

    #[test]
    fn reads_what_btrfs_says() {
        let s = parse(RUNNING).unwrap();
        assert_eq!((s.phase, s.percent()), (Phase::Running, 25));
        assert_eq!((s.repaired, s.lost), (0, 0));
        let s = parse(DAMAGED).unwrap();
        assert_eq!((s.phase, s.repaired, s.lost), (Phase::Finished, 3, 2));
        assert_eq!(s.percent(), 100);
        let s = parse("UUID:             0b0c\n\tno stats available\n").unwrap();
        assert_eq!((s.phase, s.percent()), (Phase::Never, 0));
        for word in ["aborted", "interrupted"] {
            let s = parse(&RUNNING.replace("running", word)).unwrap();
            assert_eq!(s.phase, Phase::Stopped);
        }
        // Stopped half way, btrfs prints no bytes: the speed and the time say.
        let cut = RUNNING
            .replace("running", "aborted")
            .replace("Bytes scrubbed:   2000000000000  (25.00%)\n", "");
        assert_eq!(parse(&cut).unwrap().percent(), 24);
        assert_eq!(clock("1:02:03"), Some(3723));
        assert_eq!(clock("soon"), None);
        // Unknown words or numbers: nothing is decided from them.
        assert_eq!(parse(""), None);
        assert_eq!(parse("ERROR: not a btrfs filesystem"), None);
        assert_eq!(parse(&RUNNING.replace("running", "dancing")), None);
        assert_eq!(parse(&DAMAGED.replace("  2\n", "  many\n")), None);
    }

    #[test]
    fn a_finish_that_may_be_a_stop_is_read_again_once() {
        assert!(!parse(DAMAGED).unwrap().doubtful);
        let old = DAMAGED.replace("Error summary:    ", "Error summary:    super=2 ");
        let s = parse(&old).unwrap();
        assert!(s.doubtful, "{old}");
        assert_eq!(s.or_again(false).phase, Phase::Never);
        assert_eq!(s.or_again(true).phase, Phase::Finished);
        let s = parse(DAMAGED).unwrap();
        assert_eq!(s.or_again(false).phase, Phase::Finished);
    }

    #[test]
    fn a_growing_archive_never_reads_as_done() {
        let mut s = parse(RUNNING).unwrap();
        s.done_bytes = s.total_bytes * 2;
        assert_eq!(s.percent(), 99);
    }

    fn facts(phase: Phase) -> Facts {
        Facts {
            status: Status {
                phase,
                repaired: 0,
                lost: 0,
                done_bytes: 0,
                total_bytes: 0,
                doubtful: false,
            },
            open: false,
            last: Some(1_000 * DAY),
            missed: false,
            now: 1_010 * DAY,
            every_days: 30,
            idle: true,
            busy: false,
        }
    }

    #[test]
    fn once_a_month_and_only_when_idle() {
        let f = facts(Phase::Finished);
        assert_eq!(next(f), Step::Wait);
        let f = Facts {
            now: 1_030 * DAY,
            ..f
        };
        assert_eq!(next(f), Step::Start);
        assert_eq!(next(Facts { idle: false, ..f }), Step::Wait);
        // Never checked, or a date the clock got wrong.
        assert_eq!(
            next(Facts {
                last: None,
                ..facts(Phase::Never)
            }),
            Step::Start
        );
        assert!(due(Some(2_000 * DAY), 1_000 * DAY, 30));
        assert!(!due(Some(1_000 * DAY + 60), 1_000 * DAY, 30));
    }

    #[test]
    fn a_disk_that_dropped_out_is_checked_at_once() {
        let f = facts(Phase::Finished);
        assert_eq!(next(Facts { missed: true, ..f }), Step::Start);
        let busy = Facts {
            missed: true,
            idle: false,
            ..f
        };
        assert_eq!(next(busy), Step::Wait);
        let text = "[/dev/mapper/alp-pool-0].write_io_errs    0\n\
[/dev/mapper/alp-pool-0].read_io_errs     9\n[/dev/mapper/alp-pool-0].flush_io_errs    0\n\
[/dev/mapper/alp-pool-1].write_io_errs    12\n[/dev/mapper/alp-pool-1].flush_io_errs    3\n\
[/dev/mapper/alp-pool-1].corruption_errs  4\n[/dev/mapper/alp-pool-1].generation_errs  1\n";
        assert_eq!(missed_writes(text), 16);
        assert_eq!(missed_writes(""), 0);
    }

    #[test]
    fn stops_for_other_work_and_goes_on_from_there() {
        let run = Facts {
            open: true,
            ..facts(Phase::Running)
        };
        assert_eq!(next(run), Step::Wait);
        assert_eq!(
            next(Facts {
                idle: false,
                busy: true,
                ..run
            }),
            Step::Stop
        );
        let cut = Facts {
            open: true,
            ..facts(Phase::Stopped)
        };
        assert_eq!(next(cut), Step::Resume);
        assert_eq!(next(Facts { idle: false, ..cut }), Step::Wait);
        // The place was lost: from the beginning, not never.
        assert_eq!(
            next(Facts {
                open: true,
                ..facts(Phase::Never)
            }),
            Step::Start
        );
        assert_eq!(
            next(Facts {
                open: true,
                ..facts(Phase::Finished)
            }),
            Step::Note
        );
    }
}
