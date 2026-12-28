// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Network (spec block 9, ADR 0045): automatic (DHCP) or a fixed
//! IPv4 address, and the DNS servers. The checks and the networkd files are
//! in `alp-network`; this is the console API around them.
//!
//! A change asks for the ALP-OS Password, is applied at once and goes back
//! by itself after [`Net::revert_after`] unless "Keep" comes first. Only a
//! kept change is written to the stored file, so a restart (of alpd or the
//! computer) in the waiting time also goes back: at start the runtime files
//! are written again from the stored settings ([`Live::restore_network`]).
//!
//! Routes (all behind the console sign-in):
//! - `GET network/settings`: the kept settings, the port a fixed address
//!   applies to, its address now (to fill the form) and a waiting change;
//! - `POST network/settings {password, mode, address, prefix, gateway, dns}`;
//! - `POST network/settings/keep`, `POST network/settings/revert`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::{archive, index, live};
use alp_network::{Ipv4, Mac, Settings};
use serde_json::{Value, json};

use super::{Live, body, lock, password_field};
use crate::console::{Request, Response};

/// How long a new network setting waits for "Keep": enough to check from a
/// phone that the archive still answers.
const REVERT_AFTER: Duration = Duration::from_secs(120);

static SERIAL: AtomicU64 = AtomicU64::new(0);

/// A network change waiting for `network/settings/keep`.
#[derive(Debug, Clone)]
struct Pending {
    /// Tells the revert timer whether its change is still the waiting one.
    serial: u64,
    back: Settings,
    new: Settings,
    until: Instant,
}

/// A network port and its hardware address.
pub(super) type PortMac = (live::Port, Mac);

/// The network part of [`Live`].
///
/// Locks: `change` serializes every change of networkd's files (apply,
/// keep, undo, the timer, start) and may be held over slow work
/// (`networkctl reload`, a write to the stick). `pending` and `confirmed`
/// are only held for a moment, so reading the state never waits for
/// networkd. Order: `change`, then `pending`, then `confirmed`.
pub(super) struct Net {
    change: Mutex<()>,
    /// The kept settings (the stored file, read at start).
    confirmed: Mutex<Settings>,
    pending: Mutex<Option<Pending>>,
    /// Files were written but networkd has not read them yet (a reload
    /// failed): the next [`Net::set`] reloads even when the files match.
    reload_owed: AtomicBool,
    stored: PathBuf,
    run_dir: PathBuf,
    /// Asks networkd to read its files again (replaced in unit tests).
    reload: fn() -> Result<(), String>,
    /// The ports with their hardware addresses (replaced in unit tests).
    ports: fn() -> Vec<PortMac>,
    revert_after: Duration,
}

impl Net {
    pub(super) fn new() -> Self {
        let stored = PathBuf::from(alp_network::STORED);
        Self {
            change: Mutex::new(()),
            confirmed: Mutex::new(load(&stored)),
            pending: Mutex::new(None),
            reload_owed: AtomicBool::new(false),
            stored,
            run_dir: alp_network::RUN_DIR.into(),
            reload: networkctl_reload,
            ports: ports_with_mac,
            revert_after: REVERT_AFTER,
        }
    }

    /// For unit tests: files in a temporary folder, no networkd.
    #[cfg(test)]
    pub(super) fn for_test(name: &str, ports: fn() -> Vec<PortMac>) -> Self {
        let d = std::env::temp_dir().join(format!("alpd-net-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Self {
            change: Mutex::new(()),
            confirmed: Mutex::new(Settings::default()),
            pending: Mutex::new(None),
            reload_owed: AtomicBool::new(false),
            stored: d.join("network.json"),
            run_dir: d.join("run"),
            reload: || Ok(()),
            ports,
            revert_after: Duration::from_millis(300),
        }
    }

    /// Seconds left for a waiting change, for `state.network`.
    pub(super) fn pending_seconds(&self) -> Option<u64> {
        lock(&self.pending)
            .as_ref()
            .map(|p| p.until.saturating_duration_since(Instant::now()).as_secs())
    }

    /// Which change waits: Keep and Undo name it.
    pub(super) fn pending_change(&self) -> Option<u64> {
        lock(&self.pending).as_ref().map(|p| p.serial)
    }

    /// `"dhcp"` or `"manual"` (the kept setting), for `state.network`.
    pub(super) fn mode(&self) -> &'static str {
        match lock(&self.confirmed).ipv4 {
            Ipv4::Dhcp => "dhcp",
            Ipv4::Manual(_) => "manual",
        }
    }

