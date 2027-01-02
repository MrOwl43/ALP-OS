// SPDX-License-Identifier: AGPL-3.0-or-later
//! Wi-Fi setup on the ALP-OS Live text screen, through iwd (`iwctl`).
//! The passphrase is written to iwd's state directory (`/var/lib/iwd`,
//! bind-mounted from the stick's state partition so Live remembers it;
//! owner decision 2026-10-18) and never appears on a command line or in a
//! log.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::Value;

const IWD_DIR: &str = "/var/lib/iwd";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub ssid: String,
    /// iwd security type: `open`, `psk`, `8021x` or `wep`.
    pub security: String,
    /// Signal bars 0–4 (from iwd's dBm value; 0 when unknown).
    pub signal: u8,
    /// This computer is connected to it now.
    pub connected: bool,
}

/// Signal bars from iwd's `rssi-dbms` value (hundredths of a dBm).
pub fn bars(raw: i32) -> u8 {
    let dbm = if raw.unsigned_abs() > 200 {
        raw / 100
    } else {
        raw
    };
    match dbm {
        d if d >= -60 => 4,
        d if d >= -67 => 3,
        d if d >= -75 => 2,
        d if d >= -85 => 1,
        _ => 0,
    }
}

/// iwd as it is on the bus: every object with what it says of itself. Its own
/// `iwctl` prints tables, filled up with spaces, so a network name that ends
/// in a space came back without it, and no network of that name was there to
/// join (ADR 0093, field report on 0.3.6).
struct Iwd(Value);

const BUS: &str = "net.connman.iwd";

/// One call to iwd; its answer, or its words for the refusal.
fn call(secs: u32, path: &str, interface: &str, method: &str) -> Result<Value, String> {
    let o = Command::new("busctl")
        .args([
            "--json=short",
            &format!("--timeout={secs}"),
            "call",
            BUS,
            path,
            interface,
            method,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().to_string());
    }
    Ok(answer_of(&o.stdout))
}

/// The first value of what `busctl --json=short call` prints; it prints
/// nothing for an answer without one, as iwd's to a join that worked (pure).
fn answer_of(printed: &[u8]) -> Value {
    let v: Value = serde_json::from_slice(printed).unwrap_or_default();
    v["data"][0].clone()
}

impl Iwd {
    /// Empty when iwd does not answer.
    fn look() -> Self {
        Self(
            call(
                10,
                "/",
                "org.freedesktop.DBus.ObjectManager",
                "GetManagedObjects",
            )
            .unwrap_or_default(),
        )
    }

    fn get(&self, path: &str, of: &str, what: &str) -> &Value {
        &self.0[path][format!("{BUS}.{of}")][what]["data"]
    }

    /// The object of the wireless interface `dev`, when iwd looks after it.
    fn station(&self, dev: &str) -> Option<&str> {
        self.0.as_object()?.keys().map(String::as_str).find(|p| {
            self.get(p, "Device", "Name") == dev && self.get(p, "Station", "State").is_string()
        })
    }

    /// For the log, when `net` is not there: how many networks are, and
    /// whether one differs only in spaces, letter size or security. No names.
    fn missing(&self, dev: &str, net: &Network) -> String {
        let station = self.station(dev);
        let plain = |s: &str| s.split_whitespace().collect::<String>().to_lowercase();
        let (mut all, mut near) = (0, Vec::new());
        for p in self.0.as_object().into_iter().flat_map(|o| o.keys()) {
            let Some(name) = self.get(p, "Network", "Name").as_str() else {
                continue;
            };
            if station.is_none_or(|s| self.get(p, "Network", "Device") != s) {
                continue;
            }
            all += 1;
            if name == net.ssid {
                near.push("the same name with other security");
            } else if plain(name) == plain(&net.ssid) {
                near.push("the name with other spaces or letter size");
            }
        }
        format!("the network is not among the {all} in range; near it: {near:?}")
    }

    /// The network of exactly this name and kind of security.
    fn network(&self, dev: &str, ssid: &str, security: &str) -> Option<&str> {
        let station = self.station(dev)?;
        self.0.as_object()?.keys().map(String::as_str).find(|p| {
            self.get(p, "Network", "Device") == station
                && self.get(p, "Network", "Name") == ssid
                && self.get(p, "Network", "Type") == security
        })
    }

    /// State of `dev`, and the name of the network it is on or joins.
    fn state(&self, dev: &str) -> (Option<&str>, Option<&str>) {
        let Some(s) = self.station(dev) else {
            return (None, None);
        };
        let on = self.get(s, "Station", "ConnectedNetwork").as_str();
        (
            self.get(s, "Station", "State").as_str(),
            on.and_then(|n| self.get(n, "Network", "Name").as_str()),
        )
    }

    /// The networks of `ordered`, iwd's list of `[path, signal]`, the best
    /// first; of one name and security the first counts.
    fn networks(&self, ordered: &Value) -> Vec<Network> {
        let mut nets: Vec<Network> = Vec::new();
        for n in ordered.as_array().into_iter().flatten() {
            let path = n[0].as_str().unwrap_or_default();
            let (Some(ssid), Some(security)) = (
                self.get(path, "Network", "Name").as_str(),
                self.get(path, "Network", "Type").as_str(),
            ) else {
                continue;
            };
            let there = |n: &Network| n.ssid == ssid && n.security == security;
            if ssid.is_empty() || nets.iter().any(there) {
                continue;
            }
            nets.push(Network {
                ssid: ssid.to_string(),
                security: security.to_string(),
                signal: n[1]
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok())
                    .map_or(0, bars),
                connected: self.get(path, "Network", "Connected") == true,
            });
        }
        nets
    }
}

/// iwd's file name for a network (iwd.network(5)): the SSID itself when it
/// is only letters, digits, space, `-` and `_`; otherwise `=` and the SSID
/// in hexadecimal.
pub fn iwd_file_name(ssid: &str, security: &str) -> String {
    let plain = !ssid.is_empty()
        && ssid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " -_".contains(c));
    let stem = if plain {
        ssid.to_string()
    } else {
        format!(
            "={}",
            ssid.bytes().map(|b| format!("{b:02x}")).collect::<String>()
        )
    };
    format!("{stem}.{security}")
}

/// The first wireless interface, if any.
pub fn device() -> Option<String> {
    devices().into_iter().next()
}

/// The hardware behind an interface: iwd may make the interface again under
/// another name.
fn hardware(dev: &str) -> Option<std::path::PathBuf> {
    fs::canonicalize(Path::new("/sys/class/net").join(dev).join("device")).ok()
}

fn devices() -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let d = Path::new("/sys/class/net").join(n);
            d.join("wireless").exists() || d.join("phy80211").exists()
        })
        .collect();
    v.sort();
    v
}

/// `iwctl` waits for iwd without a limit; the console state asks it on
/// every poll, so a busy iwd must not hold the state up (T28).
fn iwctl(args: &[&str]) -> String {
    let out = Command::new("timeout")
        .args(["10", "iwctl"])
        .args(args)
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(o) => {
            // Only what was asked: no name of a network and no password.
            if !o.status.success() {
                eprintln!(
                    "alp: Wi-Fi: iwctl {} did not work ({})",
                    args.get(2).unwrap_or(&""),
                    o.status
                );
            }
            String::from_utf8_lossy(&o.stdout).into_owned()
        }
        Err(e) => {
            eprintln!("alp: Wi-Fi: iwctl: {e}");
            String::new()
        }
    }
}

