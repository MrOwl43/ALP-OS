// SPDX-License-Identifier: AGPL-3.0-or-later
//! Hardware rating 1-10 shown on the first setup screen (0.3, demo 0.27
//! S1; ADR 0050). Pure: it reads only the [`HwReport`] the inspection
//! already made.
//!
//! - 1: "Not recommended" (owner: below 2 we suggest not installing). A
//!   processor without x86-64-v2 or less than 2 GB memory.
//! - Otherwise 2 + memory (0-3) + processor threads (0-3) + AVX2 (0-1) +
//!   a built-in SSD (0-1), at most 10.
//!
//! Labels and the photo-search level follow the demo and the owner's
//! decision of 2026-12-21 (2-3 none, 4-6 small, 7-10 medium, no large
//! model yet).

use crate::DiskTransport;
use crate::inspect::HwReport;

const GB: u64 = 1_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    NotRecommended,
    Good,
    Excellent,
    Perfect,
}

impl Label {
    /// Translation key of the chip text.
    pub fn key(self) -> &'static str {
        match self {
            Label::NotRecommended => "rating.not_recommended",
            Label::Good => "rating.good",
            Label::Excellent => "rating.excellent",
            Label::Perfect => "rating.perfect",
        }
    }
}

/// The local photo-search model this computer gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Search {
    /// Search by file name and date only.
    None,
    Small,
    Medium,
}

impl Search {
    pub fn key(self) -> &'static str {
        match self {
            Search::None => "rating.search.none",
            Search::Small => "rating.search.small",
            Search::Medium => "rating.search.medium",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rating {
    /// 1 to 10.
    pub score: u8,
    pub label: Label,
    pub search: Search,
}

impl Rating {
    pub fn from_score(score: u8) -> Rating {
        let score = score.clamp(1, 10);
        Rating {
            score,
            label: match score {
                1 => Label::NotRecommended,
                2..=5 => Label::Good,
                6..=8 => Label::Excellent,
                _ => Label::Perfect,
            },
            search: match score {
                1..=3 => Search::None,
                4..=6 => Search::Small,
                _ => Search::Medium,
            },
        }
    }

    /// Below 2: setup suggests not installing (the person may go on).
    pub fn not_recommended(&self) -> bool {
        self.score < 2
    }
}

/// Memory as sold: the kernel's MemTotal is a little lower than the
/// fitted size, so "4 GB" counts from 3.5 GB.
fn memory_points(bytes: u64) -> u8 {
    match bytes {
        b if b < 3_500_000_000 => 0,
        b if b < 7_500_000_000 => 1,
        b if b < 15 * GB => 2,
        _ => 3,
    }
}

fn thread_points(threads: u32) -> u8 {
    match threads {
        0..=2 => 0,
        3..=4 => 1,
        5..=8 => 2,
        _ => 3,
    }
}

pub fn rate(r: &HwReport) -> Rating {
    if !r.cpu.is_64bit || !r.cpu.x86_64_v2 || r.ram_bytes < 1_800_000_000 {
        return Rating::from_score(1);
    }
    let ssd = r
        .disks
        .iter()
        .any(|d| !d.removable && !d.rotational && d.transport != DiskTransport::Usb);
    Rating::from_score(
        2 + memory_points(r.ram_bytes)
            + thread_points(r.cpu.threads)
            + u8::from(r.cpu.avx2)
            + u8::from(ssd),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect::Cpu;
    use crate::{DiskId, DiskInfo};

    fn report(threads: u32, ram_gb: f64, v2: bool, avx2: bool, ssd: bool) -> HwReport {
        HwReport {
            machine: "x".into(),
            cpu: Cpu {
                model: "x".into(),
                threads,
                is_64bit: true,
                x86_64_v2: v2,
                avx2,
            },
            ram_bytes: (ram_gb * 1e9) as u64,
            uefi: true,
            secure_boot: None,
            tpm_version: None,
            disks: vec![
                // The start stick never counts as the SSD.
                disk(DiskTransport::Usb, false, true),
                disk(DiskTransport::Sata, !ssd, false),
            ],
            root_elsewhere: false,
            start_unclear: false,
            root_disk: None,
            nics: vec![],
            gpus: vec![],
        }
    }

    fn disk(transport: DiskTransport, rotational: bool, removable: bool) -> DiskInfo {
        DiskInfo {
            id: DiskId("d".into()),
            model: String::new(),
            serial: None,
            size_bytes: 1,
            transport,
            rotational,
            removable,
            is_system_disk: false,
            partitions: vec![],
        }
    }

    #[test]
    fn scores_follow_the_table() {
        // (threads, memory GB, x86-64-v2, AVX2, SSD) -> score
        let rows: &[(u32, f64, bool, bool, bool, u8)] = &[
            // Too old: no x86-64-v2, or under 2 GB memory.
            (4, 8.0, false, false, true, 1),
            (8, 1.5, true, true, true, 1),
            // 2011 laptop: 4 threads, 4 GB, no AVX2, hard disk.
            (4, 4.0, true, false, false, 4),
            // Old office PC: 2 threads, 2 GB, hard disk.
            (2, 2.0, true, false, false, 2),
            // 2020 laptop: 8 threads, 16 GB, AVX2, SSD.
            (8, 16.0, true, true, true, 9),
            // Desktop: 16 threads, 32 GB, AVX2, SSD.
            (16, 32.0, true, true, true, 10),
            // Mini PC: 4 threads, 8 GB, AVX2, SSD.
            (4, 8.0, true, true, true, 7),
        ];
        for &(t, m, v2, avx, ssd, want) in rows {
            assert_eq!(
                rate(&report(t, m, v2, avx, ssd)).score,
                want,
                "{t} threads, {m} GB, v2 {v2}, avx2 {avx}, ssd {ssd}"
            );
        }
    }

    #[test]
    fn labels_and_search_follow_the_demo_and_the_owner() {
        let l = |s| Rating::from_score(s);
        assert_eq!(l(1).label, Label::NotRecommended);
        assert!(l(1).not_recommended() && !l(2).not_recommended());
        assert_eq!((l(2).label, l(5).label), (Label::Good, Label::Good));
        assert_eq!(
            (l(6).label, l(8).label),
            (Label::Excellent, Label::Excellent)
        );
        assert_eq!((l(9).label, l(10).label), (Label::Perfect, Label::Perfect));
        for (s, want) in [
            (1, Search::None),
            (3, Search::None),
            (4, Search::Small),
            (6, Search::Small),
            (7, Search::Medium),
            (10, Search::Medium),
        ] {
            assert_eq!(l(s).search, want, "{s}");
        }
        assert_eq!(l(0).score, 1);
        assert_eq!(l(12).score, 10);
    }
}
