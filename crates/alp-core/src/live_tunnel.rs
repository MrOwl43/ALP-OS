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
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::immich::TLS_DIR;
use alp_live::pairing;
use serde_json::{Value, json};

pub const UNIT: &str = "alp-tunnel.service";
const UNIT_FILE: &str = "/usr/lib/systemd/system/alp-tunnel.service";
const BIN: &str = "/usr/bin/alp-tunnel";
const STATUS: &str = "/run/alp-tunnel/status.json";
/// A few words and a number.
const STATUS_MOST: u64 = 4096;
/// Our relay (owner DECISION 1, `docs/DECISIONS-NEEDED.md` item 11): none
/// yet, so a family's own relay must be set before the switch turns on.
pub const DEFAULT_RELAY: Option<&str> = None;

/// One start or stop at a time.
static TURN: Mutex<()> = Mutex::new(());

/// The feature is offered only when the image carries the unit and program.
pub fn available() -> bool {
    Path::new(UNIT_FILE).exists() && Path::new(BIN).exists()
}

/// A relay address alpd keeps (see [`alp_live::prefs::relay_ok`]).
pub fn relay_ok(s: &str) -> bool {
    alp_live::prefs::relay_ok(s)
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
    // One at a time: the file, and the identity that names it (audit K009-11).
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
                "The relay address must start with https:// and then a name, like https://relay.example.",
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

/// How long a successful relay check stays good for turning remote access on.
const CHECK_VALID: Duration = Duration::from_secs(15 * 60);
/// The relay check gives up after this long (`alp-tunnel --check-relay`
/// waits 10 s for the relay's answer itself).
const CHECK_LIMIT_SECS: u64 = 20;

/// The last relay that passed [`check_relay`], and when.
static CHECKED: Mutex<Option<(String, Instant)>> = Mutex::new(None);

/// True when `url` passed the relay check in the last 15 minutes.
pub fn was_checked(url: &str) -> bool {
    CHECKED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|(u, t)| u == url && t.elapsed() < CHECK_VALID)
}

/// "Check Relay": is `url` an ALPArchive relay that answers? The strictest
/// check the tunnel client can do: `alp-tunnel --check-relay` (as the user
/// `alp-tunnel`, no rights) makes the real iroh relay connection (TLS to the
/// address, the relay's websocket upgrade and its client handshake, with a
/// throwaway key) and succeeds only when the relay accepts it. A web server
/// that is no relay, a wrong port or a name that does not answer all fail.
/// The address is only used when it passes [`relay_ok`]; the result is kept
/// so that turning remote access on requires a relay that passed.
pub fn check_relay(url: &str) -> Result<(), Fail> {
    use std::os::unix::process::CommandExt;
    if !relay_ok(url) {
        return Err(Fail::new(
            "tunnel.relay",
            "The relay address must start with https:// and then a name, like https://relay.example.",
        ));
    }
    if !available() {
        return Err(Fail::new(
            "tunnel.failed",
            "This system has no remote access.",
        ));
    }
    let child = Command::new(BIN)
        .arg("--check-relay")
        .env_clear()
        .env("ALP_TUNNEL_RELAY", url)
        // The user alp-tunnel has the same number as its group.
        .uid(pairing::TUNNEL_GID)
        .gid(pairing::TUNNEL_GID)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let ok = child.is_ok_and(|c| wait_bounded(c, CHECK_LIMIT_SECS));
    if !ok {
        return Err(Fail::new(
            "tunnel.relay_unreachable",
            "That address is not an ALPArchive relay that answers.",
        ));
    }
    *CHECKED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some((url.to_string(), Instant::now()));
    Ok(())
}

/// PKCS#8 v1 of an Ed25519 private key is exactly this 16-byte header and
/// the 32-byte seed (RFC 8410 section 7); anything else is refused.
const ED25519_PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

/// The 32-byte seed of the home's tunnel key, from OpenSSL's DER of the key
/// file (`alp-live-tls` makes it, like K_id; alpd only copies the seed to the
/// service, ADR 0033 §7). Every copy is wiped when dropped.
fn home_seed() -> Result<zeroize::Zeroizing<Vec<u8>>, Fail> {
    let failed = || Fail::new("tunnel.failed", "Remote access could not start.");
    let out = Command::new("openssl")
        .args(["pkey", "-outform", "DER", "-in"])
        .arg(Path::new(TLS_DIR).join("tunnel.key"))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| failed())?;
    let der = zeroize::Zeroizing::new(out.stdout);
    seed_of(out.status.success(), &der).ok_or_else(|| {
        eprintln!("alpd: tunnel: the tunnel key cannot be read");
        failed()
    })
}

