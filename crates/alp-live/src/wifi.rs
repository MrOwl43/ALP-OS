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
use std::time::Duration;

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
    let dbm = if raw.abs() > 200 { raw / 100 } else { raw };
    match dbm {
        d if d >= -60 => 4,
        d if d >= -67 => 3,
        d if d >= -75 => 2,
        d if d >= -85 => 1,
        _ => 0,
    }
}

/// Remove ANSI escape sequences (iwctl colours its tables).
fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for c2 in chars.by_ref() {
                if c2.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Parse `iwctl station <dev> get-networks`: after the header rows, each
/// row is `[>] <ssid> <security> <signal stars>`; the SSID may contain
/// spaces, the security word is the last word before the signal column.
pub fn parse_networks(output: &str) -> Vec<Network> {
    let mut nets = Vec::new();
    let mut in_table = false;
    for line in strip_ansi(output).lines() {
        let t = line.trim();
        if t.starts_with("---") {
            in_table = true;
            continue;
        }
        if !in_table || t.is_empty() || t.starts_with("Network name") {
            continue;
        }
        let connected = t.starts_with('>');
        let t = t.strip_prefix('>').unwrap_or(t).trim();
        let words: Vec<&str> = t.split_whitespace().collect();
        let Some(pos) = words
            .iter()
            .rposition(|w| matches!(*w, "open" | "psk" | "8021x" | "wep"))
        else {
            continue;
        };
        if pos == 0 {
            continue;
        }
        // Rebuild the SSID from the original text to keep inner spacing.
        let sec_at = t.rfind(&format!(" {}", words[pos])).unwrap_or(t.len());
        let ssid = t[..sec_at].trim_end().to_string();
        let signal = words
            .get(pos + 1)
            .and_then(|w| w.parse::<i32>().ok())
            .map_or(0, bars);
        if !nets.iter().any(|n: &Network| n.ssid == ssid) {
            nets.push(Network {
                ssid,
                security: words[pos].to_string(),
                signal,
                connected,
            });
        }
    }
    nets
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
    let mut v: Vec<String> = fs::read_dir("/sys/class/net")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let d = Path::new("/sys/class/net").join(n);
            d.join("wireless").exists() || d.join("phy80211").exists()
        })
        .collect();
    v.sort();
    v.into_iter().next()
}

