// SPDX-License-Identifier: AGPL-3.0-or-later
//! Live network and disk activity for the lock screen (owner, 2026-11-25:
//! shows whether a backup is running and which disk is being written, with
//! graphs like a task manager). Read straight from the kernel's counters
//! (`/proc/net/dev`, `/proc/diskstats`) once a second; no secrets, no alpd
//! call. The parsers here are pure and unit-tested.

/// The kernel counters at one moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sample {
    /// Physical ports only.
    pub net: Vec<PortCount>,
    pub disks: Vec<DiskCount>,
}

/// One network port's bytes since it is there.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PortCount {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
}

/// One whole disk's counters (`/proc/diskstats`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiskCount {
    pub name: String,
    pub read: u64,
    pub written: u64,
    /// Milliseconds spent doing I/O.
    pub busy_ms: u64,
}

/// Bytes received and sent on each port `keep` accepts (the
/// caller passes "has a hardware device", so the loopback and the photo
/// service's internal links are not counted).
pub fn net(proc_net_dev: &str, keep: impl Fn(&str) -> bool) -> Vec<PortCount> {
    let mut ports = Vec::new();
    for line in proc_net_dev.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name == "lo" || !keep(name) {
            continue;
        }
        let n = |i: usize| rest.split_whitespace().nth(i)?.parse::<u64>().ok();
        if let (Some(rx), Some(tx)) = (n(0), n(8)) {
            ports.push(PortCount {
                name: name.to_string(),
                rx,
                tx,
            });
        }
    }
    ports
}

/// A whole disk (not a partition, loop, RAM or mapped device).
pub fn whole_disk(name: &str) -> bool {
    let digits_after = |p: &str| {
        name.strip_prefix(p)
            .is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()))
    };
    let letters_after = |p: &str| {
        name.strip_prefix(p)
            .is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_lowercase()))
    };
    if let Some(r) = name.strip_prefix("nvme") {
        // nvme0n1, not nvme0n1p2.
        return match r.split_once('n') {
            Some((a, b)) => {
                !a.is_empty()
                    && a.chars().all(|c| c.is_ascii_digit())
                    && !b.is_empty()
                    && b.chars().all(|c| c.is_ascii_digit())
            }
            None => false,
        };
    }
    letters_after("sd") || letters_after("vd") || letters_after("hd") || digits_after("mmcblk")
}

/// The whole disks' counters, in the kernel's order.
pub fn disks(diskstats: &str) -> Vec<DiskCount> {
    diskstats
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 13 || !whole_disk(f[2]) {
                return None;
            }
            // A counter that cannot be read is no 0: the next one would
            // look like everything since the start in one second.
            let n = |i: usize| f[i].parse::<u64>().ok();
            Some(DiskCount {
                name: f[2].to_string(),
                // Sectors are always 512 bytes in this file.
                read: n(5)?.saturating_mul(512),
                written: n(9)?.saturating_mul(512),
                busy_ms: n(12)?,
            })
        })
        .collect()
}

/// Speeds between two samples `secs` apart.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rate {
    pub rx_bps: u64,
    pub tx_bps: u64,
    pub disks: Vec<DiskRate>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiskRate {
    pub name: String,
    pub read_bps: u64,
    pub write_bps: u64,
    /// Share of the time the disk was busy, 0-100 (a task manager's
    /// "active time").
    pub busy: u8,
}

pub fn rate(a: &Sample, b: &Sample, secs: f64) -> Rate {
    let secs = secs.max(0.001);
    let per = |x: u64, y: u64| (y.saturating_sub(x) as f64 / secs) as u64;
    // A port that came or went counts nothing: its number is of all the
    // time before, not of this second.
    let (mut rx, mut tx) = (0u64, 0u64);
    for p in &b.net {
        if let Some(o) = a.net.iter().find(|o| o.name == p.name) {
            rx = rx.saturating_add(p.rx.saturating_sub(o.rx));
            tx = tx.saturating_add(p.tx.saturating_sub(o.tx));
        }
    }
    Rate {
        rx_bps: per(0, rx),
        tx_bps: per(0, tx),
        disks: b
            .disks
            .iter()
            .map(|d| {
                let old = a.disks.iter().find(|o| o.name == d.name);
                let (r, w, ms) = old.map_or((d.read, d.written, d.busy_ms), |o| {
                    (o.read, o.written, o.busy_ms)
                });
                DiskRate {
                    name: d.name.clone(),
                    read_bps: per(r, d.read),
                    write_bps: per(w, d.written),
                    busy: (d.busy_ms.saturating_sub(ms) as f64 / (secs * 10.0)).clamp(0.0, 100.0)
                        as u8,
                }
            })
            .collect(),
    }
}

/// A speed for people: "0 B/s", "850 KB/s", "12.4 MB/s", "1.1 GB/s".
pub fn speed(bps: u64) -> String {
    let b = bps as f64;
    if b >= 1e9 {
        format!("{:.1} GB/s", b / 1e9)
    } else if b >= 1e7 {
        format!("{:.0} MB/s", b / 1e6)
    } else if b >= 1e6 {
        format!("{:.1} MB/s", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB/s", b / 1e3)
    } else {
        format!("{bps} B/s")
    }
}

/// The processor's counters in `/proc/stat`: busy and all, since start.
pub fn cpu(stat: &str) -> (u64, u64) {
    let v: Vec<u64> = stat
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("cpu "))
        .unwrap_or_default()
        .split_whitespace()
        .take(8)
        .map(|x| x.parse().unwrap_or(0))
        .collect();
    let all: u64 = v.iter().sum();
    // Idle, and waiting for a disk.
    let idle = v.get(3).unwrap_or(&0) + v.get(4).unwrap_or(&0);
    (all - idle, all)
}