fn seed_of(ok: bool, der: &[u8]) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    (ok && der.len() == 48 && der[..16] == ED25519_PKCS8_PREFIX)
        .then(|| zeroize::Zeroizing::new(der[16..].to_vec()))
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
    let seed = home_seed()?;
    pairing::write_tunnel_file("home.key", &seed).map_err(|e| failed("key", e))?;
    drop(seed);
    pairing::write_map().map_err(|e| Fail::new("tunnel.failed", e.message))?;
    pairing::write_tunnel_file("env", format!("ALP_TUNNEL_RELAY={relay}\n").as_bytes())
        .map_err(|e| failed("env", e))?;
    // A new relay or key: a restart reads both again. It also starts a
    // service that is off, and one that still runs after a failed restart
    // has the old ones (audit K009-09).
    let took = run_bounded("systemctl", &["restart", UNIT], 20);
    if !took || !unit_active() {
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
    // Asked for in any case: a question that was not answered does not say
    // that it is off.
    if !run_bounded("systemctl", &["stop", UNIT], 20) {
        let _ = run_bounded("systemctl", &["kill", "--signal=SIGKILL", UNIT], 5);
    }
    let _ = fs::remove_file(Path::new(pairing::TUNNEL_RUN).join("home.key"));
}

/// Keep the service in line with the switch and the index (alpd's watcher,
/// every few seconds): on only with the switch on and the index open.
pub fn reconcile(switch_on: bool, index_open: bool) {
    // After a failed start, wait before trying again (1, 2, 4 ... 30 minutes)
    // instead of restarting the unit every 10 s.
    static BACKOFF: Mutex<(Option<Instant>, u32)> = Mutex::new((None, 0));
    // The relay the wait and the failure are about (audit K009-10).
    static ABOUT: Mutex<Option<String>> = Mutex::new(None);
    if !available() {
        return;
    }
    let to = relay().filter(|_| switch_on && index_open);
    let want = to.is_some();
    let mut b = BACKOFF
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    {
        let mut about = ABOUT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *about != to {
            *about = to;
            *b = (None, 0);
            START_FAILED.store(false, Ordering::Relaxed);
        }
    }
    let active = unit_active();
    if want && !active {
        if b.0.is_some_and(|t| Instant::now() < t) {
            return;
        }
        if let Err(e) = start() {
            START_FAILED.store(true, Ordering::Relaxed);
            eprintln!("alpd: tunnel: {}", e.message);
            let minutes = 1u64 << b.1.min(5);
            b.0 = Some(Instant::now() + Duration::from_secs(60 * minutes.min(30)));
            b.1 += 1;
        } else {
            START_FAILED.store(false, Ordering::Relaxed);
            *b = (None, 0);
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

/// Whether the last try to start the service failed (the watcher waits
/// before it tries again): then "starting" would never end.
static START_FAILED: AtomicBool = AtomicBool::new(false);

/// What `state.tunnel.status` says. With the switch on this never reads
/// "off" (the switch and its text must agree, also right after a restart):
/// `locked` while the archive's index is closed (the service starts when it
/// opens), `no_relay` when no relay address is saved, `relay_unreachable`
/// after a failed start, else `starting`.
pub fn status_of(
    switch_on: bool,
    running: bool,
    index_open: bool,
    has_relay: bool,
    start_failed: bool,
    written: &str,
) -> &'static str {
    if !switch_on {
        "off"
    } else if running {
        match written {
            "online" => "online",
            "relay_unreachable" => "relay_unreachable",
            _ => "starting",
        }
    } else if !index_open {
        "locked"
    } else if !has_relay {
        "no_relay"
    } else if start_failed {
        "relay_unreachable"
    } else {
        "starting"
    }
}

/// `state.tunnel` (`locked`: only whether it is on and its status).
/// `kept_relay`: the address kept next to the preferences, shown while the
/// index (and so the signed copy) is still closed after a restart.
pub fn state_json(switch_on: bool, locked: bool, index_open: bool, kept_relay: &str) -> Value {
    let running = switch_on && unit_active_cached();
    let written = if running {
        read_status()
    } else {
        json!({"state": "off", "phones": 0})
    };
    let relay = stored_relay().unwrap_or_else(|| kept_relay.to_string());
    let status = status_of(
        switch_on,
        running,
        index_open,
        !relay.is_empty() || DEFAULT_RELAY.is_some(),
        START_FAILED.load(Ordering::Relaxed),
        written["state"].as_str().unwrap_or("off"),
    );
    if locked {
        return json!({"on": switch_on, "status": status});
    }
    json!({
        "on": switch_on,
        "relay": relay,
        "default_relay": DEFAULT_RELAY.is_some(),
        "status": status,
        "phones": written["phones"],
    })
}

/// What the service wrote; a file that is missing or odd reads as
/// "starting" (the service writes it within seconds).
fn read_status() -> Value {
    let mut t = String::new();
    let v: Value = fs::File::open(STATUS)
        .and_then(|f| f.take(STATUS_MOST).read_to_string(&mut t))
        .ok()
        .and_then(|_| serde_json::from_str(&t).ok())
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
    if let Some((t, v)) = *l {
        if t.elapsed() < Duration::from_secs(2) {
            return v;
        }
        // Who asks meanwhile gets the last answer: systemd can take seconds.
        *l = Some((Instant::now(), v));
        drop(l);
        let v = available() && unit_active();
        *LAST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((Instant::now(), v));
        return v;
    }
    let v = available() && unit_active();
    *l = Some((Instant::now(), v));
    v
}

/// Run a command for at most `secs`; true when it ended well in time.
fn run_bounded(cmd: &str, args: &[&str], secs: u64) -> bool {
    Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .is_ok_and(|c| wait_bounded(c, secs))
}

/// Wait for `child` at most `secs` (then kill it); true when it succeeded.
fn wait_bounded(mut child: std::process::Child, secs: u64) -> bool {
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
        assert!(!relay_ok(&format!(
            "https://{}",
            "a".repeat(alp_live::prefs::RELAY_MAX)
        )));
    }

    #[test]
    fn only_a_plain_ed25519_key_gives_a_seed() {
        let mut der = ED25519_PKCS8_PREFIX.to_vec();
        der.extend(1..=32u8);
        assert_eq!(
            seed_of(true, &der).unwrap().as_slice(),
            (1..=32u8).collect::<Vec<_>>()
        );
        assert!(seed_of(false, &der).is_none());
        // PKCS#8 v2 (with the public key appended) or another key type: refused.
        let mut longer = der.clone();
        longer.extend([0u8; 35]);
        assert!(seed_of(true, &longer).is_none());
        let mut other = der.clone();
        other[11] = 0x71; // Ed448's OID ends 0x71
        assert!(seed_of(true, &other).is_none());
    }

    #[test]
    fn a_missing_status_reads_as_starting() {
        let v = read_status();
        assert_eq!(v["state"], "starting");
        assert_eq!(v["phones"], 0);
    }

    #[test]
    fn switched_off_is_off_without_asking_systemd() {
        assert_eq!(state_json(false, false, true, "")["status"], "off");
        let l = state_json(false, true, true, "");
        assert_eq!(l, json!({"on": false, "status": "off"}));
    }

    #[test]
    fn a_relay_check_needs_a_plausible_address_and_is_remembered() {
        for bad in [
            "",
            "relay.example.org",
            "http://relay.example.org",
            "https://",
        ] {
            assert_eq!(check_relay(bad).unwrap_err().key, "tunnel.relay", "{bad}");
        }
        // No program in the test environment: an answer, never a pass.
        assert!(check_relay("https://relay.example.org").is_err());
        assert!(!was_checked("https://relay.example.org"));
        *CHECKED.lock().unwrap() = Some(("https://r.example".into(), Instant::now()));
        assert!(was_checked("https://r.example"));
        assert!(!was_checked("https://other.example"));
        *CHECKED.lock().unwrap() = Some((
            "https://r.example".into(),
            Instant::now() - CHECK_VALID - Duration::from_secs(1),
        ));
        assert!(!was_checked("https://r.example"));
        *CHECKED.lock().unwrap() = None;
    }

    #[test]
    fn the_switch_on_never_reads_off() {
        // (switch, running, index open, relay, start failed, written)
        let s = |on, run, open, relay, failed, w| status_of(on, run, open, relay, failed, w);
        assert_eq!(s(false, true, true, true, false, "online"), "off");
        // After a restart: on, nothing running yet, the index still closed.
        assert_eq!(s(true, false, false, true, false, "off"), "locked");
        assert_eq!(s(true, false, true, false, false, "off"), "no_relay");
        assert_eq!(s(true, false, true, true, true, "off"), "relay_unreachable");
        assert_eq!(s(true, false, true, true, false, "off"), "starting");
        assert_eq!(s(true, true, true, true, false, "online"), "online");
        assert_eq!(s(true, true, true, true, false, "starting"), "starting");
        assert_eq!(
            s(true, true, true, true, false, "relay_unreachable"),
            "relay_unreachable"
        );
    }

    #[test]
    fn a_kept_relay_shows_while_the_index_is_closed() {
        // The index file is not there (no archive open): the address kept
        // next to the preferences is what the screen reads back.
        let v = state_json(true, false, false, "https://relay.example.org/");
        assert_eq!(v["relay"], "https://relay.example.org/");
        assert_eq!(v["status"], "locked");
        assert_eq!(v["on"], true);
    }
}