/// `iwctl` waits for iwd without a limit; the console state asks it on
/// every poll, so a busy iwd must not hold the state up (T28).
fn iwctl(args: &[&str]) -> String {
    Command::new("timeout")
        .args(["10", "iwctl"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn set_echo(on: bool) {
    let _ = Command::new("stty")
        .arg(if on { "echo" } else { "-echo" })
        .stdin(Stdio::inherit())
        .status();
}

/// Scan and list networks, strongest first (takes about 5 seconds).
pub fn scan(dev: &str) -> Vec<Network> {
    iwctl(&["station", dev, "scan"]);
    sleep(Duration::from_secs(4));
    let mut nets = parse_networks(&iwctl(&["station", dev, "get-networks", "rssi-dbms"]));
    nets.sort_by_key(|n| std::cmp::Reverse(n.signal));
    nets
}

/// The network `dev` is connected to (`iwctl station <dev> show`).
pub fn connected_ssid(dev: &str) -> Option<String> {
    match station(&iwctl(&["station", dev, "show"])) {
        (Some(state), ssid) if state == "connected" => ssid,
        _ => None,
    }
}

/// Check a connect request before anything is stored.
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
            "This network needs a work or school login, which ALPArchive cannot use yet. Please pick another network.",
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

/// `State` and `Connected network` of `iwctl station <dev> show`.
fn station(out: &str) -> (Option<String>, Option<String>) {
    let mut state = None;
    let mut ssid = None;
    for l in strip_ansi(out).lines() {
        let t = l.trim();
        if let Some(v) = t.strip_prefix("State") {
            state = Some(v.trim().to_string());
        }
        if let Some(v) = t.strip_prefix("Connected network") {
            ssid = Some(v.trim().to_string());
        }
    }
    (state, ssid)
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

fn join_state(out: &str, ssid: &str) -> Join {
    match station(out) {
        (Some(s), Some(n)) if s == "connected" && n == ssid => Join::Joined,
        (Some(s), _) if s == "disconnected" => Join::Refused,
        _ => Join::Working,
    }
}

/// Ask iwd to join `ssid`. `iwctl station connect` waits for iwd's answer,
/// so a refused password (iwd back to "disconnected") is known at once;
/// otherwise this waits up to 20 s for "connected". (0.2.7 laptop test: a
/// wrong password took a full minute to report.)
fn try_join(dev: &str, ssid: &str) -> bool {
    iwctl(&["station", dev, "connect", ssid]);
    let mut refused = 0;
    for _ in 0..20 {
        match join_state(&iwctl(&["station", dev, "show"]), ssid) {
            Join::Joined => return true,
            // Twice in a row, so a state between two steps is not taken
            // for an answer.
            Join::Refused => {
                refused += 1;
                if refused >= 2 {
                    return false;
                }
            }
            Join::Working => refused = 0,
        }
        sleep(Duration::from_secs(1));
    }
    false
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

/// iwd main.conf text that turns WPA3 (SAE) off for one driver. iwd then
/// joins mixed WPA2/WPA3 networks with WPA2 and cannot join WPA3-only ones
/// (iwd.config(5), `[DriverQuirks].SaeDisable`, iwd 3.5 or later). It stands
/// in place of the image's file, so it keeps what that one says too.
pub fn quirks_text(driver: &str) -> String {
    format!(
        "# Written by ALPArchive: this computer's Wi-Fi did not finish WPA3 sign-in,\n\
         # so iwd uses WPA2 with it (iwd.config(5), DriverQuirks).\n\
         [DriverQuirks]\nPowerSaveDisable=*\nSaeDisable={driver}\n"
    )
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

/// Switch WPA3 off for `driver` (Some) or back on (None), on the stick.
fn set_wpa3_off(driver: Option<&str>) -> std::io::Result<()> {
    crate::archive::state_ready().map_err(std::io::Error::other)?;
    let Some(d) = driver else {
        return match fs::remove_file(IWD_QUIRKS) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => fs::File::open(IWD_DIR)?.sync_all(),
        };
    };
    let tmp = Path::new(IWD_DIR).join(".alp-main.tmp");
    // A file left by an earlier, broken write keeps its mode: start anew.
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(&tmp)?;
    f.write_all(quirks_text(d).as_bytes())?;
    f.sync_all()?;
    fs::rename(&tmp, IWD_QUIRKS)?;
    fs::File::open(IWD_DIR)?.sync_all()
}

/// A WPA3 switch-off that an earlier version wrote stands in place of the
/// image's settings without what they say: it is written again. iwd reads it
/// at its next start.
pub fn renew_quirks() {
    if let Some(d) = fs::read_to_string(IWD_QUIRKS)
        .ok()
        .and_then(|t| old_quirks(&t))
        && let Err(e) = set_wpa3_off(Some(&d))
    {
        eprintln!("alpd: the Wi-Fi settings were not renewed: {e}");
    }
}

/// The driver in a settings file that is not as [`quirks_text`] writes it.
fn old_quirks(text: &str) -> Option<String> {
    let d = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("SaeDisable="))?;
    (plain_driver(d) && text != quirks_text(d)).then(|| d.to_string())
}

/// Restart iwd (it reads main.conf only at start) and wait up to 15 s for
/// a station again; then scan so the network is known. Returns the
/// wireless interface, which iwd may have made again.
fn restart_iwd(dev: &str) -> String {
    let _ = Command::new("systemctl")
        .args(["restart", "iwd.service"])
        .stdin(Stdio::null())
        .status();
    for _ in 0..15 {
        sleep(Duration::from_secs(1));
        let d = device().unwrap_or_else(|| dev.to_string());
        if strip_ansi(&iwctl(&["station", &d, "show"]))
            .lines()
            .any(|l| l.trim().starts_with("State"))
        {
            iwctl(&["station", &d, "scan"]);
            sleep(Duration::from_secs(4));
            return d;
        }
    }
    device().unwrap_or_else(|| dev.to_string())
}

/// What a second try changes: switch WPA3 off when it was on, and back on
/// when an earlier switch-off is in place (a WPA3-only network needs it).
pub fn second_try_wpa3_off(now_off: bool) -> bool {
    !now_off
}

/// The message when neither way joined a password network.
pub const REFUSED: &str = "The network did not accept this password. Please check it and try again. \
If your router uses WPA3 only, this computer's Wi-Fi may not support WPA3: \
setting the router to WPA2/WPA3 (mixed), or using a network cable, will help.";

/// Store the password (psk) and ask iwd to connect. If a password network
/// does not join, try once more the other way: with WPA3 switched off for
/// this computer's Wi-Fi driver (some drivers say they can do WPA3 but do
/// not finish its sign-in; iwd then uses WPA2 on a mixed network), or with
/// an earlier switch-off undone. The way that joins is kept on the stick;
/// if neither joins, the earlier setting is put back, and so is the password
/// that was kept for this network: a mistyped one never replaces the one
/// that works. `progress` gets a message for the screen. Ok carries a note
/// when WPA3 was switched off.
pub fn connect(
    dev: &str,
    net: &Network,
    password: &str,
    progress: &dyn Fn(&str),
) -> Result<Option<String>, crate::fail::Fail> {
    let file = iwd_file_name(&net.ssid, "psk");
    // It holds the password: wiped from memory afterwards.
    let kept = (net.security == "psk")
        .then(|| fs::read(Path::new(IWD_DIR).join(&file)).ok())
        .flatten()
        .map(zeroize::Zeroizing::new);
    let joined = join(dev, net, password, progress);
    if joined.is_err()
        && let Some(kept) = kept
        && let Err(e) = put_network(Path::new(IWD_DIR), &file, &kept)
    {
        eprintln!("alp: Wi-Fi: the earlier password could not be put back ({e})");
    }
    joined
}

/// [`connect`] without putting the earlier password back.
fn join(
    dev: &str,
    net: &Network,
    password: &str,
    progress: &dyn Fn(&str),
) -> Result<Option<String>, crate::fail::Fail> {
    use crate::fail::Fail;
    check_request(&net.security, password)?;
    let stored = |e: std::io::Error| {
        Fail::new(
            "wifi.failed",
            format!("The password could not be stored ({e})."),
        )
    };
    if net.security == "psk" {
        write_psk(&net.ssid, password).map_err(stored)?;
    }
    if try_join(dev, &net.ssid) {
        return Ok(None);
    }
    if net.security != "psk" {
        return Err(Fail::new(
            "wifi.failed",
            "ALPArchive could not join this network. Please try again.",
        ));
    }
    let refused = || Fail::new("wifi.password_refused", REFUSED);
    let Some(driver) = driver_name(dev) else {
        return Err(refused());
    };
    let was_off = wpa3_off();
    let off = second_try_wpa3_off(was_off);
    progress("Trying again in another way…");
    eprintln!(
        "alp: Wi-Fi did not join; trying again with WPA3 {} for driver {driver}",
        if off { "off" } else { "on" }
    );
    if set_wpa3_off(off.then_some(driver.as_str())).is_err() {
        return Err(refused());
    }
    let dev2 = restart_iwd(dev);
    // iwd may have rewritten the network file after the failed try.
    write_psk(&net.ssid, password).map_err(stored)?;
    if try_join(&dev2, &net.ssid) {
        eprintln!(
            "alp: Wi-Fi joined with WPA3 {}",
            if off { "off" } else { "on" }
        );
        return Ok(off.then(|| {
            "Connected with WPA2: this computer's Wi-Fi could not finish WPA3 sign-in.".to_string()
        }));
    }
    eprintln!("alp: Wi-Fi did not join either way; the earlier setting is put back");
    if let Err(e) = set_wpa3_off(was_off.then_some(driver.as_str())) {
        eprintln!(
            "alp: Wi-Fi: the earlier WPA3 setting could not be put back ({e}); WPA3 stays {}",
            if off { "off" } else { "on" }
        );
    }
    restart_iwd(&dev2);
    Err(refused())
}

/// Interactive setup: scan, choose a network by number, type the password.
/// `next` returns the next line the user typed.
pub fn setup(next: &mut dyn FnMut() -> String) {
    let say = |s: &str| {
        print!("{s}");
        let _ = std::io::stdout().flush();
    };
    say("\x1b[H\x1b[2J\x1b[?25h ALPArchive  ·  Wi-Fi\n\n");
    let Some(dev) = device() else {
        say(" No working Wi-Fi was found on this computer. Press Enter to go back.\n");
        next();
        return;
    };
    say(" Looking for networks…\n");
    let nets: Vec<Network> = scan(&dev).into_iter().take(9).collect();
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
    if net.security == "psk" {
        say(&format!(
            " Password for {}: ",
            crate::fail::display_safe(&net.ssid, 40)
        ));
        set_echo(false);
        let pass = next();
        set_echo(true);
        say("\n");
        if !(8..=63).contains(&pass.len()) {
            say(" A Wi-Fi password has 8 to 63 characters. Press Enter to go back.\n");
            next();
            return;
        }
        if let Err(e) = write_psk(&net.ssid, &pass) {
            say(&format!(
                " Could not store the password ({e}). Press Enter to go back.\n"
            ));
            next();
            return;
        }
    } else if net.security != "open" {
        say(
            " This network needs a company login, which ALP-OS does not support. Press Enter to go back.\n",
        );
        next();
        return;
    }
    say(&format!(
        " Connecting to {}…\n",
        crate::fail::display_safe(&net.ssid, 40)
    ));
    iwctl(&["station", &dev, "connect", &net.ssid]);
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

    #[test]
    fn parses_iwctl_networks() {
        let out = "\x1b[0m                               Available networks\n\
--------------------------------------------------------------------------------\n\
      Network name                      Security            Signal\n\
--------------------------------------------------------------------------------\n\
  \x1b[1;90m> \x1b[0m Home WiFi 5G                     psk                 -5200\n\
      Cafe                              open                -8000\n\
      Office                            8021x               ****\n\
      Home WiFi 5G                      psk                 -9000\n";
        let n = parse_networks(out);
        let got: Vec<(&str, &str)> = n
            .iter()
            .map(|n| (n.ssid.as_str(), n.security.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("Home WiFi 5G", "psk"),
                ("Cafe", "open"),
                ("Office", "8021x")
            ]
        );
        assert_eq!(
            n.iter()
                .map(|n| (n.signal, n.connected))
                .collect::<Vec<_>>(),
            [(4, true), (1, false), (0, false)]
        );
        assert!(parse_networks("No networks available\n").is_empty());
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
        let t = quirks_text("brcmfmac");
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
        assert_eq!(old_quirks(old).as_deref(), Some("brcmfmac"));
        assert_eq!(old_quirks("[DriverQuirks]\nSaeDisable=*\n"), None);
        assert!(!quirks_say_wpa3_off("[DriverQuirks]\nDefaultInterface=x\n"));
    }

    #[test]
    fn second_try_goes_the_other_way() {
        assert!(second_try_wpa3_off(false));
        assert!(!second_try_wpa3_off(true));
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
        let show = |state: &str, net: &str| {
            format!(
                "                            Station: wlan0\n\
                 --------------------------------------------------------------------------------\n\
                   Settable  Property              Value\n\
                 --------------------------------------------------------------------------------\n\
                             Scanning              no\n\
                             State                 {state}\n\
                             Connected network     {net}\n"
            )
        };
        assert_eq!(join_state(&show("connected", "Home"), "Home"), Join::Joined);
        assert_eq!(
            join_state(&show("connected", "Other"), "Home"),
            Join::Working
        );
        assert_eq!(
            join_state(&show("connecting", "Home"), "Home"),
            Join::Working
        );
        assert_eq!(
            join_state("State                 disconnected", "Home"),
            Join::Refused
        );
        assert_eq!(join_state("", "Home"), Join::Working);
        assert_eq!(
            join_state(
                "\x1b[0m    State   \x1b[1mconnected\x1b[0m\n Connected network  Home",
                "Home"
            ),
            Join::Joined
        );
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

        // --- station -----------------------------------------------------
        let out1 = "State connected\nConnected network MySSID\n";
        assert_eq!(
            station(out1),
            (Some("connected".into()), Some("MySSID".into())),
            "station(out1)"
        );

        let out2 = "Connected network MySSID\n";
        assert_eq!(
            station(out2),
            (None, Some("MySSID".into())),
            "station(out2)"
        );

        let out3 = "State connected\n";
        assert_eq!(
            station(out3),
            (Some("connected".into()), None),
            "station(out3)"
        );

        let out4 = "Connected network Another\nState connected\n";
        assert_eq!(
            station(out4),
            (Some("connected".into()), Some("Another".into())),
            "station(out4) reverse order"
        );

        // --- join_state ---------------------------------------------------
        let joined_out = "State connected\nConnected network MySSID\n";
        assert_eq!(
            join_state(joined_out, "MySSID"),
            Join::Joined,
            "join_state(joined)"
        );

        let refused_out = "State disconnected\nConnected network MySSID\n";
        assert_eq!(
            join_state(refused_out, "MySSID"),
            Join::Refused,
            "join_state(refused)"
        );

        let working_out = "State connected\nConnected network Other\n";
        assert_eq!(
            join_state(working_out, "MySSID"),
            Join::Working,
            "join_state(working diff ssid)"
        );

        let working_no_ssid = "State connected\n";
        assert_eq!(
            join_state(working_no_ssid, "MySSID"),
            Join::Working,
            "join_state(working no ssid)"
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