/// `false`: it did not work.
fn set_echo(on: bool) -> bool {
    Command::new("stty")
        .arg(if on { "echo" } else { "-echo" })
        .stdin(Stdio::inherit())
        .status()
        .is_ok_and(|s| s.success())
}

/// Scan and list networks, strongest first (takes about 5 seconds).
pub fn scan(dev: &str) -> Vec<Network> {
    iwctl(&["station", dev, "scan"]);
    sleep(Duration::from_secs(4));
    let iwd = Iwd::look();
    let list = iwd
        .station(dev)
        .and_then(|s| call(10, s, &format!("{BUS}.Station"), "GetOrderedNetworks").ok())
        .unwrap_or_default();
    let mut nets = iwd.networks(&list);
    nets.sort_by_key(|n| std::cmp::Reverse(n.signal));
    nets
}

/// The network `dev` is connected to.
pub fn connected_ssid(dev: &str) -> Option<String> {
    match Iwd::look().state(dev) {
        (Some("connected"), ssid) => ssid.map(str::to_string),
        _ => None,
    }
}

/// A password for `net` is stored from an earlier join.
pub fn saved(net: &Network) -> bool {
    net.security == "psk"
        && Path::new(IWD_DIR)
            .join(iwd_file_name(&net.ssid, "psk"))
            .exists()
}

/// Check a connect request before anything is stored. An empty password
/// stands for the stored one, when there is one (`saved`).
pub fn check_connect(security: &str, password: &str, saved: bool) -> Result<(), crate::fail::Fail> {
    if saved && security == "psk" && password.is_empty() {
        return Ok(());
    }
    check_request(security, password)
}

/// Check a password for a network.
pub fn check_request(security: &str, password: &str) -> Result<(), crate::fail::Fail> {
    use crate::fail::Fail;
    // A raw WPA key: exactly 64 hexadecimal digits.
    let raw_key = password.len() == 64 && password.bytes().all(|b| b.is_ascii_hexdigit());
    match security {
        "psk" if !raw_key && !(8..=63).contains(&password.chars().count()) => Err(Fail::new(
            "wifi.password_length",
            "A Wi-Fi password has 8 to 63 characters.",
        )),
        "psk" if password.contains(['\n', '\r']) => Err(Fail::new(
            "wifi.password_length",
            "This password has characters a Wi-Fi password cannot have.",
        )),
        "psk" | "open" => Ok(()),
        "8021x" => Err(Fail::new(
            "wifi.enterprise",
            "This network needs a work or school login, which ALP-OS cannot use yet. Please pick another network.",
        )),
        _ => Err(Fail::new(
            "wifi.wep",
            "This network uses an old kind of security (WEP) that is not safe. Please pick another network.",
        )),
    }
}

/// Return the body of an IWD *psk* file.
///
/// For a 64-character key consisting solely of ASCII hexadecimal digits the
/// returned string contains a `PreSharedKey` entry.  The key is written in
/// lower case.  Otherwise a `Passphrase` entry is written with the password
/// escaped by `iwd_escape`.
fn psk_body(pass: &str) -> String {
    if pass.chars().count() == 64 && pass.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("[Security]\nPreSharedKey={}\n", pass.to_ascii_lowercase())
    } else {
        format!("[Security]\nPassphrase={}\n", iwd_escape(pass))
    }
}

/// What one look at the station says about a join that iwd already
/// answered: joined, refused (iwd is back to "disconnected"), or still
/// working (connecting, roaming, or no answer).
#[derive(Debug, PartialEq, Eq)]
enum Join {
    Joined,
    Refused,
    Working,
}

fn join_state(now: (Option<&str>, Option<&str>), ssid: &str) -> Join {
    match now {
        (Some("connected"), Some(n)) if n == ssid => Join::Joined,
        (Some("disconnected"), _) => Join::Refused,
        _ => Join::Working,
    }
}

/// Why a join failed, as far as iwd's own log says it. iwd ends every failed
/// sign-in in the same state ("disconnected"), whether the password was wrong
/// or the network never answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The network answered, and the sign-in with the password did not
    /// finish. A wrong password looks exactly like this; so does a computer
    /// and a router that do not understand each other.
    SignIn,
    /// The network did not answer or turned the computer away before any
    /// password was checked.
    BeforePassword,
    /// Not in iwd's list of networks.
    NotFound,
    /// The network does not offer this way of signing in; nothing was sent.
    NotThisWay,
    /// iwd did not say.
    Unknown,
}

/// The reasons with which the router ends a sign-in at the password: 2 (not
/// valid any more), 14 (check failed), 15 (time ran out between the four
/// messages), 17 (it described itself differently) and 23 (802.1X failed).
const SIGN_IN_REASONS: [u32; 5] = [2, 14, 15, 17, 23];
/// Status 15: "authentication rejected, challenge failed" (a WPA3 sign-in).
const SIGN_IN_STATUS: u32 = 15;
/// Status 1 is "unspecified": iwd also uses it for its own errors.
const NO_STATUS: u32 = 1;

/// Our own answer for a network that iwd does not list.
const NOT_THERE: &str = "not in iwd's list";

/// Read iwd's answer to `connect` and what it logged during the try (its
/// `event:` lines, iwd src/iwd.h `iwd_notice`). iwd goes through all radios of
/// the network in one try, so one that came as far as the password counts more
/// than a later one that did not answer.
///
/// `connect-failed` with a reason (not a status) only comes from the
/// four-message sign-in (netdev.c, `netdev_handshake_failed`): whatever the
/// number, the router had let the computer in and the password was in use.
fn why(answer: &str, log: &str) -> Why {
    if answer == NOT_THERE {
        return Why::NotFound;
    }
    if answer.contains("not supported") {
        return Why::NotThisWay;
    }
    let number = |l: &str, word: &str| {
        let rest = l.split_once(word)?.1.trim_start();
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].parse::<u32>().ok()
    };
    let one = |l: &str| {
        if l.contains("event: connect-failed") {
            return match (number(l, "reason:"), number(l, "status:")) {
                (Some(_), _) | (_, Some(SIGN_IN_STATUS)) => Some(Why::SignIn),
                // An event before this one may say more.
                (_, Some(NO_STATUS)) | (None, None) => None,
                (_, Some(_)) => Some(Why::BeforePassword),
            };
        }
        // The router hung up during the try.
        if l.contains("event: disconnect-info") {
            return number(l, "reason:")
                .filter(|r| SIGN_IN_REASONS.contains(r))
                .map(|_| Why::SignIn);
        }
        [
            "authentication-timeout",
            "association-timeout",
            "connect-timeout",
        ]
        .iter()
        .any(|e| l.contains(&format!("event: {e}")))
        .then_some(Why::BeforePassword)
    };
    let all: Vec<Why> = log.lines().filter_map(one).collect();
    if all.contains(&Why::SignIn) {
        Why::SignIn
    } else {
        all.last().copied().unwrap_or(Why::Unknown)
    }
}

