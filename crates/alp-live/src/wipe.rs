// SPDX-License-Identifier: AGPL-3.0-or-later
//! Erasing a partition: the two ways "Destroy archive" offers (owner,
//! 2026-12-28, ADR 0097). Every other disk is only ever emptied the quick
//! way, so nobody waits for an overwrite they did not ask for.
//!
//! - **Quick:** `blkdiscard -f` where the device supports it, then
//!   `wipefs --all`. Fast, but the old data can often still be recovered
//!   with special tools.
//! - **Secure:** every byte that is not zero is overwritten with zeros, then
//!   `blkdiscard -f` where supported. Only a block that was read and is all
//!   zeros already is left as it is: reading is much faster than writing on a
//!   USB stick, and most of a big one was never used (owner, 2026-12-28: it
//!   took an hour). Where data follows data the look is left out more and
//!   more often, so a full disk is not read and written. The discard comes last on purpose: after it an SSD says
//!   "zeros" about blocks whose old data it still holds. If a full overwrite fails part-way, at least the first and
//!   last 16 MiB are overwritten (where file-system headers and journals
//!   live) and the result says so. The method used is always logged. On
//!   USB flash and SSDs, wear-levelling can keep old copies in spare
//!   blocks: the overwrite makes the data very hard to recover, not
//!   impossible. Screens must not claim more.
//!
//! No own cryptography and nothing clever: zeros, written in 4 MiB blocks,
//! synced every 256 MiB so progress means "on the device".

use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const BLOCK: usize = 4 << 20;
const SYNC_EVERY: u64 = 256 << 20;
/// Overwritten at both ends when a full overwrite is not possible.
pub const EDGE: u64 = 16 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Quick,
    Secure,
}

/// What was actually done, for the log and the result message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Signatures removed (and discarded, if `discarded`).
    Quick { discarded: bool },
    /// Every byte overwritten with zeros.
    Full { discarded: bool },
    /// Only the first and last [`EDGE`] bytes overwritten.
    Edges { discarded: bool },
}

/// Stopped on request: the device is partly overwritten.
pub const CANCELLED: &str = "cancelled";

impl Method {
    /// True only when the whole device was handled as asked: a quick wipe,
    /// or a full overwrite. A partial (edges-only) overwrite is not
    /// complete and must never be reported as done (review W2).
    pub fn complete(self) -> bool {
        !matches!(self, Method::Edges { .. })
    }

    /// Two parts of one disk: as good as the worse of them.
    pub fn and(self, other: Method) -> Method {
        let discarded = self.discarded() && other.discarded();
        match (self, other) {
            (Method::Edges { .. }, _) | (_, Method::Edges { .. }) => Method::Edges { discarded },
            (Method::Quick { .. }, _) | (_, Method::Quick { .. }) => Method::Quick { discarded },
            _ => Method::Full { discarded },
        }
    }

    fn discarded(self) -> bool {
        let (Method::Quick { discarded }
        | Method::Full { discarded }
        | Method::Edges { discarded }) = self;
        discarded
    }

    pub fn describe(self) -> &'static str {
        match self {
            Method::Quick { discarded: true } => "quick: discarded, signatures removed",
            Method::Quick { discarded: false } => "quick: signatures removed",
            Method::Full { discarded: true } => "secure: overwritten with zeros, then discarded",
            Method::Full { discarded: false } => "secure: overwritten with zeros",
            Method::Edges { .. } => {
                "partial: a full overwrite failed; the first and last 16 MiB were overwritten"
            }
        }
    }
}

/// Progress: bytes done, bytes in all, bytes per second so far.
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64, u64);

/// Size of a block device or file in bytes.
pub fn size_of(dev: &Path) -> Result<u64, String> {
    let mut f = fs::File::open(dev).map_err(|e| format!("{}: {e}", dev.display()))?;
    f.seek(SeekFrom::End(0)).map_err(|e| e.to_string())
}