    /// Writes networkd's files for `s` and lets networkd read them. The
    /// caller holds `change`.
    fn set(&self, s: &Settings) -> Result<(), Fail> {
        let failed = || {
            Fail::new(
                "network.failed",
                "The network setting could not be applied. Please try again.",
            )
        };
        let changed = alp_network::write(&self.run_dir, s).map_err(|e| {
            // Some files may be new already: networkd must read them once
            // they are right.
            self.reload_owed.store(true, Ordering::SeqCst);
            eprintln!("alpd: network files not written: {e}");
            failed()
        })?;
        if changed || self.reload_owed.load(Ordering::SeqCst) {
            self.reload_owed.store(true, Ordering::SeqCst);
            (self.reload)().map_err(|e| {
                eprintln!("alpd: networkd did not reload: {e}");
                failed()
            })?;
            self.reload_owed.store(false, Ordering::SeqCst);
        }
        Ok(())
    }
}

fn load(path: &Path) -> Settings {
    alp_network::load(path).unwrap_or_else(|e| {
        eprintln!("alpd: network settings not used (automatic instead): {e}");
        Settings::default()
    })
}

/// At most this long: the way back starts only after the answer, and a
/// networkctl that hangs must not keep it from starting (audit K004-01).
const RELOAD_SECS: u64 = 20;

fn networkctl_reload() -> Result<(), String> {
    // What it says goes to the journal (its errors are alpd's own).
    if super::bounded("networkctl", &["reload"], RELOAD_SECS) {
        Ok(())
    } else {
        Err(format!("networkctl failed or took over {RELOAD_SECS} s"))
    }
}

fn ports_with_mac() -> Vec<PortMac> {
    let sys = Path::new("/sys/class/net");
    live::ports()
        .into_iter()
        .filter_map(|p| Mac::of_port(sys, &p.name).map(|m| (p, m)))
        .collect()
}

/// The port a fixed address applies to: the one of the kept fixed address
/// while it is plugged in; else the port that carries the connection now
/// (wired before Wi-Fi), else one with a cable, else any wired port. The
/// advanced settings (a later version) will let the person choose.
fn pick_port<'a>(kept: &Settings, ports: &'a [PortMac]) -> Option<&'a PortMac> {
    if let Ipv4::Manual(m) = kept.ipv4
        && let Some(p) = ports.iter().find(|(_, mac)| *mac == m.port)
    {
        return Some(p);
    }
    ports
        .iter()
        .min_by_key(|(p, _)| match (p.address.is_some(), p.carrier, p.wifi) {
            (true, _, false) => 0,
            (true, _, true) => 1,
            (false, true, false) => 2,
            (false, true, true) => 3,
            (false, false, false) => 4,
            (false, false, true) => 5,
        })
}

/// `{address, prefix, gateway}` of `port` now, from `ip -j` (to fill the
/// form when switching to manual); nulls when unknown.
fn current(port: &str) -> Value {
    let ip = |args: &[&str]| {
        Command::new("ip")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    current_from_ip(
        &ip(&["-j", "-4", "addr", "show", "dev", port, "scope", "global"]),
        &ip(&["-j", "-4", "route", "show", "default", "dev", port]),
    )
}

/// [`current`]'s parser, pure.
fn current_from_ip(addr: &str, route: &str) -> Value {
    let addr: Value = serde_json::from_str(addr).unwrap_or(Value::Null);
    let route: Value = serde_json::from_str(route).unwrap_or(Value::Null);
    let info = addr
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|l| l["addr_info"].as_array().into_iter().flatten())
        .find(|a| a["family"] == "inet" && a["local"].is_string());
    let gateway = route
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|r| r["gateway"].as_str());
    json!({
        "address": info.map(|a| a["local"].clone()),
        "prefix": info.map(|a| a["prefixlen"].clone()),
        "gateway": gateway,
    })
}