/// The share of the time the processor was busy, 0.0 to 1.0.
pub fn cpu_share(a: (u64, u64), b: (u64, u64)) -> f64 {
    let all = b.1.saturating_sub(a.1);
    if all == 0 {
        return 0.0;
    }
    (b.0.saturating_sub(a.0) as f64 / all as f64).clamp(0.0, 1.0)
}

/// What was read and written a second on the disks `names` together (all
/// disks when `names` is empty).
pub fn disk_speed(r: &Rate, names: &[String]) -> (u64, u64) {
    r.disks
        .iter()
        .filter(|d| names.is_empty() || names.contains(&d.name))
        .fold((0, 0), |(a, b), d| (a + d.read_bps, b + d.write_bps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processor_share() {
        let a = cpu("cpu  100 0 100 700 100 0 0 0 5 5\ncpu0 1 1 1 1\n");
        assert_eq!(a, (200, 1000));
        let b = cpu("cpu  150 0 100 1650 100 0 0 0 0 0\n");
        assert_eq!(cpu_share(a, b), 0.05);
        assert_eq!(cpu_share(b, b), 0.0);
        assert_eq!(cpu("nothing"), (0, 0));
        let d = |name: &str, read_bps, write_bps| DiskRate {
            name: name.into(),
            read_bps,
            write_bps,
            busy: 0,
        };
        let r = Rate {
            disks: vec![d("sda", 1, 2), d("sdb", 10, 20)],
            ..Rate::default()
        };
        assert_eq!(disk_speed(&r, &["sdb".into()]), (10, 20));
        assert_eq!(disk_speed(&r, &[]), (11, 22));
    }

    const NET: &str = "Inter-|   Receive    |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 1000 10 0 0 0 0 0 0 1000 10 0 0 0 0 0 0
  eth0: 5000 50 0 0 0 0 0 0 700 7 0 0 0 0 0 0
podman0: 9999 1 0 0 0 0 0 0 9999 1 0 0 0 0 0 0
 wlan0: 100 1 0 0 0 0 0 0 30 1 0 0 0 0 0 0
";

    #[test]
    fn network_counts_physical_ports_only() {
        let p = |name: &str, rx, tx| PortCount {
            name: name.into(),
            rx,
            tx,
        };
        assert_eq!(
            net(NET, |n| n.starts_with("eth") || n.starts_with("wlan")),
            [p("eth0", 5000, 700), p("wlan0", 100, 30)]
        );
        assert_eq!(net(NET, |_| true).len(), 3, "lo is never counted");
        assert_eq!(net("", |_| true), []);
        // One port came and one went: only what was there both times.
        let at = |net| Sample { net, disks: vec![] };
        let a = at(vec![p("eth0", 5000, 700), p("wlan0", 100, 30)]);
        let b = at(vec![p("eth0", 5010, 703), p("usb0", 9999, 9999)]);
        let r = rate(&a, &b, 1.0);
        assert_eq!((r.rx_bps, r.tx_bps), (10, 3));
    }

    #[test]
    fn whole_disks_only() {
        for d in ["sda", "sdab", "vdb", "nvme0n1", "nvme1n12", "mmcblk0"] {
            assert!(whole_disk(d), "{d}");
        }
        for d in [
            "sda1",
            "nvme0n1p2",
            "mmcblk0p1",
            "loop0",
            "dm-0",
            "zram0",
            "sr0",
            "nvme0",
        ] {
            assert!(!whole_disk(d), "{d}");
        }
    }

    #[test]
    fn disk_speeds_and_busy_share() {
        let a = disks(
            "   8  0 sda 10 0 2000 5 20 0 4000 9 0 100 0 0 0 0\n   8  1 sda1 1 0 1 1 1 0 1 1 0 1 0 0 0 0\n",
        );
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].read, 2000 * 512);
        let b = disks("   8  0 sda 10 0 2000 5 20 0 6000 9 0 600 0 0 0 0\n");
        let r = rate(
            &Sample {
                disks: a,
                ..Sample::default()
            },
            &Sample {
                disks: b,
                ..Sample::default()
            },
            1.0,
        );
        assert_eq!(r.disks[0].write_bps, 2000 * 512);
        assert_eq!(r.disks[0].read_bps, 0);
        assert_eq!(r.disks[0].busy, 50);
        // Counters that went back (a disk replugged) never give a negative speed.
        let back = rate(
            &Sample {
                net: vec![PortCount {
                    name: "eth0".into(),
                    rx: 10,
                    tx: 0,
                }],
                ..Sample::default()
            },
            &Sample {
                net: vec![PortCount {
                    name: "eth0".into(),
                    ..PortCount::default()
                }],
                ..Sample::default()
            },
            1.0,
        );
        assert_eq!(back.rx_bps, 0);
    }

    #[test]
    fn speeds_read_well() {
        assert_eq!(speed(0), "0 B/s");
        assert_eq!(speed(850_000), "850 KB/s");
        assert_eq!(speed(1_240_000), "1.2 MB/s");
        assert_eq!(speed(35_400_000), "35 MB/s");
        assert_eq!(speed(1_100_000_000), "1.1 GB/s");
    }
}