fn discard(dev: &Path) -> bool {
    Command::new("blkdiscard")
        .arg("-f")
        .arg(dev)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Erase `dev`. Quick never fails on a missing discard; secure fails only
/// when not even the edges could be overwritten.
/// `cancel` stops a secure wipe at its next block: the error is then
/// [`CANCELLED`] and the device is partly overwritten.
pub fn wipe(
    dev: &Path,
    mode: Mode,
    cancel: &AtomicBool,
    progress: Progress,
) -> Result<Method, String> {
    // A discard cannot be taken back: Cancel pressed before it counts.
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    let m = match mode {
        Mode::Quick => {
            let discarded = discard(dev);
            let o = Command::new("wipefs")
                .args(["--all", "--quiet"])
                .arg(dev)
                .output()
                .map_err(|e| format!("wipefs: {e}"))?;
            if !o.status.success() {
                return Err(format!(
                    "wipefs failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ));
            }
            Method::Quick { discarded }
        }
        Mode::Secure => match zero_fill(dev, cancel, progress) {
            Ok(()) => Method::Full {
                discarded: discard(dev),
            },
            Err(e) if e == CANCELLED => return Err(e),
            Err(full) => {
                eprintln!(
                    "ALP-OS Live: wipe: full overwrite of {} failed: {full}",
                    dev.display()
                );
                zero_edges(dev).map_err(|e| {
                    format!("the stick could not be overwritten ({full}; edges: {e})")
                })?;
                let discarded = discard(dev);
                if edges(size_of(dev)?).len() == 1 {
                    // So small that the edges are all of it.
                    Method::Full { discarded }
                } else {
                    Method::Edges { discarded }
                }
            }
        },
    };
    eprintln!("ALP-OS Live: wipe: {}: {}", dev.display(), m.describe());
    Ok(m)
}

/// Does the block at `at` hold nothing but zeros? One that cannot be read
/// does not: it is written.
fn is_empty(f: &fs::File, at: u64, block: &mut [u8]) -> bool {
    f.read_exact_at(block, at).is_ok() && block.iter().all(|b| *b == 0)
}

/// The most blocks written without a look: 31, or 124 MiB.
const BLIND_MAX: u32 = 6;

/// Blocks to write without looking after `full` looks in a row that found
/// data: none after the first, then 1, 3, 7, 15 and 31.
fn blind_after(full: u32) -> u32 {
    (1 << full.saturating_sub(1).min(BLIND_MAX - 1)) - 1
}

/// Every byte is zero afterwards, with progress: what is not is overwritten.
pub fn zero_fill(dev: &Path, cancel: &AtomicBool, progress: Progress) -> Result<(), String> {
    let total = size_of(dev)?;
    let f = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dev)
        .map_err(|e| e.to_string())?;
    let zeros = vec![0u8; BLOCK];
    let mut there = vec![0u8; BLOCK];
    let started = Instant::now();
    let (mut done, mut since_sync) = (0u64, 0u64);
    // How many looks in a row found data, and how many blocks are written
    // without a look because of it.
    let (mut full, mut blind) = (0u32, 0u32);
    while done < total {
        if cancel.load(Ordering::Relaxed) {
            let _ = f.sync_data();
            return Err(CANCELLED.into());
        }
        let n = BLOCK.min(usize::try_from(total - done).unwrap_or(BLOCK));
        let empty = if blind > 0 {
            blind -= 1;
            false
        } else {
            let empty = is_empty(&f, done, &mut there[..n]);
            full = if empty { 0 } else { (full + 1).min(BLIND_MAX) };
            blind = blind_after(full);
            empty
        };
        if !empty {
            f.write_all_at(&zeros[..n], done)
                .map_err(|e| format!("at byte {done}: {e}"))?;
        }
        done += n as u64;
        since_sync += n as u64;
        if since_sync >= SYNC_EVERY || done == total {
            f.sync_data()
                .map_err(|e| format!("sync at byte {done}: {e}"))?;
            since_sync = 0;
            let secs = started.elapsed().as_secs().max(1);
            progress(done, total, done / secs);
        }
    }
    Ok(())
}

/// Overwrite the first and last [`EDGE`] bytes (all of a smaller device).
pub fn zero_edges(dev: &Path) -> Result<(), String> {
    let total = size_of(dev)?;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .open(dev)
        .map_err(|e| e.to_string())?;
    let zeros = vec![0u8; BLOCK];
    for (start, len) in edges(total) {
        f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
        let mut left = len;
        while left > 0 {
            let n = BLOCK.min(usize::try_from(left).unwrap_or(BLOCK));
            f.write_all(&zeros[..n]).map_err(|e| e.to_string())?;
            left -= n as u64;
        }
    }
    f.sync_data().map_err(|e| e.to_string())
}

/// The two ranges [`zero_edges`] writes: (start, length), not overlapping.
pub fn edges(total: u64) -> Vec<(u64, u64)> {
    if total <= 2 * EDGE {
        return vec![(0, total)];
    }
    vec![(0, EDGE), (total - EDGE, EDGE)]
}

/// Seconds a secure wipe of `size` bytes takes at `bytes_per_second`
/// (rounded up to a whole minute; at least one minute).
pub fn estimate_secs(size: u64, bytes_per_second: u64) -> u64 {
    let secs = size.div_ceil(bytes_per_second.max(1));
    // Whole minutes; a size too big to count stays at the largest whole minute.
    secs.div_ceil(60)
        .max(1)
        .checked_mul(60)
        .unwrap_or(u64::MAX / 60 * 60)
}

/// Write speed assumed when the disk could not be read in time (a slow
/// USB 2 stick).
pub const FALLBACK_BPS: u64 = 10_000_000;
/// How long the reads of [`guess_secs`] may take.
const GUESS_LIMIT: Duration = Duration::from_secs(15);

/// Seconds a secure wipe of these disks takes one after the other (`true`:
/// the disk spins), guessed from a short read of each. Nothing is written,
/// and a disk that does not answer never holds the caller.
pub fn guess_secs(disks: &[(PathBuf, bool)]) -> u64 {
    let until = Instant::now() + GUESS_LIMIT;
    let waits: Vec<_> = disks
        .iter()
        .cloned()
        .map(|(dev, spins)| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let size = size_of(&dev).unwrap_or(0);
                let _ = tx.send((size, None));
                let _ = tx.send((size, read_speed(&dev)));
            });
            (spins, rx)
        })
        .collect();
    waits
        .into_iter()
        .map(|(spins, rx)| {
            let (mut size, mut read) = (0, None);
            while let Ok((s, r)) = rx.recv_timeout(until.saturating_duration_since(Instant::now()))
            {
                (size, read) = (s, r);
            }
            estimate_secs(size, write_speed(read, spins))
        })
        .fold(0, u64::saturating_add)
}