/// Is an answer (`change` in it, from `network/settings`) about this change?
/// One that names none is about whichever waits (audit K004-02).
fn is_about(b: &Value, p: &Pending) -> bool {
    b.get("change")
        .and_then(Value::as_u64)
        .is_none_or(|c| c == p.serial)
}

fn no_pending() -> Fail {
    Fail::new("network.no_pending", "There is no network setting waiting.")
}

impl Live {
    /// At start: networkd's files from the kept settings. This also takes
    /// back a change that was not kept before alpd or the computer
    /// restarted.
    pub fn restore_network(self: &Arc<Self>) {
        let _change = lock(&self.net.change);
        let kept = lock(&self.net.confirmed).clone();
        if let Err(e) = self.net.set(&kept) {
            eprintln!("alpd: network settings not restored: {}", e.message);
            let me = Arc::clone(self);
            std::thread::spawn(move || me.net_restore_again());
        }
    }

    /// The way back at start failed: again, further apart each time, until
    /// it worked or somebody made another change (audit K004-08).
    fn net_restore_again(&self) {
        let mut wait = Duration::from_secs(5);
        while wait < Duration::from_secs(600) {
            std::thread::sleep(wait);
            wait *= 2;
            let _change = lock(&self.net.change);
            if lock(&self.net.pending).is_some() {
                return;
            }
            let kept = lock(&self.net.confirmed).clone();
            if self.net.set(&kept).is_ok() {
                eprintln!("alpd: network settings restored after all");
                return;
            }
        }
    }

    /// `GET network/settings`.
    pub(super) fn net_settings(&self) -> Result<Response, Fail> {
        // Both at one moment, as Keep changes them (audit K004-11).
        let (waiting, kept) = {
            let p = lock(&self.net.pending);
            (p.clone(), lock(&self.net.confirmed).clone())
        };
        let ports = (self.net.ports)();
        let port = pick_port(&kept, &ports);
        let pending = waiting.as_ref().map(|p| {
            json!({
                "change": p.serial,
                "settings": alp_network::to_json(&p.new),
                "seconds_left": p.until.saturating_duration_since(Instant::now()).as_secs(),
            })
        });
        Ok(Response::json(
            200,
            &json!({
                "settings": alp_network::to_json(&kept),
                "port": port.map(|(p, mac)| json!({
                    "name": p.name, "kind": if p.wifi { "wifi" } else { "wired" },
                    "mac": mac.to_string(), "address": p.address,
                })),
                "current": port.map_or_else(
                    || json!({"address": null, "prefix": null, "gateway": null}),
                    |(p, _)| if self.require_index { current(&p.name) } else { current_from_ip("", "") },
                ),
                "pending": pending,
                "revert_after": self.net.revert_after.as_secs(),
            }),
        ))
    }

