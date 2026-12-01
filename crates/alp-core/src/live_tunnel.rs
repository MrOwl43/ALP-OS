// SPDX-License-Identifier: AGPL-3.0-or-later
//! Remote access (ADR 0033, feature `tunnel`): "Reach my archive away from
//! home". alpd only decides whether `alp-tunnel.service` runs and gives it
//! its files; the tunnel itself is a separate program as its own user with
//! no rights (`tunnel/alp-tunnel`), which can reach only the tunnel door
//! (nginx on 127.0.0.1:8414, always demanding a paired phone's
//! certificate).
//!
//! Files (ADR 0033 §7, §8): in the index, `tls/tunnel.key` (made by
//! `alp-live-tls`) and `tls/tunnel.relay` (the relay address, signed into
//! the identity); while the switch is on, in `/run/alp/tunnel` (0750
//! root:alp-tunnel, read-only to the service): `home.key` (the key's 32-byte
//! seed), `allow` (written with nginx's allowlist, `pairing::write_map`) and
//! `env` (the relay). The service writes only `/run/alp-tunnel/status.json`.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::immich::TLS_DIR;
use alp_live::pairing;
use serde_json::{Value, json};

pub const UNIT: &str = "alp-tunnel.service";
const UNIT_FILE: &str = "/usr/lib/systemd/system/alp-tunnel.service";
const BIN: &str = "/usr/bin/alp-tunnel";
const STATUS: &str = "/run/alp-tunnel/status.json";
/// Our relay (owner DECISION 1, `docs/DECISIONS-NEEDED.md` item 11): none
/// yet, so a family's own relay must be set before the switch turns on.
pub const DEFAULT_RELAY: Option<&str> = None;
/// The longest relay address kept.
const RELAY_MAX: usize = 200;

/// One start or stop at a time.
static TURN: Mutex<()> = Mutex::new(());

/// The feature is offered only when the image carries the unit and program.
pub fn available() -> bool {
    Path::new(UNIT_FILE).exists() && Path::new(BIN).exists()
}

/// A relay address alpd keeps: `https://` and a host, from a small set of
/// characters (the same set `alp-live-tls` re-checks before signing).
pub fn relay_ok(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', ':']).next().unwrap_or("");
    s.len() <= RELAY_MAX
        && !host.is_empty()
        && !host.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:/_-".contains(&b))
}

/// The relay the family set, kept in the index; `None` when none was set.
pub fn stored_relay() -> Option<String> {
    let s = fs::read_to_string(Path::new(TLS_DIR).join("tunnel.relay")).ok()?;
    let s = s.trim().to_string();
    relay_ok(&s).then_some(s)
}

/// The relay the tunnel uses: the family's own, else ours.
pub fn relay() -> Option<String> {
    stored_relay().or_else(|| DEFAULT_RELAY.map(str::to_string))
}

/// Keep a new relay address (`""`: back to ours) and have `alp-live-tls`
/// sign it into the identity (a new tunnel `seq`, ADR 0033 §13).
pub fn set_relay(url: &str, addresses: &[String]) -> Result<(), Fail> {
    let path = Path::new(TLS_DIR).join("tunnel.relay");
    let failed = |e: std::io::Error| {
        eprintln!("alpd: tunnel: relay not saved: {}", e.kind());
        Fail::new(
            "tunnel.failed",
            "The relay address was not saved. Please try again.",
        )
    };
    if url.is_empty() {
        if path.exists() {
            fs::remove_file(&path).map_err(failed)?;
        }
    } else {
        if !relay_ok(url) {
            return Err(Fail::new(
                "tunnel.relay",
                "The relay address must start with https:// and name a server.",
            ));
        }
        let tmp = path.with_extension("relay.new");
        fs::write(&tmp, format!("{url}\n"))
            .and_then(|()| fs::File::open(&tmp).and_then(|f| f.sync_all()))
            .and_then(|()| fs::rename(&tmp, &path))
            .map_err(failed)?;
    }
    alp_live::immich::certificate_for(addresses).map_err(|e| Fail::new("tunnel.failed", e.message))
}

/// The 32-byte seed of the home's tunnel key, read by OpenSSL from its
/// PKCS#8 file (the last 32 bytes of an Ed25519 private key's DER).
fn home_seed() -> Result<Vec<u8>, Fail> {
    let failed = || Fail::new("tunnel.failed", "Remote access could not start.");
    let out = Command::new("openssl")
        .args(["pkey", "-outform", "DER", "-in"])
        .arg(Path::new(TLS_DIR).join("tunnel.key"))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| failed())?;
    if !out.status.success() || out.stdout.len() < 48 {
        eprintln!("alpd: tunnel: the tunnel key cannot be read");
        return Err(failed());
    }
    Ok(out.stdout[out.stdout.len() - 32..].to_vec())
}