/// The write speed assumed from a read speed (pure): a stick writes at about
/// half of it, a spinning disk at three quarters over all of its surface
/// (its start is the fastest part); never more than 200 MB/s.
fn write_speed(read: Option<u64>, spins: bool) -> u64 {
    read.map_or(FALLBACK_BPS, |r| {
        let w = if spins { r / 4 * 3 } else { r / 2 };
        w.clamp(1 << 20, 200_000_000)
    })
}

/// Bytes a second of a 64 MiB read from the start of `dev`; `None` if it
/// failed. One block first: a sleeping disk needs seconds to spin up.
fn read_speed(dev: &Path) -> Option<u64> {
    let read = |blocks: &str| {
        let t = Instant::now();
        let o = Command::new("dd")
            .arg(format!("if={}", dev.display()))
            .args(["of=/dev/null", "bs=4M", "iflag=direct", "status=none"])
            .arg(format!("count={blocks}"))
            .output()
            .ok()?;
        o.status
            .success()
            .then(|| t.elapsed().as_secs_f64().max(0.01))
    };
    read("1")?;
    let secs = read("16")?;
    // A small stick ends before that.
    Some(((64u64 << 20).min(size_of(dev).ok()?) as f64 / secs) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn temp(name: &str, len: u64) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("alp-wipe-{name}-{}", std::process::id()));
        let mut f = fs::File::create(&p).unwrap();
        let pattern = b"ALP-SECRET-MARKER-".repeat(1000);
        let mut left = len;
        while left > 0 {
            let n = (pattern.len() as u64).min(left) as usize;
            f.write_all(&pattern[..n]).unwrap();
            left -= n as u64;
        }
        p
    }

    fn all_zero(p: &Path) -> bool {
        let mut b = Vec::new();
        fs::File::open(p).unwrap().read_to_end(&mut b).unwrap();
        b.iter().all(|&x| x == 0)
    }

    #[test]
    fn a_full_disk_is_looked_at_less_and_less() {
        assert_eq!(
            (0..9).map(blind_after).collect::<Vec<_>>(),
            [0, 0, 1, 3, 7, 15, 31, 31, 31]
        );
    }

    #[test]
    fn write_speeds_are_guessed_from_read_speeds() {
        assert_eq!(write_speed(None, true), FALLBACK_BPS);
        assert_eq!(write_speed(Some(100_000_000), false), 50_000_000);
        assert_eq!(write_speed(Some(100_000_000), true), 75_000_000);
        assert_eq!(write_speed(Some(3_000_000_000), false), 200_000_000);
        assert_eq!(write_speed(Some(5), false), 1 << 20);
    }

    #[test]
    fn a_guess_adds_the_disks_up_and_never_fails() {
        let p = temp("guess", 1 << 20);
        let gone = PathBuf::from("/no/such/disk");
        // Each at least a minute.
        assert_eq!(guess_secs(&[(p.clone(), false), (gone, true)]), 120);
        assert_eq!(guess_secs(&[]), 0);
        let _ = fs::remove_file(p);
    }

    #[test]
    fn two_parts_of_a_disk_are_as_good_as_the_worse() {
        let full = Method::Full { discarded: true };
        let edges = Method::Edges { discarded: false };
        assert_eq!(full.and(full), full);
        assert_eq!(
            full.and(Method::Full { discarded: false }),
            Method::Full { discarded: false }
        );
        assert!(!full.and(edges).complete());
        assert!(!edges.and(full).complete());
    }

    #[test]
    fn zero_fill_overwrites_everything_with_progress() {
        let p = temp("full", 9 * (1 << 20) + 123);
        let mut last = (0, 0);
        zero_fill(&p, &AtomicBool::new(false), &mut |d, t, _| last = (d, t)).unwrap();
        assert!(all_zero(&p));
        assert_eq!(last.0, last.1, "progress reaches the end");
        assert_eq!(size_of(&p).unwrap(), 9 * (1 << 20) + 123, "size unchanged");
        let _ = fs::remove_file(p);
    }

    #[test]
    fn what_is_empty_already_is_not_written_again() {
        use std::os::unix::fs::MetadataExt;
        let p = std::env::temp_dir().join(format!("alp-wipe-skip-{}", std::process::id()));
        let block = BLOCK as u64;
        let f = fs::File::create(&p).unwrap();
        f.set_len(20 * block + 5).unwrap();
        // One byte at the end of a block, and the very last one.
        for at in [3 * block - 1, 20 * block + 4] {
            f.write_all_at(b"x", at).unwrap();
        }
        f.sync_all().unwrap();
        let mut last = 0;
        zero_fill(&p, &AtomicBool::new(false), &mut |d, _, _| last = d).unwrap();
        assert!(all_zero(&p));
        assert_eq!(last, 20 * block + 5);
        // Two blocks were written; the rest of the file has no room on disk.
        assert!(f.metadata().unwrap().blocks() * 512 < 3 * block);
        let _ = fs::remove_file(p);
    }

    #[test]
    fn cancel_stops_a_secure_wipe() {
        let p = temp("cancel", 3 * (1 << 20));
        let stop = AtomicBool::new(true);
        assert_eq!(
            zero_fill(&p, &stop, &mut |_, _, _| {}),
            Err(CANCELLED.into())
        );
        assert!(!all_zero(&p), "nothing written after an early cancel");
        for mode in [Mode::Quick, Mode::Secure] {
            assert_eq!(
                wipe(&p, mode, &stop, &mut |_, _, _| {}),
                Err(CANCELLED.into())
            );
        }
        let _ = fs::remove_file(p);
    }

    #[test]
    fn edges_cover_both_ends_without_overlap() {
        assert_eq!(edges(10), vec![(0, 10)]);
        assert_eq!(edges(2 * EDGE), vec![(0, 2 * EDGE)]);
        let t = 100 * EDGE;
        assert_eq!(edges(t), vec![(0, EDGE), (t - EDGE, EDGE)]);
        let p = temp("edges", 3 * EDGE);
        zero_edges(&p).unwrap();
        let mut b = Vec::new();
        fs::File::open(&p).unwrap().read_to_end(&mut b).unwrap();
        let e = EDGE as usize;
        assert!(b[..e].iter().all(|&x| x == 0));
        assert!(b[2 * e..].iter().all(|&x| x == 0));
        assert!(b[e..2 * e].iter().any(|&x| x != 0), "middle untouched");
        let _ = fs::remove_file(p);
    }

    #[test]
    fn estimates_are_whole_minutes() {
        assert_eq!(estimate_secs(0, 10), 60);
        assert_eq!(estimate_secs(30_000_000_000, 25_000_000), 1200);
        assert_eq!(estimate_secs(1, 0), 60);
    }

    #[test]
    fn methods_say_what_was_done() {
        assert!(
            Method::Edges { discarded: true }
                .describe()
                .contains("16 MiB")
        );
        assert!(
            Method::Full { discarded: false }
                .describe()
                .contains("zeros")
        );
        assert!(!Method::Edges { discarded: false }.complete());
        assert!(Method::Full { discarded: true }.complete());
        assert!(Method::Quick { discarded: false }.complete());
    }

    #[test]
    fn wipe_edges_estimate_describe() {
        // Helper for small totals with exact expected vectors
        let test_edges_small = |total: u64, expected: Vec<(u64, u64)>| {
            let res = edges(total);
            assert_eq!(res, expected, "edges({})", total);
        };

        test_edges_small(0, vec![(0, 0)]);
        test_edges_small(1, vec![(0, 1)]);
        test_edges_small(EDGE, vec![(0, EDGE)]);
        test_edges_small(2 * EDGE, vec![(0, 2 * EDGE)]);
        test_edges_small(2 * EDGE + 1, vec![(0, EDGE), (EDGE + 1, EDGE)]);

        // Helper for large totals where we check properties
        let test_edges_large = |total: u64| {
            let res = edges(total);
            assert_eq!(res.len(), 2, "edges({}) should return two ranges", total);
            let (a_start, a_len) = res[0];
            let (b_start, b_len) = res[1];
            assert!(
                a_start + a_len <= b_start,
                "first range ends after second starts for total {}",
                total
            );
            assert_eq!(
                b_start
                    .checked_add(b_len)
                    .expect("overflow adding second range"),
                total,
                "second range does not end at total {}",
                total
            );
        };

        test_edges_large(2 * EDGE + 1);
        test_edges_large(3 * EDGE);
        test_edges_large(1 << 40);
        test_edges_large(u64::MAX);

        // Helper for estimate_secs with exact expected values
        let test_estimate = |size: u64, bps: u64, expected: u64| {
            let res = estimate_secs(size, bps);
            assert_eq!(res, expected, "estimate_secs({}, {})", size, bps);
        };

        test_estimate(0, 0, 60);
        test_estimate(1, 0, 60);
        test_estimate(0, 10, 60);
        test_estimate(60, 1, 60);
        test_estimate(61, 1, 120);

        // Test Method::describe for all variants
        let variants = [
            Method::Quick { discarded: true },
            Method::Quick { discarded: false },
            Method::Full { discarded: true },
            Method::Full { discarded: false },
            Method::Edges { discarded: true },
        ];

        let mut descriptions = Vec::new();
        for variant in &variants {
            let desc = variant.describe();
            assert!(!desc.is_empty(), "description empty for {:?}", variant);
            descriptions.push(desc);
        }

        let mut deduped = descriptions.clone();
        deduped.sort();
        deduped.dedup();
        assert_eq!(
            deduped.len(),
            5,
            "descriptions are not distinct: {:?}",
            deduped
        );
    }

    #[test]
    fn wipe_estimate_does_not_overflow_bug() {
        let secs = std::panic::catch_unwind(|| estimate_secs(u64::MAX, 1))
            .expect("estimate_secs(u64::MAX, 1) must not panic");
        assert_eq!(secs % 60, 0, "whole minutes");
        assert!(secs >= u64::MAX - 59, "saturates near u64::MAX, got {secs}");
    }
}