    /// `POST network/settings`: check, apply, and go back by itself unless
    /// kept in time.
    pub(super) fn net_apply(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        // The ALP-OS Password, where one exists (protection level 1 and
        // first start have none: the console is open to anyone there).
        if !self.require_index || (index::lock_state() != "setup" && index::protection() != "none")
        {
            let pw = password_field(req)?;
            self.check_password(&pw)?;
        }
        let change = lock(&self.net.change);
        if lock(&self.net.pending).is_some() {
            return Err(Fail::new(
                "network.busy",
                "Another network setting is waiting for your answer.",
            ));
        }
        let back = lock(&self.net.confirmed).clone();
        let ports = (self.net.ports)();
        let port = pick_port(&back, &ports).map(|(_, m)| *m);
        let new = alp_network::parse_request(&b, port).map_err(|e| {
            let key = match e.field {
                "address" => "network.address",
                "prefix" => "network.prefix",
                "gateway" => "network.gateway",
                "dns" => "network.dns",
                "port" => "network.port",
                _ => "network.mode",
            };
            Fail::new(key, e.message)
        })?;
        if new == back {
            // Still make networkd match the kept settings: this is also the
            // way back when an earlier reload failed (review should-fix 1).
            self.net.set(&back)?;
            return Ok(Response::json(200, &json!({"unchanged": true})));
        }
        let applied = self.net.set(&new);
        if let Err(e) = &applied {
            if self.net.set(&back).is_ok() {
                return Err(e.clone());
            }
            // Neither took: the change stays waiting, so Undo is offered
            // and the timer tries the way back.
            eprintln!("alpd: network setting not applied and not taken back yet");
        } else {
            eprintln!(
                "alpd: network setting applied ({}); waiting for keep",
                alp_network::to_json(&new)["mode"]
            );
        }
        let serial = SERIAL.fetch_add(1, Ordering::SeqCst);
        *lock(&self.net.pending) = Some(Pending {
            serial,
            back,
            new,
            until: Instant::now() + self.net.revert_after,
        });
        drop(change);
        let me = Arc::clone(self);
        std::thread::spawn(move || me.net_timer(serial));
        applied.map(|()| {
            Response::json(
                200,
                &json!({"revert_in": self.net.revert_after.as_secs(), "change": serial}),
            )
        })
    }

    /// Goes back from change `serial` when its time is up and it was not
    /// kept. A failed try is repeated for a minute; after that the change
    /// stays waiting (Undo and Keep stay offered, review should-fix 2) and
    /// the next start writes the kept settings anyway.
    fn net_timer(&self, serial: u64) {
        // Ends with the answer: no thread stays behind for each try.
        super::sleep_while(self.net.revert_after, || {
            lock(&self.net.pending)
                .as_ref()
                .is_some_and(|p| p.serial == serial)
        });
        for attempt in 0..12 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(5));
            }
            let _change = lock(&self.net.change);
            let Some(back) = lock(&self.net.pending)
                .as_ref()
                .filter(|d| d.serial == serial)
                .map(|d| d.back.clone())
            else {
                return;
            };
            if attempt == 0 {
                eprintln!("alpd: network setting not kept; going back");
            }
            if self.net.set(&back).is_ok() {
                *lock(&self.net.pending) = None;
                return;
            }
        }
        eprintln!("alpd: network setting could not go back; Undo stays offered");
    }

    /// `POST network/settings/keep`: keep the new setting, also after a
    /// restart.
    pub(super) fn net_keep(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let _change = lock(&self.net.change);
        let new = lock(&self.net.pending)
            .as_ref()
            .filter(|p| is_about(&b, p))
            .ok_or_else(no_pending)?
            .new
            .clone();
        // The page is on this computer's own screen, so it can be answered
        // also when the address did not work. Kept, it would leave the
        // computer off the network (ADR 0059).
        if let Ipv4::Manual(m) = new.ipv4
            && !(self.net.ports)().iter().any(|(p, mac)| {
                *mac == m.port && p.address.as_deref() == Some(m.address.to_string().as_str())
            })
        {
            return Err(Fail::new(
                "network.no_address",
                "This computer did not get the address. Another device may have it, or the cable is out.",
            ));
        }
        let not_saved = |e: String| {
            eprintln!("alpd: network settings not saved: {e}");
            Fail::new(
                "network.not_saved",
                "The setting was not saved. It goes back by itself in a moment.",
            )
        };
        if self.require_index {
            archive::state_ready().map_err(not_saved)?;
        }
        // What is kept is what networkd runs (nothing to do unless a write
        // or reload failed on the way).
        self.net.set(&new)?;
        alp_network::save(&self.net.stored, &new).map_err(|e| not_saved(e.to_string()))?;
        {
            let mut pending = lock(&self.net.pending);
            *lock(&self.net.confirmed) = new;
            *pending = None;
        }
        eprintln!("alpd: network setting kept");
        Ok(Response::json(200, &json!({})))
    }

    /// `POST network/speed`: starts the internet speed test;
    /// `state.speed_test` says how it goes.
    pub(super) fn speed_test(&self, req: &Request) -> Result<Response, Fail> {
        body(req)?;
        alp_live::speedtest::start();
        Ok(Response::json(200, &json!({})))
    }

    /// `POST network/settings/revert`: go back at once.
    pub(super) fn net_revert(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let _change = lock(&self.net.change);
        let back = lock(&self.net.pending)
            .as_ref()
            .filter(|p| is_about(&b, p))
            .ok_or_else(no_pending)?
            .back
            .clone();
        // The change stays waiting (with its timer) until networkd took
        // the old setting.
        self.net.set(&back)?;
        *lock(&self.net.pending) = None;
        Ok(Response::json(200, &json!({})))
    }
}