/// What `iw` says of the network's radios that iwd tried: channel, signal,
/// rates and security, from its list of what is in the air (`dump`). The
/// radios are the `bss:` addresses in iwd's `log`; other people's networks,
/// names, and the router's serial number are left out.
pub fn radios_tried(log: &str, dump: &str) -> String {
    const KEEP: [&str; 18] = [
        "freq:",
        "signal:",
        "last seen:",
        "beacon interval:",
        "capability:",
        "Supported rates:",
        "Extended supported rates:",
        "DS Parameter set:",
        "Country:",
        "RSN:",
        "WPA:",
        "* Group cipher:",
        "* Pairwise ciphers:",
        "* Authentication suites:",
        "* Capabilities:",
        "* primary channel:",
        "* secondary channel offset:",
        "* STA channel width:",
    ];
    let tried = |addr: &str| {
        addr.len() == 17
            && log.lines().any(|l| {
                l.split_once("bss: ")
                    .is_some_and(|(_, r)| r.starts_with(addr))
            })
    };
    let (mut out, mut ours) = (String::new(), false);
    for l in dump.lines() {
        if let Some(r) = l.strip_prefix("BSS ") {
            ours = r.get(..17).is_some_and(tried);
            if ours {
                out += "a radio of the network:\n";
            }
        } else if ours && KEEP.iter().any(|k| l.trim_start().starts_with(k)) {
            out += &format!("  {}\n", l.trim());
        }
    }
    out
}

/// iwd's journal: the place where it ends now, or (`after`) what came since.
fn iwd_log(after: Option<&str>) -> String {
    let since = after.map(|c| format!("--after-cursor={c}"));
    let mut args = vec!["10", "journalctl", "-b", "--no-pager", "-u", "iwd.service"];
    match &since {
        Some(c) => args.extend([c.as_str(), "-o", "cat"]),
        None => args.extend(["-n", "1", "--show-cursor", "-o", "cat"]),
    }
    Command::new("timeout")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn cursor(out: &str) -> Option<&str> {
    out.lines()
        .rev()
        .find_map(|l| l.strip_prefix("-- cursor: "))
}

/// One request to join; iwd's words when it refuses, nothing when it joined.
fn connect_once(dev: &str, net: &Network) -> String {
    for look in 1.. {
        let iwd = Iwd::look();
        if iwd.station(dev).is_none() {
            return "iwd does not answer".into(); // That says nothing about the network.
        }
        let Some(path) = iwd.network(dev, &net.ssid, &net.security) else {
            return NOT_THERE.into();
        };
        // iwd reads a password file a moment after it is written. Without it
        // iwd would ask for the password, and nobody answers there.
        let known = !iwd.get(path, "Network", "KnownNetwork").is_null();
        if net.security == "psk" && !known && look < 6 {
            sleep(Duration::from_millis(500));
            continue;
        }
        return call(30, path, &format!("{BUS}.Network"), "Connect")
            .err()
            .unwrap_or_default();
    }
    String::new()
}

/// So often a network that is not there is searched again.
const SEARCHES: u32 = 3;

/// Ask iwd to join `net`. Its `Connect` waits for the end of the sign-in,
/// so a failed sign-in (iwd back to "disconnected") is known at once;
/// otherwise this waits up to 20 s for "connected". (0.2.7 laptop test: a
/// wrong password took a full minute to report.) `how` names the try in the
/// log; no network name and no password goes there.
fn try_join(dev: &str, net: &Network, how: &str) -> Result<(), Why> {
    let before = iwd_log(None);
    let mut answer = connect_once(dev, net);
    // A crowded band or a weak antenna can leave the network out of a search.
    for _ in 0..SEARCHES {
        if why(&answer, "") != Why::NotFound {
            break;
        }
        iwctl(&["station", dev, "scan"]);
        sleep(Duration::from_secs(5));
        answer = connect_once(dev, net);
    }
    if why(&answer, "") == Why::NotFound {
        eprintln!("alp: Wi-Fi: {}", Iwd::look().missing(dev, net));
        return Err(Why::NotFound);
    }
    let mut refused = 0;
    // By the clock: an iwd that does not answer takes its time every time.
    let by = Instant::now() + Duration::from_secs(20);
    while Instant::now() < by {
        match join_state(Iwd::look().state(dev), &net.ssid) {
            Join::Joined => {
                eprintln!("alp: Wi-Fi joined ({how})");
                return Ok(());
            }
            // Twice in a row, so a state between two steps is not taken
            // for an answer.
            Join::Refused => {
                refused += 1;
                if refused >= 2 {
                    break;
                }
            }
            Join::Working => refused = 0,
        }
        sleep(Duration::from_secs(1));
    }
    let log = cursor(&before).map_or_else(String::new, |c| iwd_log(Some(c)));
    let w = why(&answer, &log);
    let said: Vec<&str> = log
        .lines()
        .filter(|l| {
            l.contains("event: connect-failed")
                || l.contains("event: disconnect-info")
                || (l.contains("event: ") && l.contains("-timeout"))
        })
        .collect();
    eprintln!(
        "alp: Wi-Fi did not join ({how}): {w:?}; iwd said: {}",
        if said.is_empty() {
            "nothing".to_string()
        } else {
            said.join(" | ")
        }
    );
    Err(w)
}

/// iwd's settings override, on the stick next to the remembered networks.
/// The iwd unit binds it read-only over `/etc/iwd/main.conf` when it exists
/// (image: iwd.service.d/50-alp-live.conf), so a WPA3 switch-off made here
/// stays across restarts. iwd only reads `*.psk`/`*.open`/`*.8021x` files
/// in its state folder as networks; a dot file is not one.
pub const IWD_QUIRKS: &str = "/var/lib/iwd/.alp-main.conf";

/// The kernel driver of `dev`, as iwd matches it for `[DriverQuirks]`
/// (the last part of the device's `driver` link). Only plain names: the
/// value goes into a settings file and is a glob pattern there.
pub fn driver_name(dev: &str) -> Option<String> {
    let link = fs::read_link(Path::new("/sys/class/net").join(dev).join("device/driver")).ok()?;
    let name = link.file_name()?.to_string_lossy().into_owned();
    plain_driver(&name).then_some(name)
}

/// A driver name that is safe in an iwd settings file and has no glob
/// characters: letters, digits, `_`, `-` and `.`, 1–64 characters.
pub fn plain_driver(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
}

/// How iwd talks to the network with one driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// As iwd does it by itself.
    Normal,
    /// Without WPA3 (iwd.config(5), `[DriverQuirks].SaeDisable`, iwd 3.5 or
    /// later): mixed WPA2/WPA3 networks are joined with WPA2, WPA3-only ones
    /// cannot be.
    Wpa2,
    /// WPA2 the oldest way: also without protected management frames
    /// (`[General].ManagementFrameProtection=0`), and the sign-in messages go
    /// over the network interface instead of the kernel's newer channel
    /// (`ForcePae`: "some drivers do not properly support
    /// ControlPortOverNL80211 even though they advertise support for it").
    /// Many routers' 2.4 GHz radios and older chips know only this way
    /// (ADR 0093).
    Oldest,
}

/// iwd main.conf text for a mode other than [`Mode::Normal`]. It stands in
/// place of the image's file, so it keeps what that one says too.
fn quirks_text(driver: &str, mode: Mode) -> String {
    let mut t = String::from(
        "# Written by ALPArchive: this computer's Wi-Fi did not finish the newer\n\
         # sign-in, so iwd uses WPA2 with it (iwd.config(5), DriverQuirks).\n",
    );
    if mode == Mode::Oldest {
        t += "[General]\nManagementFrameProtection=0\n";
    }
    t += &format!("[DriverQuirks]\nPowerSaveDisable=*\nSaeDisable={driver}\n");
    if mode == Mode::Oldest {
        t += &format!("ForcePae={driver}\n");
    }
    t
}

