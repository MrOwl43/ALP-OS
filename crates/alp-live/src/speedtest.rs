// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Network > Internet speed (demo 0.28; ADR 0059): how fast this
//! computer downloads, measured only when the person presses the button.
//!
//! It downloads a part of ALP-OS's own newest update file from GitHub, the
//! place this computer asks for updates anyway: no other service learns
//! that the computer exists, and nothing is sent but the request for a
//! public file. What arrives is counted and thrown away, never written.
//! `curl` does it as the user `nobody`, over https only.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::fail::Fail;

/// Where the updates are (image/extra/usr/lib/sysupdate.d/10-root.transfer).
const UPDATES: &str = "https://github.com/MrOwl43/ALP-OS/releases/download/updates/";
/// Several at once: one connection alone is slower than the line.
const PARTS: u64 = 4;
/// The most that is downloaded, all parts together.
const MOST: u64 = 250_000_000;
const LONGEST: Duration = Duration::from_secs(10);

/// The last test: `state.speed_test`.
#[derive(Debug, Clone, Default)]
struct Test {
    running: bool,
    mbps: Option<u64>,
    at: Option<u64>,
    error: Option<Fail>,
}

static NOW: Mutex<Test> = Mutex::new(Test {
    running: false,
    mbps: None,
    at: None,
    error: None,
});

fn now() -> std::sync::MutexGuard<'static, Test> {
    NOW.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn state_json() -> Value {
    let t = now();
    json!({
        "running": t.running,
        "mbps": t.mbps,
        "at": t.at,
        "error": t.error.as_ref().map(|e| json!({"key": e.key, "message": e.message})),
    })
}

/// Starts a test; false when one runs already.
pub fn start() -> bool {
    {
        let mut t = now();
        if t.running {
            return false;
        }
        t.running = true;
        t.error = None;
    }
    let begun = std::thread::Builder::new().spawn(|| {
        let r = crate::job::caught(measure)
            .unwrap_or_else(|| Err(Fail::new("speed.failed", "The test did not finish.")));
        let mut t = now();
        t.running = false;
        match r {
            Ok(m) => {
                t.mbps = Some(m);
                t.at = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .map(|d| d.as_secs());
            }
            Err(e) => {
                t.mbps = None;
                t.at = None;
                t.error = Some(e);
            }
        }
    });
    if let Err(e) = begun {
        eprintln!("alpd: speed test: {e}");
        let mut t = now();
        t.running = false;
        t.error = Some(failed());
    }
    true
}

fn curl(args: &[&str]) -> Command {
    let mut c = Command::new("/usr/bin/setpriv");
    c.args([
        "--reuid=65534",
        "--regid=65534",
        "--clear-groups",
        "--no-new-privs",
        "--",
        "/usr/bin/curl",
        // No ~/.curlrc; https only, also after GitHub sends us on to where
        // it keeps the file.
        "-q",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--location",
        "--max-redirs",
        "3",
        "--fail",
        "--silent",
        "--connect-timeout",
        "8",
    ])
    .args(args)
    .env_clear()
    .stdin(Stdio::null())
    .stderr(Stdio::null());
    c
}