/// The ports unit tests see: one wired port with an address.
#[cfg(test)]
pub(super) fn test_ports() -> Vec<PortMac> {
    vec![(
        live::Port {
            name: "enp1s0".into(),
            wifi: false,
            carrier: true,
            address: Some("192.168.1.8".into()),
        },
        Mac([0x52, 0x54, 0x00, 0x00, 0x00, 0x01]),
    )]
}

#[cfg(test)]
mod tests {
    /// Owner decision 2026-12-15: "Delete everything" forgets the network
    /// settings, so the next start is automatic again.
    #[test]
    fn a_reset_forgets_the_network_settings() {
        let forgets: Vec<String> = alp_live::archive::FIRST_SETUP_FORGETS
            .iter()
            .map(|r| format!("{}/{r}", alp_live::archive::STATE_DIR))
            .collect();
        let stored = std::path::Path::new(alp_network::STORED);
        for want in [stored.to_path_buf(), stored.with_extension("tmp")] {
            let want = want.display().to_string();
            assert!(forgets.contains(&want), "{want} is not forgotten");
        }
    }

    use super::*;
    use crate::live_api::PREFIX;

    const WIRED: Mac = Mac([0x52, 0x54, 0x00, 0x00, 0x00, 0x01]);
    const WIFI: Mac = Mac([0x52, 0x54, 0x00, 0x00, 0x00, 0x02]);

    fn port(name: &str, wifi: bool, carrier: bool, address: Option<&str>) -> live::Port {
        live::Port {
            name: name.into(),
            wifi,
            carrier,
            address: address.map(str::to_string),
        }
    }

    #[test]
    fn port_choice() {
        let kept = Settings::default();
        let wired_off = (port("enp1s0", false, false, None), WIRED);
        let wifi_on = (port("wlan0", true, true, Some("192.168.1.9")), WIFI);
        let ports = [wired_off.clone(), wifi_on.clone()];
        // The connected port wins, also Wi-Fi over an unplugged cable.
        assert_eq!(pick_port(&kept, &ports).unwrap().1, WIFI);
        let wired_on = (port("enp1s0", false, true, Some("192.168.1.8")), WIRED);
        assert_eq!(
            pick_port(&kept, &[wifi_on.clone(), wired_on]).unwrap().1,
            WIRED
        );
        // Nothing connected: a cable first, then any wired port.
        let wired_cable = (port("enp1s0", false, true, None), WIRED);
        let wifi_joined = (port("wlan0", true, true, None), WIFI);
        assert_eq!(
            pick_port(&kept, &[wifi_joined.clone(), wired_cable])
                .unwrap()
                .1,
            WIRED
        );
        let wifi_off = (port("wlan0", true, false, None), WIFI);
        assert_eq!(
            pick_port(&kept, &[wifi_off, wired_off.clone()]).unwrap().1,
            WIRED
        );
        // The kept fixed address's port while it is there.
        let fixed = alp_network::parse_request(
            &json!({"mode": "manual", "address": "192.168.1.50", "prefix": 24,
                    "gateway": "192.168.1.1", "dns": ["192.168.1.1"]}),
            Some(WIRED),
        )
        .unwrap();
        assert_eq!(pick_port(&fixed, &ports).unwrap().1, WIRED);
        assert!(pick_port(&kept, &[]).is_none());
    }