/// Start the service with its files (the switch is on and the index open).
pub fn start() -> Result<(), Fail> {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(relay) = relay() else {
        return Err(no_relay());
    };
    let failed = |what: &str, e: std::io::Error| {
        eprintln!("alpd: tunnel: {what}: {}", e.kind());
        Fail::new("tunnel.failed", "Remote access could not start.")
    };
    let mut seed = home_seed()?;
    let w = pairing::write_tunnel_file("home.key", &seed);
    seed.fill(0);
    w.map_err(|e| failed("key", e))?;
    pairing::write_map().map_err(|e| Fail::new("tunnel.failed", e.message))?;
    pairing::write_tunnel_file("env", format!("ALP_TUNNEL_RELAY={relay}\n").as_bytes())
        .map_err(|e| failed("env", e))?;
    if unit_active() {
        // A new relay or key: a restart reads both again.
        run_bounded("systemctl", &["restart", UNIT], 20);
    } else {
        run_bounded("systemctl", &["start", UNIT], 20);
    }
    if !unit_active() {
        stop_locked();
        return Err(Fail::new(
            "tunnel.failed",
            "Remote access could not start. Check the relay address.",
        ));
    }
    eprintln!("alpd: tunnel: started");
    Ok(())
}

/// Stop the service and take its key away.
pub fn stop() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    stop_locked();
}

fn stop_locked() {
    if unit_active() && !run_bounded("systemctl", &["stop", UNIT], 20) {
        let _ = run_bounded("systemctl", &["kill", "--signal=SIGKILL", UNIT], 5);
    }
    let _ = fs::remove_file(Path::new(pairing::TUNNEL_RUN).join("home.key"));
}

/// Keep the service in line with the switch and the index (alpd's watcher,
/// every few seconds): on only with the switch on and the index open.
pub fn reconcile(switch_on: bool, index_open: bool) {
    if !available() {
        return;
    }
    let want = switch_on && index_open && relay().is_some();
    let active = unit_active();
    if want && !active {
        if let Err(e) = start() {
            eprintln!("alpd: tunnel: {}", e.message);
        }
    } else if !want && active {
        stop();
        eprintln!("alpd: tunnel: stopped");
    }
}

pub fn no_relay() -> Fail {
    Fail::new(
        "tunnel.no_relay",
        "Remote access needs a relay address. Enter your own relay under Advanced.",
    )
}

/// `state.tunnel` (`locked`: only whether it is on and its status).
pub fn state_json(switch_on: bool, locked: bool) -> Value {
    let status = if !switch_on || !unit_active_cached() {
        json!({"state": "off", "phones": 0})
    } else {
        read_status()
    };
    if locked {
        return json!({"on": switch_on, "status": status["state"]});
    }
    json!({
        "on": switch_on,
        "relay": stored_relay().unwrap_or_default(),
        "default_relay": DEFAULT_RELAY.is_some(),
        "status": status["state"],
        "phones": status["phones"],
    })
}

/// What the service wrote; a file that is missing or odd reads as
/// "starting" (the service writes it within seconds).
fn read_status() -> Value {
    let v: Value = fs::read_to_string(STATUS)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let state = v["state"]
        .as_str()
        .filter(|s| ["starting", "online", "relay_unreachable"].contains(s))
        .unwrap_or("starting");
    json!({"state": state, "phones": v["phones"].as_u64().unwrap_or(0)})
}

fn unit_active() -> bool {
    run_bounded("systemctl", &["is-active", "--quiet", UNIT], 5)
}

/// The state is asked for often; `systemctl is-active` at most every 2 s.
fn unit_active_cached() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut l = LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((t, v)) = *l
        && t.elapsed() < Duration::from_secs(2)
    {
        return v;
    }
    let v = available() && unit_active();
    *l = Some((Instant::now(), v));
    v
}

/// Run a command for at most `secs`; true when it ended well in time.
fn run_bounded(cmd: &str, args: &[&str], secs: u64) -> bool {
    let Ok(mut child) = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let t = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return s.success(),
            Ok(None) if t.elapsed() < Duration::from_secs(secs) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_relays_with_plain_characters() {
        assert!(relay_ok("https://relay.example.org/"));
        assert!(relay_ok("https://relay.example.org:8443"));
        assert!(relay_ok("https://10.0.0.5"));
        assert!(!relay_ok("http://relay.example.org/"));
        assert!(!relay_ok("https://"));
        assert!(!relay_ok("https:///x"));
        assert!(!relay_ok("https://.example.org"));
        assert!(!relay_ok("https://x.example.org/\"a"));
        assert!(!relay_ok("https://x.example.org/ a"));
        assert!(!relay_ok("https://x.example.org/\na"));
        assert!(!relay_ok(&format!("https://{}", "a".repeat(RELAY_MAX))));
    }

    #[test]
    fn a_missing_status_reads_as_starting() {
        let v = read_status();
        assert_eq!(v["state"], "starting");
        assert_eq!(v["phones"], 0);
    }

    #[test]
    fn switched_off_is_off_without_asking_systemd() {
        assert_eq!(state_json(false, false)["status"], "off");
        let l = state_json(false, true);
        assert_eq!(l, json!({"on": false, "status": "off"}));
    }
}