/// The mode a settings file stands for.
fn mode_of(text: &str) -> Mode {
    if !quirks_say_wpa3_off(text) {
        Mode::Normal
    } else if text
        .lines()
        .any(|l| l.trim_start().starts_with("ForcePae="))
    {
        Mode::Oldest
    } else {
        Mode::Wpa2
    }
}

/// The mode in use.
fn mode_now() -> Mode {
    fs::read_to_string(IWD_QUIRKS).map_or(Mode::Normal, |t| mode_of(&t))
}

/// The mode a settings file sets for `driver`: one written on another
/// computer names another driver, and says nothing about this one (K050-05).
fn mode_for(text: Option<&[u8]>, driver: &str) -> Mode {
    let Some(text) = text.map(String::from_utf8_lossy) else {
        return Mode::Normal;
    };
    let named = |l: &str| l.trim().strip_prefix("SaeDisable=") == Some(driver);
    if text.lines().any(named) {
        mode_of(&text)
    } else {
        Mode::Normal
    }
}

/// WPA3 is switched off for this computer's Wi-Fi.
pub fn wpa3_off() -> bool {
    fs::read_to_string(IWD_QUIRKS).is_ok_and(|t| quirks_say_wpa3_off(&t))
}

/// The settings file turns WPA3 off (an `SaeDisable=` line).
pub fn quirks_say_wpa3_off(text: &str) -> bool {
    text.lines()
        .any(|l| l.trim_start().starts_with("SaeDisable="))
}

/// Keep `mode` for `driver` on the stick; iwd reads it at its next start.
fn set_mode(driver: &str, mode: Mode) -> std::io::Result<()> {
    crate::archive::state_ready().map_err(std::io::Error::other)?;
    if mode == Mode::Normal {
        return no_settings();
    }
    write_settings(quirks_text(driver, mode).as_bytes())
}

fn no_settings() -> std::io::Result<()> {
    match fs::remove_file(IWD_QUIRKS) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => fs::File::open(IWD_DIR)?.sync_all(),
    }
}

fn write_settings(text: &[u8]) -> std::io::Result<()> {
    let tmp = Path::new(IWD_DIR).join(".alp-main.tmp");
    // A file left by an earlier, broken write keeps its mode: start anew.
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(&tmp)?;
    f.write_all(text)?;
    f.sync_all()?;
    fs::rename(&tmp, IWD_QUIRKS)?;
    fs::File::open(IWD_DIR)?.sync_all()
}

/// A WPA3 switch-off that an earlier version wrote stands in place of the
/// image's settings without what they say: it is written again. iwd reads it
/// at its next start.
pub fn renew_quirks() {
    if let Some((d, mode)) = fs::read_to_string(IWD_QUIRKS)
        .ok()
        .and_then(|t| old_quirks(&t))
        && let Err(e) = set_mode(&d, mode)
    {
        eprintln!("alpd: the Wi-Fi settings were not renewed: {e}");
    }
}

/// The driver in a settings file that is not as [`quirks_text`] writes it.
fn old_quirks(text: &str) -> Option<(String, Mode)> {
    let d = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("SaeDisable="))?;
    let mode = mode_of(text);
    (plain_driver(d) && text != quirks_text(d, mode)).then(|| (d.to_string(), mode))
}

/// Restart iwd (it reads main.conf only at start) and wait up to 15 s for
/// a station again; then scan so the network is known. Returns the
/// wireless interface, which iwd may have made again.
fn restart_iwd(dev: &str) -> String {
    // With two adapters: the one that was chosen, not the first.
    let mine = hardware(dev);
    let again = || {
        devices()
            .into_iter()
            .find(|d| mine.is_none() || hardware(d) == mine)
            .unwrap_or_else(|| dev.to_string())
    };
    let restarted = Command::new("timeout")
        .args(["30", "systemctl", "restart", "iwd.service"])
        .stdin(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !restarted {
        eprintln!("alp: Wi-Fi: iwd did not start again");
    }
    let by = Instant::now() + Duration::from_secs(15);
    while Instant::now() < by {
        sleep(Duration::from_secs(1));
        let d = again();
        if Iwd::look().station(&d).is_some() {
            iwctl(&["station", &d, "scan"]);
            sleep(Duration::from_secs(4));
            return d;
        }
    }
    eprintln!("alp: Wi-Fi: iwd is not ready yet");
    again()
}

/// The ways still to try when the first one, `now`, did not join. A WPA3-only
/// network needs an earlier switch-off undone; every other one the older ways.
fn other_ways(now: Mode) -> [Mode; 2] {
    match now {
        Mode::Normal => [Mode::Wpa2, Mode::Oldest],
        Mode::Wpa2 => [Mode::Normal, Mode::Oldest],
        Mode::Oldest => [Mode::Normal, Mode::Wpa2],
    }
}

/// The network answered, but no way to sign in finished. This cannot say
/// "wrong password": iwd sees the same thing when the computer and the
/// router do not understand each other.
pub const REFUSED: &str = "Signing in did not work. Check the password. \
If it is right, this computer's Wi-Fi and the router do not work together on this network: \
try the router's other network (5 GHz or 2.4 GHz), or use a network cable.";

/// No password was checked.
pub const NO_ANSWER: &str = "This computer could not reach the network well enough to sign in. \
The password was not checked. Move closer to the router, try the router's other network \
(5 GHz or 2.4 GHz), or use a network cable.";

/// The message for the whole attempt. That the password was checked, or was
/// not, is only said when iwd said so.
fn told(all: &[Why]) -> crate::fail::Fail {
    use crate::fail::Fail;
    let tried = || all.iter().filter(|w| **w != Why::NotThisWay);
    if all.contains(&Why::SignIn) {
        Fail::new("wifi.password_refused", REFUSED)
    } else if all.iter().all(|w| *w == Why::NotFound) {
        Fail::new("wifi.not_found", NOT_FOUND)
    } else if tried().next().is_none() || all.contains(&Why::Unknown) {
        Fail::new("wifi.failed", FAILED)
    } else {
        Fail::new("wifi.no_answer", NO_ANSWER)
    }
}

/// It was not there to join, so nothing was tried.
pub const NOT_FOUND: &str = "This network is not in range any more. Please look again.";

const FAILED: &str = "ALP-OS could not join this network. Please try again.";

/// Store the password (psk) and ask iwd to connect. If a password network
/// does not join, the other ways ([`other_ways`]) are tried in turn: some
/// drivers say they can do WPA3 but do not finish its sign-in, and some
/// 2.4 GHz networks and older chips only finish the oldest one. The way that
/// joins is kept on the stick; if none joins, the earlier setting is put
/// back, and so is the password that was kept for this network: a mistyped
/// one never replaces the one that works. `progress` gets a message for the
/// screen. Ok carries a note when WPA3 was switched off.
pub fn connect(
    dev: &str,
    net: &Network,
    password: &str,
    progress: &dyn Fn(&str),
) -> Result<Option<String>, crate::fail::Fail> {
    // One at a time: they share the network's file and iwd's settings.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let file = iwd_file_name(&net.ssid, "psk");
    let at = Path::new(IWD_DIR).join(&file);
    // It holds the password: wiped from memory afterwards.
    let kept = match (net.security == "psk").then(|| fs::read(&at)) {
        Some(Ok(b)) => Some(zeroize::Zeroizing::new(b)),
        Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => {
            // It would be written over, and could not be put back.
            return Err(crate::fail::Fail::new(
                "wifi.failed",
                format!("The password could not be stored ({e})."),
            ));
        }
        _ => None,
    };
    let joined = join(
        dev,
        net,
        password,
        kept.as_ref().map(|k| k.as_slice()),
        progress,
    );
    // It may have come through after the last look: then it is right.
    if joined.is_ok() || net.security != "psk" {
        return joined;
    }
    if connected_ssid(&device().unwrap_or_else(|| dev.to_string())).as_ref() == Some(&net.ssid) {
        return Ok(None);
    }
    match kept {
        Some(kept) => {
            if let Err(e) = put_network(Path::new(IWD_DIR), &file, &kept) {
                eprintln!("alp: Wi-Fi: the earlier password could not be put back ({e})");
            }
        }
        // One that never worked is not remembered.
        None => match fs::remove_file(&at) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                eprintln!("alp: Wi-Fi: the password that did not work stays ({e})");
            }
            _ => {}
        },
    }
    joined
}