    #[test]
    fn current_from_ip_output() {
        let addr = r#"[{"ifindex":2,"ifname":"enp1s0","addr_info":[
            {"family":"inet","local":"192.168.1.8","prefixlen":24,"scope":"global"}]}]"#;
        let route = r#"[{"dst":"default","gateway":"192.168.1.1","dev":"enp1s0"}]"#;
        assert_eq!(
            current_from_ip(addr, route),
            json!({"address": "192.168.1.8", "prefix": 24, "gateway": "192.168.1.1"})
        );
        assert_eq!(
            current_from_ip("", "garbage"),
            json!({"address": null, "prefix": null, "gateway": null})
        );
    }

    /// `revert`: the waiting time (short for the timer tests, long where a
    /// slow step, such as reading the whole state, comes in between).
    fn api(name: &str, revert: Duration) -> Arc<Live> {
        api_with(name, revert, || Ok(()))
    }

    fn api_with(name: &str, revert: Duration, reload: fn() -> Result<(), String>) -> Arc<Live> {
        let d = std::env::temp_dir().join(format!("alpd-net-chain-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let l = Live::new(alp_live::chain::Store::new(d));
        Arc::new(Live {
            require_index: false,
            password_ok: |pw| {
                if pw == "right password" {
                    Ok(())
                } else {
                    Err(Fail::new("password.wrong", "That is not the password."))
                }
            },
            net: Net {
                revert_after: revert,
                reload,
                ..Net::for_test(name, test_ports)
            },
            ..Arc::try_unwrap(l).ok().unwrap()
        })
    }

    fn call(l: &Arc<Live>, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let r = l.handle(&Request {
            method: method.into(),
            path: format!("{PREFIX}{path}"),
            body: if method == "GET" {
                Vec::new()
            } else {
                body.to_string().into_bytes()
            }
            .into(),
            ..Request::default()
        });
        (r.status, serde_json::from_slice(&r.body).unwrap())
    }

    fn key(v: &(u16, Value)) -> Option<&str> {
        v.1["error"]["key"].as_str()
    }

    fn fixed(password: &str) -> Value {
        json!({"password": password, "mode": "manual", "address": "192.168.1.50",
               "prefix": "255.255.255.0", "gateway": "192.168.1.1", "dns": ["192.168.1.1"]})
    }

    #[test]
    fn a_change_needs_the_password_and_valid_values() {
        let l = api("pw", Duration::from_secs(60));
        let mut b = fixed("right password");
        b.as_object_mut().unwrap().remove("password");
        assert_eq!(
            key(&call(&l, "POST", "network/settings", &b)),
            Some("request.json")
        );
        assert_eq!(
            key(&call(&l, "POST", "network/settings", &fixed("wrong"))),
            Some("password.wrong")
        );
        let mut b = fixed("right password");
        b["address"] = json!("8.8.8.8");
        assert_eq!(
            key(&call(&l, "POST", "network/settings", &b)),
            Some("network.address")
        );
        b["address"] = json!("192.168.1.50");
        b["gateway"] = json!("10.0.0.1");
        assert_eq!(
            key(&call(&l, "POST", "network/settings", &b)),
            Some("network.gateway")
        );
        // Nothing was written or left waiting.
        assert!(!l.net.run_dir.join(alp_network::MANUAL_FILE).exists());
        assert!(l.net.pending_seconds().is_none());
        // The same as now: nothing to keep.
        let same = json!({"password": "right password", "mode": "dhcp"});
        let r = call(&l, "POST", "network/settings", &same);
        assert_eq!((r.0, r.1["unchanged"].as_bool()), (200, Some(true)));
    }

    #[test]
    fn an_address_the_computer_did_not_get_is_not_kept() {
        // The port still has another address: 192.168.1.50 is taken.
        let l = api("taken", Duration::from_secs(60));
        assert_eq!(
            call(&l, "POST", "network/settings", &fixed("right password")).0,
            200
        );
        assert_eq!(
            key(&call(&l, "POST", "network/settings/keep", &json!({}))),
            Some("network.no_address")
        );
        // Nothing stored, and it still goes back by itself or by Undo.
        assert!(!l.net.stored.exists());
        assert!(l.net.pending_seconds().is_some());
        assert_eq!(
            call(&l, "POST", "network/settings/revert", &json!({})).0,
            200
        );
        assert!(!l.net.run_dir.join(alp_network::MANUAL_FILE).exists());
    }

    #[test]
    fn keep_saves_and_survives_a_restart() {
        let mut l = api("keep", Duration::from_secs(60));
        Arc::get_mut(&mut l).unwrap().net.ports = || {
            let mut p = test_ports();
            p[0].0.address = Some("192.168.1.50".into());
            p
        };
        let r = call(&l, "POST", "network/settings", &fixed("right password"));
        assert_eq!((r.0, r.1["revert_in"].as_u64()), (200, Some(60)), "{}", r.1);
        let file = std::fs::read_to_string(l.net.run_dir.join(alp_network::MANUAL_FILE)).unwrap();
        assert!(file.contains("MACAddress=52:54:00:00:00:01\n"), "{file}");
        assert!(file.contains("Address=192.168.1.50/24\n"), "{file}");
        // Only kept settings are stored; a second change waits its turn.
        assert!(!l.net.stored.exists());
        let st = l.state(true);
        assert!(
            st["network"]["settings_pending"].is_u64(),
            "{}",
            st["network"]
        );
        assert_eq!(st["network"]["ipv4_mode"], "dhcp");
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "network/settings",
                &fixed("right password")
            )),
            Some("network.busy")
        );
        let (s, v) = call(&l, "GET", "network/settings", &Value::Null);
        assert_eq!(s, 200);
        assert_eq!(v["port"]["name"], "enp1s0");
        assert_eq!(v["pending"]["settings"]["address"], "192.168.1.50");
        assert_eq!(v["settings"]["mode"], "dhcp");
        assert_eq!(call(&l, "POST", "network/settings/keep", &json!({})).0, 200);
        assert_eq!(
            alp_network::load(&l.net.stored).unwrap().ipv4,
            lock(&l.net.confirmed).ipv4
        );
        assert_eq!(l.state(true)["network"]["ipv4_mode"], "manual");
        assert!(l.net.run_dir.join(alp_network::MANUAL_FILE).exists());
        assert_eq!(
            key(&call(&l, "POST", "network/settings/keep", &json!({}))),
            Some("network.no_pending")
        );
    }

    #[test]
    fn no_answer_goes_back_by_itself() {
        let l = api("timer", Duration::from_millis(300));
        assert_eq!(
            call(&l, "POST", "network/settings", &fixed("right password")).0,
            200
        );
        assert!(l.net.run_dir.join(alp_network::MANUAL_FILE).exists());
        std::thread::sleep(l.net.revert_after * 3);
        assert!(!l.net.run_dir.join(alp_network::MANUAL_FILE).exists());
        assert!(l.net.pending_seconds().is_none());
        assert!(!l.net.stored.exists());
        assert_eq!(
            key(&call(&l, "POST", "network/settings/keep", &json!({}))),
            Some("network.no_pending")
        );
    }

    #[test]
    fn revert_goes_back_at_once() {
        let l = api("revert", Duration::from_millis(600));
        assert_eq!(
            call(&l, "POST", "network/settings", &fixed("right password")).0,
            200
        );
        assert_eq!(
            call(&l, "POST", "network/settings/revert", &json!({})).0,
            200
        );
        assert!(!l.net.run_dir.join(alp_network::MANUAL_FILE).exists());
        assert!(l.net.pending_seconds().is_none());
        // A new change may follow; the old timer leaves it alone.
        let dns = json!({"password": "right password", "mode": "dhcp", "dns": ["9.9.9.9"]});
        assert_eq!(call(&l, "POST", "network/settings", &dns).0, 200);
        std::thread::sleep(l.net.revert_after / 2);
        assert!(l.net.run_dir.join(alp_network::DNS_DROPINS[0]).exists());
        assert_eq!(call(&l, "POST", "network/settings/keep", &json!({})).0, 200);
        std::thread::sleep(l.net.revert_after * 2);
        assert!(l.net.run_dir.join(alp_network::DNS_DROPINS[0]).exists());
    }

    /// Reloads that fail before one works, and all reloads asked for (one
    /// test only: it is the only user of this function).
    static FAIL_RELOADS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static RELOADS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    fn flaky_reload() -> Result<(), String> {
        RELOADS.fetch_add(1, Ordering::SeqCst);
        let left = FAIL_RELOADS.load(Ordering::SeqCst);
        if left > 0 {
            FAIL_RELOADS.store(left - 1, Ordering::SeqCst);
            return Err("networkd is busy".into());
        }
        Ok(())
    }

    /// Audit K004-02: an answer that comes late is about its own change.
    #[test]
    fn an_answer_about_another_change_does_nothing() {
        let l = api_with("late", Duration::from_secs(60), || Ok(()));
        let (_, first) = call(&l, "POST", "network/settings", &fixed("right password"));
        let old = json!({"change": first["change"].as_u64().unwrap()});
        assert_eq!(call(&l, "POST", "network/settings/revert", &old).0, 200);
        let (_, now) = call(&l, "POST", "network/settings", &fixed("right password"));
        for route in ["network/settings/keep", "network/settings/revert"] {
            assert_eq!(
                key(&call(&l, "POST", route, &old)),
                Some("network.no_pending")
            );
        }
        assert_eq!(l.net.pending_change(), now["change"].as_u64());
        let new = json!({"change": now["change"].as_u64().unwrap()});
        assert_eq!(call(&l, "POST", "network/settings/revert", &new).0, 200);
    }

    /// Review should-fix 1 and 2: a failed reload is never taken for done,
    /// and a change that neither applied nor went back stays waiting.
    #[test]
    fn a_failed_reload_is_done_again() {
        let l = api_with("flaky", Duration::from_secs(60), flaky_reload);
        let manual = l.net.run_dir.join(alp_network::MANUAL_FILE);
        assert_eq!(
            call(&l, "POST", "network/settings", &fixed("right password")).0,
            200
        );
        // Undo: the files go back, networkd does not reload.
        FAIL_RELOADS.store(1, Ordering::SeqCst);
        let r = call(&l, "POST", "network/settings/revert", &json!({}));
        assert_eq!(key(&r), Some("network.failed"));
        assert!(!manual.exists());
        assert!(l.net.pending_seconds().is_some(), "Undo must stay offered");
        // Undo again: the files already match, but the reload is owed.
        let before = RELOADS.load(Ordering::SeqCst);
        assert_eq!(
            call(&l, "POST", "network/settings/revert", &json!({})).0,
            200
        );
        assert_eq!(RELOADS.load(Ordering::SeqCst), before + 1);
        assert!(l.net.pending_seconds().is_none());
        // Neither the new nor the old setting reloads: still waiting.
        FAIL_RELOADS.store(2, Ordering::SeqCst);
        let r = call(&l, "POST", "network/settings", &fixed("right password"));
        assert_eq!(key(&r), Some("network.failed"));
        assert!(l.net.pending_seconds().is_some());
        assert_eq!(
            call(&l, "POST", "network/settings/revert", &json!({})).0,
            200
        );
        assert!(!manual.exists());
        assert!(l.net.pending_seconds().is_none());
        // Nothing owed any more: the same settings again reload nothing.
        let before = RELOADS.load(Ordering::SeqCst);
        let same = json!({"password": "right password", "mode": "dhcp"});
        assert_eq!(
            call(&l, "POST", "network/settings", &same).1["unchanged"],
            true
        );
        assert_eq!(RELOADS.load(Ordering::SeqCst), before);
    }
}