/// The newest root image named in SHA256SUMS. The name goes into a web
/// address, so only the letters such a name has.
fn biggest(sums: &str) -> Option<&str> {
    sums.lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .map(|n| n.trim_start_matches('*'))
        .rfind(|n| {
            n.starts_with("alp-os_")
                && n.ends_with(".root.raw.xz")
                && n.len() < 200
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

fn offline() -> Fail {
    Fail::new("speed.offline", "No internet right now.")
}

fn failed() -> Fail {
    Fail::new("speed.failed", "The test could not finish.")
}

/// Megabits a second from (time, bytes so far): without the first quarter,
/// in which every connection starts slowly.
fn mbps(samples: &[(Duration, u64)]) -> Option<u64> {
    let (end, all) = *samples.last()?;
    let from = samples.iter().find(|(t, _)| *t >= end / 4)?;
    let seconds = (end - from.0).as_secs_f64();
    let bytes = all.checked_sub(from.1)?;
    (seconds > 0.1 && bytes > 0)
        .then(|| ((bytes as f64 * 8.0 / seconds / 1e6).round() as u64).max(1))
}

/// The downloads; they end with it.
struct Parts(Vec<Child>);

impl Drop for Parts {
    fn drop(&mut self) {
        for c in &mut self.0 {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn measure() -> Result<u64, Fail> {
    crate::clock::ready_for_download(Duration::from_secs(10));
    let sums = curl(&["--max-time", "15", "--max-filesize", "65536"])
        .arg(format!("{UPDATES}SHA256SUMS"))
        .output()
        .map_err(|e| {
            eprintln!("alpd: speed test: {e}");
            failed()
        })?;
    if !sums.status.success() {
        // 6 and 7: no name or no connection. 28: no answer in time.
        return Err(match sums.status.code() {
            Some(6 | 7 | 28 | 35) => offline(),
            _ => failed(),
        });
    }
    let text = String::from_utf8_lossy(&sums.stdout);
    let url = format!("{UPDATES}{}", biggest(&text).ok_or_else(failed)?);

    let bytes = Arc::new(AtomicU64::new(0));
    let part = MOST / PARTS;
    let mut all = Parts(Vec::new());
    for i in 0..PARTS {
        let range = format!("{}-{}", i * part, (i + 1) * part - 1);
        // Fewer parts would measure less than the line can do.
        let not_begun = |e: std::io::Error| {
            eprintln!("alpd: speed test: {e}");
            failed()
        };
        let mut child = curl(&["--max-time", "20", "--range", &range, "--output", "-"])
            .arg(&url)
            .stdout(Stdio::piped())
            .spawn()
            .map_err(not_begun)?;
        let out = child.stdout.take();
        all.0.push(child);
        if let Some(out) = out {
            let bytes = Arc::clone(&bytes);
            // A server that ignores the range would send the whole file.
            let mut out = out.take(part);
            std::thread::Builder::new()
                .spawn(move || {
                    let mut b = vec![0u8; 1 << 16];
                    while let Ok(n) = out.read(&mut b)
                        && n > 0
                    {
                        bytes.fetch_add(n as u64, Ordering::Relaxed);
                    }
                })
                .map_err(not_begun)?;
        }
    }
    let start = Instant::now();
    // The clock runs from the first byte: finding the server is no speed.
    let mut first = None;
    let mut samples = Vec::new();
    while start.elapsed() < LONGEST + Duration::from_secs(8) {
        // Often: on a fast line a part is through within a second.
        std::thread::sleep(Duration::from_millis(25));
        let ended = all.0.iter_mut().find_map(|c| c.try_wait().ok().flatten());
        let n = bytes.load(Ordering::Relaxed);
        if n > 0 {
            let t = first.get_or_insert_with(Instant::now).elapsed();
            samples.push((t, n));
            if t >= LONGEST || n >= MOST {
                break;
            }
        }
        // One part is through: from here on the line is not full.
        match ended.map(|s| s.code()) {
            // 23: it had more to say than its part.
            Some(Some(0 | 23)) => break,
            Some(Some(6 | 7 | 28 | 35)) if first.is_none() => return Err(offline()),
            // What the others still bring is not the line's speed.
            Some(code) => {
                eprintln!("alpd: speed test: a download ended with {code:?}");
                return Err(failed());
            }
            None => {}
        }
    }
    drop(all);
    mbps(&samples).ok_or_else(|| if first.is_some() { failed() } else { offline() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_name_of_an_update_is_used() {
        let sums = "aa  alp-os_0.2.70.efi\n\
            bb *alp-os_0.2.69_1234-ab.root.raw.xz\n\
            cc  alp-os_0.2.70_45ea-1e.root.raw.xz\n\
            dd  alp-os_0.2.70_76dd.verity.raw.xz\n";
        assert_eq!(biggest(sums), Some("alp-os_0.2.70_45ea-1e.root.raw.xz"));
        for bad in [
            "",
            "aa",
            "aa  other_0.2.root.raw.xz",
            "aa  alp-os_../../x.root.raw.xz",
            "aa  alp-os_1?x=%2F.root.raw.xz",
        ] {
            assert_eq!(biggest(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_slow_start_does_not_count() {
        let s = Duration::from_secs;
        // 1 MB in the first two seconds, then 10 MB a second.
        let samples = [(s(0), 1), (s(2), 1_000_000), (s(8), 61_000_000)];
        assert_eq!(mbps(&samples), Some(80));
        assert_eq!(mbps(&[]), None);
        assert_eq!(mbps(&[(s(0), 5)]), None);
        // It came in one go: too short to say anything.
        assert_eq!(mbps(&[(Duration::from_millis(100), 9)]), None);
        // Hardly anything: 1, not 0.
        assert_eq!(mbps(&[(s(1), 10), (s(4), 1000)]), Some(1));
    }

    /// Downloads for real: `cargo test -p alp-live -- --ignored real_speed`.
    #[test]
    #[ignore = "uses the internet"]
    fn real_speed() {
        assert!(start());
        assert!(!start(), "one at a time");
        while state_json()["running"] == true {
            std::thread::sleep(Duration::from_millis(200));
        }
        let s = state_json();
        println!("{s}");
        assert!(s["mbps"].as_u64().is_some_and(|m| m > 0), "{s}");
    }
}