/// [`connect`] without putting the earlier password back. `kept`: the
/// network's stored file, used as it is when no password is given.
fn join(
    dev: &str,
    net: &Network,
    password: &str,
    kept: Option<&[u8]>,
    progress: &dyn Fn(&str),
) -> Result<Option<String>, crate::fail::Fail> {
    use crate::fail::Fail;
    check_connect(&net.security, password, kept.is_some())?;
    let stored = |e: std::io::Error| {
        Fail::new(
            "wifi.failed",
            format!("The password could not be stored ({e})."),
        )
    };
    if net.security == "psk" && !password.is_empty() {
        write_psk(&net.ssid, password).map_err(stored)?;
    }
    let settings = fs::read(IWD_QUIRKS);
    let driver = driver_name(dev);
    let was = driver.as_deref().map_or_else(mode_now, |d| {
        mode_for(settings.as_ref().ok().map(Vec::as_slice), d)
    });
    let mut whys = match try_join(dev, net, &format!("{was:?}")) {
        Ok(()) => return Ok(None),
        Err(w) => vec![w],
    };
    // Another way to sign in does not bring back a network that is not there.
    if whys == [Why::NotFound] {
        return Err(told(&whys));
    }
    if net.security != "psk" {
        return Err(Fail::new("wifi.failed", FAILED));
    }
    let Some(driver) = driver else {
        return Err(told(&whys));
    };
    // What cannot be put back is not changed.
    let settings = match settings {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            eprintln!("alp: Wi-Fi: the settings cannot be read ({e})");
            return Err(told(&whys));
        }
    };
    progress("Trying again in another way…");
    let mut dev = dev.to_string();
    for mode in other_ways(was) {
        if let Err(e) = set_mode(&driver, mode) {
            eprintln!("alp: Wi-Fi: the setting for {mode:?} could not be kept ({e})");
            break;
        }
        dev = restart_iwd(&dev);
        // iwd may have rewritten the network file after the failed try.
        let again = match kept {
            Some(k) if password.is_empty() => {
                put_network(Path::new(IWD_DIR), &iwd_file_name(&net.ssid, "psk"), k)
            }
            _ => write_psk(&net.ssid, password),
        };
        if let Err(e) = again {
            put_settings_back(settings.as_deref());
            restart_iwd(&dev);
            return Err(stored(e));
        }
        match try_join(&dev, net, &format!("{mode:?}, driver {driver}")) {
            Ok(()) => {
                return Ok(match mode {
                    Mode::Normal => None,
                    Mode::Wpa2 => Some(
                        "Connected with WPA2: this computer's Wi-Fi could not finish WPA3 sign-in."
                            .to_string(),
                    ),
                    Mode::Oldest => Some("Connected with the older WPA2 sign-in.".to_string()),
                });
            }
            Err(w) => whys.push(w),
        }
    }
    eprintln!("alp: Wi-Fi did not join in any way; the earlier setting is put back");
    put_settings_back(settings.as_deref());
    restart_iwd(&dev);
    Err(told(&whys))
}

/// iwd's settings exactly as they were before the tries.
fn put_settings_back(was: Option<&[u8]>) {
    let done = match was {
        Some(text) => write_settings(text),
        None => no_settings(),
    };
    if let Err(e) = done {
        eprintln!(
            "alp: Wi-Fi: the earlier setting could not be put back ({e}); it stays {:?}",
            mode_now()
        );
    }
}

/// Interactive setup: scan, choose a network by number, type the password.
/// `next` returns the next line the user typed.
pub fn setup(next: &mut dyn FnMut() -> String) {
    let say = |s: &str| {
        print!("{s}");
        let _ = std::io::stdout().flush();
    };
    say("\x1b[H\x1b[2J\x1b[?25h ALP-OS  ·  Wi-Fi\n\n");
    let Some(dev) = device() else {
        say(" No working Wi-Fi was found on this computer. Press Enter to go back.\n");
        next();
        return;
    };
    say(" Looking for networks…\n");
    let nets: Vec<Network> = scan(&dev);
    if nets.is_empty() {
        say(" No networks found. Press Enter to go back.\n");
        next();
        return;
    }
    say("\n");
    for (i, n) in nets.iter().enumerate() {
        let lock = if n.security == "open" {
            ""
        } else {
            "  (password)"
        };
        say(&format!(
            "   {}  {}{lock}\n",
            i + 1,
            crate::fail::display_safe(&n.ssid, 40)
        ));
    }
    say("\n Type the number of your network and press Enter (Enter alone: back): ");
    let Some(net) = next()
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|i| nets.get(i.wrapping_sub(1)))
    else {
        return;
    };
    let mut pass = zeroize::Zeroizing::new(String::new());
    if net.security == "psk" {
        say(&format!(
            " Password for {}: ",
            crate::fail::display_safe(&net.ssid, 40)
        ));
        // Never typed where everyone can read it.
        if !set_echo(false) {
            eprintln!("alp: Wi-Fi: the keyboard's echo could not be switched off");
            return;
        }
        *pass = next();
        if !set_echo(true) && !set_echo(true) {
            eprintln!("alp: Wi-Fi: the keyboard's echo could not be switched on again");
        }
        say("\n");
    }
    say(&format!(
        " Connecting to {}…\n",
        crate::fail::display_safe(&net.ssid, 40)
    ));
    // The same way as the screens' own Wi-Fi page.
    match connect(&dev, net, &pass, &|m| say(&format!(" {m}\n"))) {
        Ok(note) => say(&note.map_or(String::new(), |n| format!(" {n}\n"))),
        Err(f) => {
            say(&format!(" {}\n Press Enter to go back.\n", f.message));
            next();
        }
    }
}

/// Escape a value for an iwd settings file (iwd.network(5)): backslash,
/// tab, CR and LF are backslash-escaped; a leading space is `\s`.
pub fn iwd_escape(v: &str) -> String {
    let mut out = String::new();
    for (i, c) in v.chars().enumerate() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            ' ' if i == 0 => out.push_str("\\s"),
            c => out.push(c),
        }
    }
    out
}

fn write_psk(ssid: &str, pass: &str) -> std::io::Result<()> {
    if pass.contains(['\n', '\r']) {
        return Err(std::io::Error::other("invalid character"));
    }
    // Only onto the stick (review B2).
    crate::archive::state_ready().map_err(std::io::Error::other)?;
    fs::create_dir_all(IWD_DIR)?;
    put_network(
        Path::new(IWD_DIR),
        &iwd_file_name(ssid, "psk"),
        psk_body(pass).as_bytes(),
    )
}

/// Write one of iwd's network files, atomically (review S14).
fn put_network(dir: &Path, name: &str, body: &[u8]) -> std::io::Result<()> {
    let tmp = dir.join(".alp-psk.tmp");
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(body)?;
    f.sync_all()?;
    fs::rename(&tmp, dir.join(name))?;
    fs::File::open(dir)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_stored_password_needs_no_typing() {
        assert!(check_connect("psk", "", true).is_ok());
        // Nothing stored, or a typed one that is too short: asked again.
        assert!(check_connect("psk", "", false).is_err());
        assert!(check_connect("psk", "short", true).is_err());
        assert!(check_connect("8021x", "", true).is_err());
    }

    #[test]
    fn an_answer_without_a_value_is_an_answer() {
        assert_eq!(answer_of(b""), Value::Null);
        assert_eq!(answer_of(br#"{"type":"","data":[]}"#), Value::Null);
        assert_eq!(answer_of(br#"{"type":"s","data":["x"]}"#), "x");
        assert_eq!(why("iwd does not answer", ""), Why::Unknown);
    }

    #[test]
    fn a_setting_for_another_adapter_says_nothing_about_this_one() {
        let t = quirks_text("ath10k_pci", Mode::Oldest);
        assert_eq!(mode_for(Some(t.as_bytes()), "ath10k_pci"), Mode::Oldest);
        assert_eq!(mode_for(Some(t.as_bytes()), "iwlwifi"), Mode::Normal);
        assert_eq!(mode_for(None, "iwlwifi"), Mode::Normal);
    }

    #[test]
    fn an_earlier_network_file_is_put_back_whole() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("alp-wifi-kept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let name = iwd_file_name("Home", "psk");
        // iwd adds lines of its own; they come back too.
        let kept = b"[Security]\nPassphrase=right one\nPreSharedKey=00\n";
        put_network(&dir, &name, kept).unwrap();
        put_network(&dir, &name, psk_body("wrong one").as_bytes()).unwrap();
        put_network(&dir, &name, kept).unwrap();
        assert_eq!(fs::read(dir.join(&name)).unwrap(), kept);
        let mode = fs::metadata(dir.join(&name)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// As `busctl --json=short` gives it (systemd 257, sd-json).
    fn iwd() -> Iwd {
        let net = |name: &str, kind: &str, on: bool| {
            json!({"net.connman.iwd.Network": {
                "Name": {"type": "s", "data": name},
                "Type": {"type": "s", "data": kind},
                "Connected": {"type": "b", "data": on},
                "Device": {"type": "o", "data": "/net/connman/iwd/0/4"}}})
        };
        Iwd(json!({
            "/net/connman/iwd/0/4": {
                "net.connman.iwd.Device": {"Name": {"type": "s", "data": "wlan0"}},
                "net.connman.iwd.Station": {
                    "State": {"type": "s", "data": "connected"},
                    "ConnectedNetwork": {"type": "o", "data": "/a"}}},
            "/a": net("Home WiFi 5G", "psk", true),
            "/b": net("Home ", "psk", false),
            "/c": net("Cafe", "open", false),
            "/d": net("Office", "8021x", false),
            "/e": net("Cafe", "psk", false),
        }))
    }

    #[test]
    fn a_network_keeps_its_name_to_the_last_space() {
        let i = iwd();
        let n = i.networks(&json!([
            ["/a", -5200],
            ["/b", -7000],
            ["/c", -8000],
            ["/gone", -8000],
            ["/d", -9000],
            ["/e", -9000]
        ]));
        let got: Vec<_> = n
            .iter()
            .map(|n| (n.ssid.as_str(), n.security.as_str(), n.signal, n.connected))
            .collect();
        assert_eq!(
            got,
            [
                ("Home WiFi 5G", "psk", 4, true),
                ("Home ", "psk", 2, false),
                ("Cafe", "open", 1, false),
                ("Office", "8021x", 0, false),
                // The same name with a password is another network.
                ("Cafe", "psk", 0, false)
            ]
        );
        assert_eq!(i.network("wlan0", "Home ", "psk"), Some("/b"));
        assert_eq!(i.network("wlan0", "Home", "psk"), None);
        assert_eq!(i.network("wlan0", "Cafe", "psk"), Some("/e"));
        assert_eq!(i.network("wlan1", "Home ", "psk"), None);
        assert_eq!(i.state("wlan0"), (Some("connected"), Some("Home WiFi 5G")));
        let none = Iwd(Value::Null);
        assert_eq!(none.state("wlan0"), (None, None));
        assert!(none.networks(&Value::Null).is_empty());
        assert_eq!(iwd_file_name("Home ", "psk"), "Home .psk");
    }

    #[test]
    fn checks_requests() {
        assert!(check_request("psk", "12345678").is_ok());
        assert_eq!(
            check_request("psk", "short").unwrap_err().key,
            "wifi.password_length"
        );
        assert!(check_request("open", "").is_ok());
        assert_eq!(
            check_request("8021x", "").unwrap_err().key,
            "wifi.enterprise"
        );
        assert_eq!(check_request("wep", "").unwrap_err().key, "wifi.wep");
        assert_eq!(bars(-5500), 4);
        assert_eq!(bars(-70), 2);
        assert_eq!(bars(-9500), 0);
    }

    #[test]
    fn driver_names_are_plain() {
        assert!(plain_driver("iwlwifi"));
        assert!(plain_driver("rtw89_8852be"));
        assert!(plain_driver("mac80211_hwsim"));
        assert!(!plain_driver(""));
        assert!(!plain_driver("brcm*"));
        assert!(!plain_driver("a\nSaeDisable=*"));
        assert!(!plain_driver(&"a".repeat(65)));
    }

    #[test]
    fn quirks_turn_wpa3_off_for_one_driver() {
        let t = quirks_text("brcmfmac", Mode::Wpa2);
        assert!(t.contains("\n[DriverQuirks]\nPowerSaveDisable=*\nSaeDisable=brcmfmac\n"));
        // What the image's file says goes on.
        let own = include_str!("../../../image/extra/etc/iwd/main.conf");
        let set = |t: &str| {
            t.lines()
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        assert!(set(own).iter().all(|l| set(&t).contains(l)), "{own}");
        assert!(!quirks_say_wpa3_off(own));
        assert_eq!(t.lines().filter(|l| !l.starts_with('#')).count(), 3);
        assert!(quirks_say_wpa3_off(&t));
        assert_eq!(old_quirks(&t), None);
        let old = "# Written\n[DriverQuirks]\nSaeDisable=brcmfmac\n";
        assert_eq!(old_quirks(old), Some(("brcmfmac".into(), Mode::Wpa2)));
        // The oldest way says everything the others say, and stays itself.
        let oldest = quirks_text("b43", Mode::Oldest);
        assert!(set(own).iter().all(|l| set(&oldest).contains(l)));
        assert!(oldest.contains("[General]\nManagementFrameProtection=0\n[DriverQuirks]\n"));
        assert!(oldest.ends_with("SaeDisable=b43\nForcePae=b43\n"));
        assert_eq!(old_quirks(&oldest), None);
        assert_eq!(mode_of(&oldest), Mode::Oldest);
        assert_eq!(mode_of(&t), Mode::Wpa2);
        assert_eq!(mode_of(own), Mode::Normal);
        assert_eq!(old_quirks("[DriverQuirks]\nSaeDisable=*\n"), None);
        assert!(!quirks_say_wpa3_off("[DriverQuirks]\nDefaultInterface=x\n"));
    }

    #[test]
    fn every_way_to_sign_in_is_tried_once() {
        for now in [Mode::Normal, Mode::Wpa2, Mode::Oldest] {
            let mut all = other_ways(now).to_vec();
            assert!(!all.contains(&now));
            all.push(now);
            for m in [Mode::Normal, Mode::Wpa2, Mode::Oldest] {
                assert!(all.contains(&m), "{now:?} never tries {m:?}");
            }
        }
    }

    /// Lines as iwd 3.9 writes them (src/iwd.h `iwd_notice`, station.c,
    /// netdev.c).
    #[test]
    fn iwd_says_how_far_a_sign_in_came() {
        let try_ = "event: connect-info, ssid: Home, bss: 02:00:00:00:00:01, signal: -60, load: 9/255\n\
                    event: state, old: disconnected, new: connecting\n";
        let end = "event: state, old: connecting, new: disconnected\n";
        let is = |answer: &str, event: &str| why(answer, &format!("{try_}{event}{end}"));
        let no = "Operation failed";
        assert_eq!(is(no, "event: connect-failed, reason: 15\n"), Why::SignIn);
        assert_eq!(is(no, "event: connect-failed, reason: 2\n"), Why::SignIn);
        assert_eq!(is(no, "event: connect-failed, status: 15\n"), Why::SignIn);
        let before = Why::BeforePassword;
        assert_eq!(is(no, "event: connect-failed, status: 17\n"), before);
        // Any reason: the router had let the computer in.
        assert_eq!(is(no, "event: connect-failed, reason: 1\n"), Why::SignIn);
        assert_eq!(is(no, "event: disconnect-info, reason: 15\n"), Why::SignIn);
        assert_eq!(is(no, "event: disconnect-info, reason: 3\n"), Why::Unknown);
        // Two radios with one name: the second did not answer.
        assert_eq!(
            is(
                no,
                "event: connect-failed, reason: 15\nevent: authentication-timeout, \n"
            ),
            Why::SignIn
        );
        assert_eq!(is(no, "event: authentication-timeout, \n"), before);
        assert_eq!(
            is(
                no,
                "event: association-timeout, \nevent: connect-failed, status: 1\n"
            ),
            before
        );
        assert_eq!(is(no, "event: connect-failed, status: 1\n"), Why::Unknown);
        assert_eq!(is(no, ""), Why::Unknown);
        assert_eq!(why(NOT_THERE, ""), Why::NotFound);
        assert_eq!(why("Operation not supported", ""), Why::NotThisWay);
        assert_eq!(cursor("event: x\n-- cursor: s=ab;i=1\n"), Some("s=ab;i=1"));
    }

    /// Lines as iw 6.9 writes them (scan.c).
    #[test]
    fn only_the_radios_that_were_tried_are_described() {
        let log =
            "event: connect-info, ssid: Home, bss: 02:00:00:00:00:01, signal: -60, load: 9/255\n";
        let dump = "BSS 02:00:00:00:00:01(on wlan0)\n\tfreq: 2467.0\n\tsignal: -60.00 dBm\n\tSSID: Home\n\
                    \tRSN:\t * Version: 1\n\t\t * Group cipher: TKIP\n\tWPS:\t * Version: 1.0\n\
                    \t\t * Serial Number: 1234\n\
                    BSS 02:00:00:00:00:02(on wlan0)\n\tfreq: 5180.0\n\tSSID: Neighbour\n";
        assert_eq!(
            radios_tried(log, dump),
            "a radio of the network:\n  freq: 2467.0\n  signal: -60.00 dBm\n  RSN:\t * Version: 1\n  * Group cipher: TKIP\n"
        );
        assert_eq!(radios_tried("", dump), "");
    }

    #[test]
    fn the_password_is_named_only_when_it_was_tried() {
        use Why::*;
        let key = |w: &[Why]| told(w).key;
        assert_eq!(
            key(&[BeforePassword, SignIn, SignIn]),
            "wifi.password_refused"
        );
        assert_eq!(key(&[BeforePassword, BeforePassword]), "wifi.no_answer");
        assert_eq!(
            key(&[NotFound, NotThisWay, BeforePassword]),
            "wifi.no_answer"
        );
        assert_eq!(key(&[Unknown, BeforePassword]), "wifi.failed");
        assert_eq!(key(&[NotThisWay]), "wifi.failed");
        assert_eq!(key(&[NotFound]), "wifi.not_found");
        // The screen's texts are the same words.
        let en = include_str!("../../../ui/live/i18n/en.json");
        for (id, all) in [("password_refused", REFUSED), ("no_answer", NO_ANSWER)] {
            let of = |key: String| {
                en.split(&format!("\"{key}\": \""))
                    .nth(1)?
                    .split('"')
                    .next()
            };
            let first = of(format!("err.wifi.{id}")).unwrap();
            let more = of(format!("err.wifi.{id}.more")).unwrap();
            assert_eq!(format!("{first} {more}"), all);
        }
    }

    #[test]
    fn escapes_values_like_iwd() {
        assert_eq!(iwd_escape("plain pass"), "plain pass");
        assert_eq!(iwd_escape(" a\\b\tc"), "\\sa\\\\b\\tc");
    }

    #[test]
    fn iwd_names_files_like_iwd() {
        assert_eq!(iwd_file_name("Home WiFi_5G-2", "psk"), "Home WiFi_5G-2.psk");
        assert_eq!(iwd_file_name("Café", "psk"), "=436166c3a9.psk");
        assert_eq!(iwd_file_name("a/b", "open"), "=612f62.open");
    }

    #[test]
    fn a_refused_join_is_known_at_once() {
        let is = |state, net| join_state((state, net), "Home");
        assert_eq!(is(Some("connected"), Some("Home")), Join::Joined);
        assert_eq!(is(Some("connected"), Some("Other")), Join::Working);
        assert_eq!(is(Some("connected"), Some("Home ")), Join::Working);
        assert_eq!(is(Some("connecting"), Some("Home")), Join::Working);
        assert_eq!(is(Some("disconnected"), None), Join::Refused);
        assert_eq!(is(None, None), Join::Working);
    }

    #[test]
    fn wifi_file_name_and_bars() {
        // Helper to test iwd_file_name
        let test_name = |ssid: &str, sec: &str, expected: &str| {
            assert_eq!(
                iwd_file_name(ssid, sec),
                expected,
                "iwd_file_name({:?}, {:?})",
                ssid,
                sec
            );
        };

        // iwd_file_name test cases
        test_name("Home", "psk", "Home.psk");
        test_name("My Net-2_a", "open", "My Net-2_a.open");
        test_name("Home", "8021x", "Home.8021x");
        test_name("a/b", "psk", "=612f62.psk");
        test_name("caf\u{e9}", "psk", "=636166c3a9.psk");
        test_name("\u{1F600}", "open", "=f09f9880.open");
        test_name("", "psk", "=.psk");

        // Bars monotonicity: as d increases, bars never decreases
        for d in -100..=-20 {
            let prev = bars(d);
            let next = bars(d + 1);
            assert!(prev <= next, "bars({}) should not decrease", d);
        }

        // Specific bars values
        assert_eq!(bars(-100), 0, "bars(-100)");
        assert_eq!(bars(-20), 4, "bars(-20)");
        assert_eq!(bars(-60), 4, "bars(-60)");
        assert_eq!(bars(-61), 3, "bars(-61)");
        assert_eq!(bars(-67), 3, "bars(-67)");
        assert_eq!(bars(-68), 2, "bars(-68)");
        assert_eq!(bars(-75), 2, "bars(-75)");
        assert_eq!(bars(-76), 1, "bars(-76)");
        assert_eq!(bars(-85), 1, "bars(-85)");
        assert_eq!(bars(-86), 0, "bars(-86)");

        // Hundredths form
        assert_eq!(bars(-6000), 4, "bars(-6000)");
        assert_eq!(bars(-8600), 0, "bars(-8600)");

        // Clamped cases
        assert_eq!(bars(0), 4, "bars(0)");
        assert_eq!(bars(-200), 0, "bars(-200)");
        assert_eq!(bars(-20000), 0, "bars(-20000)");
    }

    #[test]
    fn wifi_check_request_keys() {
        let key = |s: &str, p: &str| check_request(s, p).err().map(|f| f.key);

        // open network: should be ok regardless of password
        assert_eq!(key("open", ""), None, "open with empty password");
        assert_eq!(
            key("open", "anything"),
            None,
            "open with non-empty password"
        );

        // psk with length issues
        assert_eq!(
            key("psk", "abcdefg"),
            Some("wifi.password_length"),
            "psk 7 chars"
        );
        assert_eq!(key("psk", "abcdefgh"), None, "psk 8 chars");
        assert_eq!(key("psk", &"a".repeat(63)), None, "psk 63 chars");
        assert_eq!(
            key("psk", &"a".repeat(65)),
            Some("wifi.password_length"),
            "psk 65 chars"
        );

        // 64 hex characters: a raw WPA key, accepted.
        let hex64 = "a".repeat(64);
        assert_eq!(key("psk", &hex64), None, "psk 64 hex chars: a raw key");

        // 64 non-hex characters: also fails length
        let nonhex64 = "g".repeat(64);
        assert_eq!(
            key("psk", &nonhex64),
            Some("wifi.password_length"),
            "psk 64 non-hex chars"
        );

        // non-ASCII characters counted by character count
        let non_ascii8 = "\u{e9}".repeat(8);
        assert_eq!(key("psk", &non_ascii8), None, "psk 8 non-ASCII chars");
        let non_ascii7 = "\u{e9}".repeat(7);
        assert_eq!(
            key("psk", &non_ascii7),
            Some("wifi.password_length"),
            "psk 7 non-ASCII chars"
        );

        // passwords containing newline or carriage return
        assert_eq!(
            key("psk", "abcd\nefgh"),
            Some("wifi.password_length"),
            "psk with newline"
        );
        assert_eq!(
            key("psk", "abcd\refgh"),
            Some("wifi.password_length"),
            "psk with carriage return"
        );

        // 8021x network
        assert_eq!(
            key("8021x", "any"),
            Some("wifi.enterprise"),
            "8021x network"
        );

        // wep network or unknown security
        assert_eq!(key("wep", ""), Some("wifi.wep"), "wep network");
        assert_eq!(key("", "abcdefgh"), Some("wifi.wep"), "unknown security");
    }

    #[test]
    fn wifi_raw_psk_hex() {
        // 64 hexadecimal characters, mixed case
        let hex64 = "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF";
        assert!(check_request("psk", hex64).is_ok());

        // 64 characters, but not all hexadecimal
        let hex64_g = format!("{}g", "a".repeat(63));
        assert!(check_request("psk", &hex64_g).is_err());

        // 8 and 63 characters, normal passphrase
        let pass8 = "a".repeat(8);
        assert!(check_request("psk", &pass8).is_ok());
        let pass63 = "a".repeat(63);
        assert!(check_request("psk", &pass63).is_ok());

        // 65 characters, too long
        let hex65 = "a".repeat(65);
        assert!(check_request("psk", &hex65).is_err());

        // psk_body for a 64-hex key returns lower-case PreSharedKey
        let body = psk_body(hex64);
        assert_eq!(
            body,
            "[Security]\nPreSharedKey=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n"
        );

        // psk_body for a normal password
        let body_pass = psk_body("pass word");
        assert_eq!(body_pass, "[Security]\nPassphrase=pass word\n");

        // psk_body escapes a leading space
        let body_lead = psk_body(" lead");
        assert_eq!(body_lead, "[Security]\nPassphrase=\\slead\n");
    }

    #[test]
    fn sweep_wifi_untested() {
        // --- bars ---------------------------------------------------------
        let bars_cases = [
            (210, 4_u8),  // abs > 200 -> dbm = 2 -> 4
            (-210, 4_u8), // abs > 200 -> dbm = -2 -> 4
            (-201, 4_u8), // abs > 200 -> dbm = -2 -> 4
            (-200, 0_u8), // abs == 200 -> dbm = -200 -> 0
            (-85, 1_u8),
            (-86, 0_u8),
            (-75, 2_u8),
            (-76, 1_u8),
            (-67, 3_u8),
            (-68, 2_u8),
            (-60, 4_u8),
            (-61, 3_u8),
            (0, 4_u8),
            (100, 4_u8),
        ];
        for &(raw, exp) in &bars_cases {
            assert_eq!(bars(raw), exp, "bars({})", raw);
        }

        // --- psk_body ----------------------------------------------------
        // 64‑hex key (all lowercase expected)
        let hex_key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let expected_hex = "[Security]\nPreSharedKey=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n";
        assert_eq!(psk_body(hex_key), expected_hex, "psk_body(hex_key)");

        // Non‑hex key: should produce Passphrase with escaped value
        let non_hex = "a b\\c\td";
        let escaped = iwd_escape(non_hex);
        let expected_pass = format!("[Security]\nPassphrase={}\n", escaped);
        assert_eq!(psk_body(non_hex), expected_pass, "psk_body(non_hex)");

        // Edge: empty string -> Passphrase=
        let empty_pass = psk_body("");
        assert!(empty_pass.contains("Passphrase="), "psk_body(empty)");
        assert_eq!(
            empty_pass, "[Security]\nPassphrase=\n",
            "psk_body(empty explicit)"
        );

        // --- quirks_say_wpa3_off -----------------------------------------
        let wpa3_off_text = "\n# some comment\nSaeDisable=driver123\n";
        assert!(
            quirks_say_wpa3_off(wpa3_off_text),
            "quirks_say_wpa3_off detects SaeDisable"
        );

        let wpa3_on_text = "\n# some comment\n";
        assert!(
            !quirks_say_wpa3_off(wpa3_on_text),
            "quirks_say_wpa3_off no SaeDisable"
        );
    }
}
