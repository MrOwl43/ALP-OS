// SPDX-License-Identifier: AGPL-3.0-or-later
//! ALP-OS Live (ADR 0006): the hardware report screen and the guard that
//! keeps the computer's own disks read-only while Live runs.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use alp_hw::inspect::{self, Check, HwReport, Minimums, NicKind, Status};
use alp_hw::{DiskInfo, DiskTransport};

/// GPT label of the small FAT partition on the stick that holds reports
/// (image/repart.d/30-live-report.conf). Windows shows it as a drive.
pub const REPORT_LABEL: &str = "ALP-REPORT";
const REPORT_MOUNT: &str = "/run/alp/report";
const SCREEN_FILE: &str = "/run/alp/screen.txt";
const PROFILE: &str = "/usr/share/alp/profiles/generic-x86_64.toml";
/// Name of the report file saved on the stick (empty: not saved).
pub const REPORT_NAME_FILE: &str = "/run/alp/report-file";

/// `capacity_low_percent` from the hardware profile (default 10).
pub fn capacity_low_percent() -> u64 {
    fs::read_to_string(PROFILE)
        .ok()
        .and_then(|s| s.parse::<toml::Table>().ok())
        .and_then(|t| t.get("capacity_low_percent")?.as_integer())
        .and_then(|v| u64::try_from(v).ok())
        .unwrap_or(10)
}

/// The hardware check for the API: report and checks against the profile.
pub fn hardware() -> Result<(HwReport, Vec<Check>), String> {
    let min = fs::read_to_string(PROFILE)
        .map_err(|e| format!("cannot read {PROFILE}: {e}"))
        .and_then(|s| minimums(&s))?;
    let r = inspect::inspect(&inspect::Roots::system());
    let checks = inspect::assess(&r, min);
    Ok((r, checks))
}

/// Read the minimums from the hardware profile (profiles/*.toml). The
/// profile is the only place hardware limits are defined.
pub fn minimums(profile_toml: &str) -> Result<Minimums, String> {
    let t: toml::Table = profile_toml.parse().map_err(|e| format!("profile: {e}"))?;
    let get = |k: &str| {
        t.get(k)
            .and_then(toml::Value::as_integer)
            .and_then(|v| u64::try_from(v).ok())
            .ok_or(format!("profile: missing {k}"))
    };
    Ok(Minimums {
        ram_bytes: get("min_ram_bytes")?,
        single_disk_bytes: get("min_single_disk_bytes")?,
    })
}

/// `alpctl live protect-disks`: make every disk except the one ALP-OS runs
/// from read-only in the kernel, so nothing on this system can write to it.
/// If the system disk cannot be found, every disk is protected.
/// Safe to run again for each newly added disk (udev rule).
pub fn protect_disks() -> i32 {
    // The allowance is read and acted on under the guard: never between an
    // allowance and its `--setrw` (archive::disk_guard). The disks too, so
    // that their names are from now.
    let _guard = crate::archive::disk_guard();
    let report = inspect::inspect(&inspect::Roots::system());
    let known = report.disks.iter().any(|d| d.is_system_disk);
    // The one partition the archive is on (archive::allow_write): its disk
    // stays writable, every other partition of that disk read-only.
    // By name and disk id (review G2): a stale file never allows a disk
    // plugged in later under the same name.
    let allowed_text = fs::read_to_string(crate::archive::ALLOWED).unwrap_or_default();
    // A disk a T49 format job is writing (format::ALLOWED_FORMAT, by disk
    // id = name and diskseq): left alone while the job runs, only if it is
    // an external (USB) disk.
    let mut status = 0;
    // Every disk but the stick (ADR 0022); without the stick found, every
    // disk, and none counts as external. Plain `classes`, not `classes_in`:
    // a start stick left in after an install (root read from it) is
    // protected too, it must never be written (review 0.2.88).
    for (d, class) in crate::disks::classes(&report.disks) {
        if known && class == crate::disks::Class::Stick {
            continue;
        }
        // Any disk but the system's own while a format job writes it
        // (owner 2026-12-12: a computer's own disks may be formatted from
        // Settings > Advanced too).
        if class != crate::disks::Class::Stick && crate::format::formatting(&d.id.0) {
            continue;
        }
        // A disk without partitions holds the archive itself: `allowed` is
        // the disk's own name then.
        let key = crate::archive::disk_key(&d.id.0);
        let mut allowed = match crate::archive::allowed_on(&allowed_text, &d.id.0, &key) {
            Some(a) => vec![a],
            // The partitions an export, a new name or the file manager
            // writes to now.
            None => crate::writing::allowed_on(&d.id.0, &key),
        };
        allowed.retain(|a| {
            *a == d.id.0
                || (!a.is_empty()
                    && !a.contains('/')
                    && Path::new("/sys/block").join(&d.id.0).join(a).is_dir())
        });
        if !allowed.is_empty() {
            for p in crate::archive::partitions()
                .iter()
                .filter(|p| p.disk == d.id.0 && !allowed.contains(&p.name))
            {
                let dev = format!("/dev/{}", p.name);
                match Command::new("blockdev").args(["--setro", &dev]).output() {
                    Ok(o) if o.status.success() => {}
                    other => {
                        eprintln!(
                            "ALP-OS Live: could not make {dev} read-only: {}",
                            why(&other)
                        );
                        status = 1;
                    }
                }
            }
            continue;
        }
        note_hw_read_only(&d.id.0);
        let dev = format!("/dev/{}", d.id.0);
        match Command::new("blockdev").args(["--setro", &dev]).output() {
            Ok(o) if o.status.success() => println!("ALP-OS Live: {dev} is read-only"),
            other => {
                eprintln!(
                    "ALP-OS Live: could not make {dev} read-only: {}",
                    why(&other)
                );
                status = 1;
            }
        }
    }
    status
}

/// What a failed `blockdev` said (its exit status and message), for the log.
fn why(r: &std::io::Result<std::process::Output>) -> String {
    match r {
        Ok(o) => format!("{} {}", o.status, String::from_utf8_lossy(&o.stderr).trim()),
        Err(e) => e.to_string(),
    }
}

/// Before `--setro`: a disk that is read-only already and that no run of
/// `protect-disks` marked (the marker is written before `--setro`, and read
/// after the flag, so a run in parallel cannot be mistaken for it) was
/// write-protected before ALP-OS touched it; remember that, so the backup
/// disk list can say so (`archive::hw_read_only`).
fn note_hw_read_only(disk: &str) {
    use crate::archive::{HW_RO_DIR, PROTECTED_DIR, disk_key};
    let key = disk_key(disk);
    let ro = fs::read_to_string(Path::new("/sys/block").join(disk).join("ro"))
        .is_ok_and(|v| v.trim() == "1");
    let ours = Path::new(PROTECTED_DIR).join(&key).exists();
    if ro && !ours {
        let _ = fs::create_dir_all(HW_RO_DIR)
            .and_then(|()| fs::write(Path::new(HW_RO_DIR).join(&key), ""));
    }
    let _ = fs::create_dir_all(PROTECTED_DIR)
        .and_then(|()| fs::write(Path::new(PROTECTED_DIR).join(&key), ""));
}

/// `alpctl live splash`: shown on tty1 early in boot, so the screen is not
/// dark until the kiosk (or the text screen) appears (ported from PR #7).
pub fn splash() -> i32 {
    print!(
        "\x1b[H\x1b[2J\x1b[?25l\n\n {}\n\n ALPArchive is starting. This can take up to a minute.\n Nothing on this computer's disks is deleted or formatted.\n",
        paint("\x1b[1m", "ALPArchive", true)
    );
    let _ = std::io::stdout().flush();
    0
}

/// `alpctl live report`: inspect, save the report to the stick, print it
/// (journal) and prepare the screen for `alpctl live screen`.
pub fn report() -> i32 {
    let min = match fs::read_to_string(PROFILE)
        .map_err(|e| e.to_string())
        .and_then(|s| minimums(&s))
    {
        Ok(m) => m,
        Err(e) => {
            eprintln!("ALP-OS Live: cannot read {PROFILE}: {e}");
            return 1;
        }
    };
    let r = inspect::inspect(&inspect::Roots::system());
    let checks = inspect::assess(&r, min);
    let now = now_utc();
    let text = render(&r, &checks, &now, false);
    let saved = save(&r, &text, &now);
    // Whole or not at all: the screen may read it now.
    let publish = |at: &str, text: &str| {
        let new = format!("{at}.new");
        if let Err(e) = fs::write(&new, text).and_then(|()| fs::rename(&new, at)) {
            eprintln!("ALP-OS Live: {at}: {e}");
        }
    };
    let _ = fs::create_dir_all("/run/alp");
    publish("/run/alp/hwreport.txt", &text);
    publish(REPORT_NAME_FILE, saved.as_deref().unwrap_or(""));
    let mut screen = render(&r, &checks, &now, true);
    screen += &match &saved {
        Ok(name) => format!(
            "\n {} Report saved on the stick: drive {REPORT_LABEL}, file {name}\n",
            paint("\x1b[1;32m", "■", true)
        ),
        Err(e) => format!(
            "\n {} The report could not be saved on the stick ({e}).\n",
            paint("\x1b[1;33m", "■", true)
        ),
    };
    publish(SCREEN_FILE, &screen);
    println!("{text}");
    println!("SAVED: {}", saved.as_deref().unwrap_or("no"));
    let _ = std::io::stdout().flush();
    0
}

/// The installed version's graphical screen (alp-screen.service). When it
/// stopped for good (too many restarts), this text screen took tty1 over.
const SCREEN_UNIT: &str = "alp-screen.service";
const SCREEN_UNIT_FILE: &str = "/usr/lib/systemd/system/alp-screen.service";

/// The lines that open the text screen on the installed version (owner,
/// 2026-12-01): the system still runs and the files are safe; only the
/// picture screen is hidden; one key brings it back. Empty on the frozen
/// Live version, which has no such unit.
pub fn screen_back_hint(installed: bool) -> &'static str {
    if installed {
        concat!(
            "\n ALPArchive is running. Your files are safe.\n",
            " Only the picture screen is hidden: to save power, or because of a fault.\n",
            " Phones keep backing up as usual.\n\n",
            " To bring the normal screen back, type s and press Enter.\n\n",
        )
    } else {
        ""
    }
}

/// The systemctl calls that bring the normal screen back: forget its past
/// failures (it gave up after too many restarts), then start it without
/// waiting. Starting it stops this text screen (alp-screen.service has
/// Conflicts=alp-live-screen.service), so nobody has to sign in.
pub fn screen_back_calls() -> [&'static [&'static str]; 2] {
    [
        &["reset-failed", SCREEN_UNIT],
        &["--no-block", "start", SCREEN_UNIT],
    ]
}

/// `alpctl live screen-back` (and "s" on the text screen): see
/// [`screen_back_calls`]. 0 when the start was asked.
pub fn screen_back() -> i32 {
    let [reset, start] = screen_back_calls();
    let _ = Command::new("systemctl").args(reset).status();
    match Command::new("systemctl").args(start).status() {
        Ok(s) if s.success() => 0,
        Ok(s) => {
            eprintln!("alpctl live screen-back: systemctl answered {s}");
            1
        }
        Err(e) => {
            eprintln!("alpctl live screen-back: {e}");
            1
        }
    }
}

/// The hardware report part of the text screen. The installed version
/// shows none: it opens with what matters (screen_back_hint), and the long
/// report pushed those lines off the top of tty1 (25 rows with the large
/// console font; T-SCREEN-02, CI 2026-12-15, once alp-live-report ran on
/// the installed version too). The report stays on the ALP-REPORT drive.
fn screen_report(installed: bool, saved: Option<String>) -> String {
    if installed {
        String::new()
    } else {
        saved.unwrap_or_else(|| " Hardware report not available.\n".into())
    }
}

/// `alpctl live screen`: draw the saved report on tty1 and keep the home
/// network line current (cable, address). Runs until the computer stops.
pub fn screen() -> i32 {
    let installed = Path::new(SCREEN_UNIT_FILE).exists();
    let mut saved: Option<String> = None;
    // Lines typed on the keyboard arrive through a channel, so the screen
    // keeps updating while it waits for Enter.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            if tx.send(line.unwrap_or_default()).is_err() {
                break;
            }
        }
    });
    let mut last = String::new();
    loop {
        // The report may come after this screen did.
        if saved.is_none() {
            saved = fs::read_to_string(SCREEN_FILE).ok();
        }
        let net = network_status();
        // Drawn again when anything on it changed, not only the network.
        let page = {
            let report = screen_report(installed, saved.clone());
            let mut wifi_hint = String::new();
            if crate::wifi::device().is_some() {
                wifi_hint += " To connect to Wi-Fi, type w and press Enter.\n";
            }
            wifi_hint += &archive_line();
            let top = screen_back_hint(installed);
            let end = if installed {
                " To switch the computer off, press the power button briefly.\n"
            } else {
                " Nothing on this computer's disks is deleted or formatted.\n To finish, press the power button briefly; the computer turns off.\n"
            };
            format!("\x1b[H\x1b[2J\x1b[?25l{top}{report}\n{net}\n{wifi_hint}{end}")
        };
        if page != last {
            let _ = fs::write("/run/alp/network.txt", &net);
            print!("{page}");
            let _ = std::io::stdout().flush();
            last = page;
        }
        let line = rx.recv_timeout(std::time::Duration::from_secs(2));
        if line == Err(std::sync::mpsc::RecvTimeoutError::Disconnected) {
            // The keyboard's line ended: this would go round without a
            // pause, and no key would do anything. The unit starts it again.
            eprintln!("ALP-OS: the text screen has no keyboard any more; it starts again");
            return 1;
        }
        if let Ok(line) = line {
            match line.trim() {
                "w" | "W" if crate::wifi::device().is_some() => {
                    crate::wifi::setup(&mut || rx.recv().unwrap_or_default())
                }
                "a" | "A" => crate::archive::setup(&mut || rx.recv().unwrap_or_default()),
                "s" | "S" if installed => {
                    println!(" Bringing the normal screen back...");
                    let _ = std::io::stdout().flush();
                    if screen_back() != 0 {
                        println!(" The normal screen could not be started. Restart the computer.");
                        let _ = std::io::stdout().flush();
                        std::thread::sleep(std::time::Duration::from_secs(5));
                    }
                }
                _ => {}
            }
            last.clear();
        }
    }
}

/// Archive status line for the screen.
fn archive_line() -> String {
    if crate::archive::is_open() {
        format!(
            " {} Archive: open and encrypted.\n",
            paint("\x1b[1;32m", "■", true)
        )
    } else {
        " To choose where to keep your archive, type a and press Enter.\n".into()
    }
}

/// One network port (wired or Wi-Fi) as the screen and the API show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    pub name: String,
    pub wifi: bool,
    /// Cable in, or Wi-Fi joined.
    pub carrier: bool,
    /// Home-network IPv4 address.
    pub address: Option<String>,
}

/// Physical network ports and their state (sysfs and `ip`).
pub fn ports() -> Vec<Port> {
    let net = Path::new("/sys/class/net");
    let mut out = Vec::new();
    // Asked once for all of them: the state asks every 2 seconds.
    let all = Command::new("ip")
        .args(["-4", "-o", "addr", "show", "scope", "global"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    for name in fs::read_dir(net)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
    {
        let dir = net.join(&name);
        if !dir.join("device").exists() {
            continue;
        }
        let wifi = dir.join("wireless").exists() || dir.join("phy80211").exists();
        let carrier = fs::read_to_string(dir.join("carrier")).is_ok_and(|c| c.trim() == "1");
        let address = address_of(&all, &name);
        out.push(Port {
            name,
            wifi,
            carrier,
            address,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The first address of the port `name` in `ip -4 -o addr show` output
/// (`2: eth0    inet 192.168.1.5/24 …`; a VLAN is named `eth0.5@eth0`).
fn address_of(out: &str, name: &str) -> Option<String> {
    out.lines()
        .find(|l| {
            l.split_whitespace()
                .nth(1)
                .is_some_and(|n| n.split('@').next() == Some(name))
        })
        .and_then(parse_ip_addr)
}

/// First address in `ip -4 -o addr show` output.
pub fn parse_ip_addr(out: &str) -> Option<String> {
    let mut it = out.split_whitespace().skip_while(|w| *w != "inet");
    it.nth(1)
        .and_then(|a| a.split('/').next())
        .map(str::to_string)
}

/// The address phones should use: wired first, then Wi-Fi.
/// Every IPv4 address of the home network ports, wired first.
pub fn addresses(ports: &[Port]) -> Vec<String> {
    let mut v: Vec<&Port> = ports.iter().filter(|p| p.address.is_some()).collect();
    v.sort_by_key(|p| (!p.carrier, p.wifi));
    v.iter().filter_map(|p| p.address.clone()).collect()
}

/// Never one whose cable is out: it keeps its address for a while, and no
/// phone can reach it.
pub fn main_address(ports: &[Port]) -> Option<String> {
    let mut v: Vec<&Port> = ports
        .iter()
        .filter(|p| p.carrier && p.address.is_some())
        .collect();
    v.sort_by_key(|p| p.wifi);
    v.first().and_then(|p| p.address.clone())
}

/// One line per network port, wired or Wi-Fi: link state and IPv4 address.
fn network_status() -> String {
    let mut lines = Vec::new();
    for p in ports() {
        let kind = if p.wifi { "Wi-Fi" } else { "Home network" };
        let name = &p.name;
        lines.push(match (p.carrier, p.address) {
            (true, Some(a)) => format!(
                " {} {kind}: connected on {name}, address {a}",
                paint("\x1b[1;32m", "■", true)
            ),
            (true, None) => format!(
                " {} {kind}: {} on {name}, waiting for an address",
                paint("\x1b[1;33m", "■", true),
                if p.wifi { "joined" } else { "cable connected" }
            ),
            (false, _) => format!(
                " {} {kind}: {} {name}",
                paint("\x1b[2m", "■", true),
                if p.wifi {
                    "not connected on"
                } else {
                    "no cable in"
                }
            ),
        });
    }
    if lines.is_empty() {
        lines.push(format!(
            " {} Home network: no wired or Wi-Fi port works. Plug in a USB-Ethernet adapter and a network cable.",
            paint("\x1b[1;33m", "■", true)
        ));
    }
    lines.join("\n")
}

fn paint(code: &str, s: &str, color: bool) -> String {
    if color {
        format!("{code}{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

fn tag(s: Status, color: bool) -> String {
    match s {
        Status::Ok => paint("\x1b[1;32m", "[ OK ]", color),
        Status::Note => paint("\x1b[1;33m", "[NOTE]", color),
        Status::Fail => paint("\x1b[1;31m", "[FAIL]", color),
    }
}

/// The report, as text (`color` = false, saved to the file) or for the
/// screen (`color` = true: ANSI colours and box lines from the console
/// font's character set).
/// The name of this build for the report's header: the image's release
/// name (`/usr/lib/alp/release`, "ALP-OS Live alpha 0.2.6"), or the
/// program's own version outside an image.
fn release_name() -> String {
    release_name_of(
        std::fs::read_to_string("/usr/lib/alp/release")
            .ok()
            .as_deref(),
    )
}

fn release_name_of(file: Option<&str>) -> String {
    file.and_then(|t| t.lines().next())
        .map(str::trim)
        .filter(|l| {
            !l.is_empty() && l.len() <= 60 && l.chars().all(|c| c.is_ascii_graphic() || c == ' ')
        })
        .map_or_else(
            || format!("ALP-OS Live {}", env!("CARGO_PKG_VERSION")),
            str::to_string,
        )
}

pub fn render(r: &HwReport, checks: &[Check], now: &str, color: bool) -> String {
    let mut o = String::new();
    let width = 74;
    let title = "ALPArchive  ·  Hardware check";
    if color {
        let _ = writeln!(o, " ┌{}┐", "─".repeat(width));
        let _ = writeln!(o, " │ \x1b[1m{title:<w$}\x1b[0m│", w = width - 1);
        let _ = writeln!(
            o,
            " │ {:<w$}│",
            format!("{}  ·  {now}", release_name()),
            w = width - 1
        );
        let _ = writeln!(o, " └{}┘", "─".repeat(width));
    } else {
        let _ = writeln!(o, "{title}\n{}  ·  {now}\n", release_name());
    }
    let worst = checks
        .iter()
        .map(|c| c.status)
        .max_by_key(|s| *s as u8)
        .unwrap_or(Status::Ok);
    let (code, verdict) = match worst {
        Status::Ok => ("\x1b[1;32m", "This computer can run ALPArchive."),
        Status::Note => (
            "\x1b[1;32m",
            "This computer can run ALPArchive. Read the notes below.",
        ),
        Status::Fail => (
            "\x1b[1;31m",
            "This computer cannot run ALPArchive as it is. See below.",
        ),
    };
    let _ = writeln!(
        o,
        " Computer: {}\n",
        crate::fail::display_safe(&r.machine, 60)
    );
    let _ = writeln!(o, " {}\n", paint(code, verdict, color));
    for c in checks {
        let _ = writeln!(o, " {} {:<20} {}", tag(c.status, color), c.item, c.value);
        let code = check_code(c, r)
            .map(|k| format!(" Code: {k}"))
            .unwrap_or_default();
        if !c.advice.is_empty() || !code.is_empty() {
            let _ = writeln!(
                o,
                "        {:<20} {}",
                "",
                paint("\x1b[2m", &format!("→ {}{code}", c.advice), color)
            );
        }
    }
    let rule = if color {
        paint("\x1b[2m", &"─".repeat(width + 2), true)
    } else {
        "-".repeat(width + 2)
    };
    let _ = writeln!(o, "\n {rule}\n Disks");
    for d in &r.disks {
        let _ = writeln!(
            o,
            "   {:<9} {:<6} {:>8}  {:<28} {}",
            d.id.0,
            transport(d),
            inspect::gb(d.size_bytes),
            clip(&crate::fail::display_safe(&d.model, 28), 28),
            role(d)
        );
    }
    let _ = writeln!(o, " Network");
    if r.nics.is_empty() {
        let _ = writeln!(o, "   none found");
    }
    for n in &r.nics {
        let kind = if n.kind == NicKind::Wired {
            "wired"
        } else {
            "Wi-Fi"
        };
        let _ = writeln!(
            o,
            "   {:<16} {:<6} {}{}{}",
            n.name,
            kind,
            n.driver,
            if n.usb { " (USB)" } else { "" },
            if !n.working {
                " (not working: driver or firmware missing)"
            } else {
                ""
            }
        );
    }
    o
}

/// Error code (errors/catalog.toml) for a check that is not fine.
pub fn check_code(c: &Check, r: &HwReport) -> Option<&'static str> {
    match (c.item, c.status) {
        (_, Status::Ok) if c.item != "Graphics" => None,
        ("Memory", Status::Fail) => Some("ALP-HW-100"),
        ("Processor", Status::Fail) => Some("ALP-HW-101"),
        ("Startup (UEFI)", Status::Fail) => Some("ALP-HW-102"),
        ("Security chip (TPM)", _) => Some("ALP-HW-103"),
        ("Secure Boot", _) if r.secure_boot == Some(true) => Some("ALP-HW-104"),
        ("Storage", Status::Fail) => Some(if r.disks.iter().any(inspect::is_internal) {
            "ALP-HW-106"
        } else {
            "ALP-HW-105"
        }),
        ("Graphics", _) if r.gpus.is_empty() => Some("ALP-HW-107"),
        ("Wired network", _) => Some(if r.nics.iter().any(|n| n.kind == NicKind::Wired) {
            "ALP-NET-102"
        } else {
            "ALP-NET-100"
        }),
        _ => None,
    }
}

/// Code shown when the report could not be saved on the stick.
pub const REPORT_NOT_SAVED: &str = "ALP-HW-108";

fn transport(d: &DiskInfo) -> &'static str {
    match d.transport {
        DiskTransport::Nvme => "NVMe",
        DiskTransport::Sata => "SATA",
        DiskTransport::Usb => "USB",
        DiskTransport::Virtio => "virtio",
        DiskTransport::Other => "other",
    }
}

fn role(d: &DiskInfo) -> &'static str {
    if d.is_system_disk {
        "this stick (ALP-OS)"
    } else if inspect::is_internal(d) {
        "internal, read-only"
    } else {
        "external, read-only"
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.into()
    } else {
        s.chars().take(n - 1).chain(['…']).collect()
    }
}

/// Write the report to the stick's report partition, found by partition
/// UUID on the system disk only (never by label alone: another disk could
/// carry the same label). Returns the file name.
fn save(r: &HwReport, text: &str, now: &str) -> Result<String, String> {
    let name = file_name(&r.machine, now);
    save_as(r, &name, text)
}

/// Write `text` as file `name` on the stick's report partition. The name it
/// got: a second one in the same minute does not take the place of the
/// first.
fn save_as(r: &HwReport, name: &str, text: &str) -> Result<String, String> {
    let mut got = name.to_string();
    on_report_drive(r, |dir| {
        let mut f = new_file(dir, name)
            .map_err(|e| e.to_string())
            .map(|(f, n)| {
                got = n;
                f
            })?;
        f.write_all(text.replace('\n', "\r\n").as_bytes())
            .map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())
    })?;
    Ok(got)
}

fn new_file(dir: &Path, name: &str) -> std::io::Result<(fs::File, String)> {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, "txt"));
    for n in 1..100 {
        let name = if n == 1 {
            name.to_string()
        } else {
            format!("{stem}-{n}.{ext}")
        };
        match fs::File::create_new(dir.join(&name)) {
            Ok(f) => return Ok((f, name)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no free name"))
}

/// `on_report_drive` when the stick has no ALP-REPORT drive.
pub const NO_REPORT_DRIVE: &str = "report drive not found";

/// `dir` is a mount point (`/proc/self/mountinfo`, field 5).
fn is_mountpoint(dir: &str) -> bool {
    crate::mountinfo()
        .unwrap_or_default()
        .lines()
        .any(|l| l.split(' ').nth(4) == Some(dir))
}

/// The report partition of the disk ALP-OS started from (the stick, or an
/// installed disk since 0.2.89; disks installed before have none): its
/// device and size.
fn report_part_in(r: &HwReport) -> Option<(String, u64)> {
    r.disks
        .iter()
        .filter(|d| d.is_system_disk)
        .flat_map(|d| &d.partitions)
        .find(|p| p.label == REPORT_LABEL && !p.partition_uuid.is_empty())
        .map(|p| {
            (
                format!("/dev/disk/by-partuuid/{}", p.partition_uuid),
                p.size_bytes,
            )
        })
}

pub fn report_part() -> Option<(String, u64)> {
    report_part_in(&inspect::inspect(&inspect::Roots::system()))
}

/// One user of the report drive at a time (the boot log runs every minute,
/// next to reports and diagnoses).
fn report_lock() -> Result<fs::File, String> {
    fs::create_dir_all("/run/alp").map_err(|e| e.to_string())?;
    let guard = fs::File::create("/run/alp/report.lock").map_err(|e| e.to_string())?;
    // Bounded: the shutdown line must not wait behind a stuck boot log.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match guard.try_lock() {
            Ok(()) => return Ok(guard),
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(200))
            }
            Err(fs::TryLockError::WouldBlock) => return Err("report drive busy".into()),
            Err(fs::TryLockError::Error(e)) => return Err(e.to_string()),
        }
    }
}

/// `f` with the report partition's device, while nothing of ALP-OS has it
/// mounted.
pub(crate) fn while_report_is_free(
    f: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    let (dev, _) = report_part().ok_or(NO_REPORT_DRIVE)?;
    let _guard = report_lock()?;
    f(&dev)
}

/// Written when this start has looked the report drive over.
const REPORT_REPAIRED: &str = "/run/alp/report-repaired";

/// A power cut in the middle of a write leaves faults on the report drive
/// (FAT, no journal), and each later write could make them worse: once per
/// start, before the first write, it is repaired (`fsck.vfat -a`, 64 MiB).
/// Whatever comes of it, the drive is used as before.
fn repair_report_once(dev: &str) {
    if Path::new(REPORT_REPAIRED).exists() {
        return;
    }
    // Never under somebody who has it open: the full file manager keeps the
    // drive mounted (`O_EXCL` on a block device: refused while in use).
    use std::os::unix::fs::OpenOptionsExt;
    let free = fs::OpenOptions::new()
        .read(true)
        .custom_flags(0o200)
        .open(dev);
    if let Err(e) = free {
        eprintln!("ALP-OS Live: report drive not looked over: {e}");
        return;
    }
    // Noted first: a program that hangs on a dying stick is not asked twice.
    let _ = fs::write(REPORT_REPAIRED, "");
    let done = Command::new("timeout")
        .args(REPORT_REPAIR)
        .arg(dev)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output();
    match done {
        Ok(o) if o.status.code() == Some(0) => {}
        Ok(o) => eprintln!(
            "ALP-OS Live: report drive looked over ({}): {}",
            o.status,
            String::from_utf8_lossy(&o.stdout).trim()
        ),
        Err(e) => eprintln!("ALP-OS Live: report drive not looked over: {e}"),
    }
}

/// `timeout` and its arguments before the partition. Short enough for the
/// first boot log (30 s, `alp-live-bootlog-early.service`).
const REPORT_REPAIR: [&str; 4] = ["--kill-after=2", "12", "fsck.vfat", "-a"];

/// Mount the report partition, run `f` in it, unmount.
fn on_report_drive(
    r: &HwReport,
    f: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let (dev, _) = report_part_in(r).ok_or(NO_REPORT_DRIVE)?;
    let _guard = report_lock()?;
    // A user that was killed while the drive was mounted (unit timeout)
    // leaves the mount; with the lock held, any mount here is such a one.
    for _ in 0..4 {
        if !is_mountpoint(REPORT_MOUNT) {
            break;
        }
        eprintln!("ALP-OS Live: unmounting a stale {REPORT_MOUNT}");
        if let Err(e) = run("umount", &[REPORT_MOUNT]) {
            eprintln!("ALP-OS Live: {e}");
        }
    }
    // Never mounted over another one, which would stay hidden below.
    if is_mountpoint(REPORT_MOUNT) {
        return Err("the report drive is still in use".into());
    }
    fs::create_dir_all(REPORT_MOUNT).map_err(|e| e.to_string())?;
    repair_report_once(&dev);
    run(
        "mount",
        &[
            "-t",
            "vfat",
            "-o",
            "nosuid,nodev,noexec,flush",
            &dev,
            REPORT_MOUNT,
        ],
    )?;
    let result = f(Path::new(REPORT_MOUNT));
    let unmounted = run("umount", &[REPORT_MOUNT]);
    result.and(unmounted)
}

/// File on the ALP-REPORT drive with one line per shutdown (T15).
pub const SHUTDOWN_LOG: &str = "shutdown-log.txt";
/// Shutdowns kept in it.
const SHUTDOWN_LINES: usize = 200;

/// `old` (CRLF or LF) with `line` added, only the last `keep` lines, LF.
pub fn log_with(old: &str, line: &str, keep: usize) -> String {
    let mut v: Vec<&str> = old.lines().map(|l| l.trim_end_matches('\r')).collect();
    v.push(line.trim());
    v.retain(|l| !l.is_empty());
    let start = v.len().saturating_sub(keep);
    v[start..].join("\n") + "\n"
}

/// Add `line` to `shutdown-log.txt` on the stick's ALP-REPORT drive.
pub fn shutdown_log(line: &str) -> Result<(), String> {
    let r = inspect::inspect(&inspect::Roots::system());
    on_report_drive(&r, |dir| {
        let path = dir.join(SHUTDOWN_LOG);
        // One that cannot be read now is not an empty one.
        let old = match fs::read(&path) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.to_string()),
        };
        let text = log_with(&old, line, SHUTDOWN_LINES).replace('\n', "\r\n");
        let new = dir.join("shutdown-log.tmp");
        fs::File::create(&new)
            .and_then(|mut f| {
                f.write_all(text.as_bytes())?;
                f.sync_all()
            })
            .and_then(|()| fs::rename(&new, &path))
            .map_err(|e| e.to_string())
    })
}

/// Boot log on the ALP-REPORT drive (T29): this start and the four before
/// it (T44: a start that hung is often followed by several tries).
pub const BOOT_LOG: &str = "boot-log.txt";
pub const BOOT_LOG_PREV: &str = "boot-log-previous.txt";
/// Older starts: `boot-log-2.txt` (two starts ago) to `boot-log-4.txt`.
const BOOT_LOG_OLDER: [&str; 3] = ["boot-log-2.txt", "boot-log-3.txt", "boot-log-4.txt"];

/// The names in rotation order, newest first.
fn boot_log_names() -> Vec<&'static str> {
    let mut v = vec![BOOT_LOG, BOOT_LOG_PREV];
    v.extend(BOOT_LOG_OLDER);
    v
}

/// A new start: every boot log moves one place older; the oldest goes.
fn rotate_boot_logs(dir: &Path) -> Result<(), String> {
    let names = boot_log_names();
    // The newest moves last. Without it there is nothing to move: an earlier
    // try did, and stopped before it noted this start (K040-02).
    if !dir.join(BOOT_LOG).exists() {
        return Ok(());
    }
    for w in names.windows(2).rev() {
        let from = dir.join(w[0]);
        if from.exists() {
            fs::rename(&from, dir.join(w[1])).map_err(|e| format!("{}: {e}", w[0]))?;
        }
    }
    Ok(())
}
/// Marks the boot that `boot-log.txt` belongs to (`/proc/sys/kernel/random/boot_id`).
const BOOT_LOG_ID: &str = "boot-log.id";

/// Run `cmd` with at most `secs` (coreutils `timeout`), stdout and stderr.
fn out_bounded(secs: u32, cmd: &str, args: &[&str]) -> String {
    let secs = secs.to_string();
    match Command::new("timeout")
        .arg(&secs)
        .arg(cmd)
        .args(args)
        .output()
    {
        Ok(o) => {
            let mut t = String::from_utf8_lossy(&o.stdout).into_owned();
            if cmd == "journalctl" {
                t = without_descriptions(&t);
            }
            t += &String::from_utf8_lossy(&o.stderr);
            if o.status.code() == Some(124) {
                t += &format!("({cmd}: no answer within {secs} s)\n");
            }
            t
        }
        Err(e) => format!("({cmd}: {e})\n"),
    }
}

/// `journalctl` arguments for the screen lines of the boot log: the kernel's
/// messages about the firmware framebuffer, the console and the graphics
/// drivers, and about programs that crashed (0.2.95 laptop test: the screen
/// ended and no line said why). Fixed text; nothing typed reaches it.
const SCREEN_LOG_ARGS: [&str; 10] = [
    "-k",
    "-b",
    "--no-pager",
    "-o",
    "short-monotonic",
    "-n",
    "150",
    "-g",
    "efifb|fbcon|Console:|frame buffer device|i915|nouveau|vgaarb|fb0|simpledrm|segfault|traps:",
    "-q",
];

/// Programs the kernel ended because the memory was used up. Such an ending
/// looks like a crash everywhere else in the log.
const MEMORY_LOG_ARGS: [&str; 10] = [
    "-k",
    "-b",
    "--no-pager",
    "-o",
    "short-iso",
    "-n",
    "40",
    "-g",
    "Killed process|oom-kill:|Out of memory",
    "-q",
];

/// ALPArchive's own units, in start order.
const BOOT_UNITS: [&str; 19] = [
    // How long the loading screen was there (ADR 0075).
    "plymouth-start.service",
    "alp-screen-warm.service",
    "plymouth-quit.service",
    "alp-live-protect.service",
    "alp-live-state.service",
    "alp-live-report.service",
    "alpd.service",
    "alp-kiosk.service",
    // The installed system's screen: its exit code says if it crashed.
    "alp-screen.service",
    "alp-live-screen.service",
    "alp-live-index.service",
    "alp-live-archive.service",
    "alp-immich-images.service",
    "alp-immich.service",
    "user@50000.service",
    "nginx.service",
    // Which phone came from outside the home, direct or by the relay.
    "alp-tunnel.service",
    "iwd.service",
    // The maintenance login (Ctrl+Alt+F2; T38: it failed on a laptop).
    LOGIN_UNIT,
];
const LOGIN_UNIT: &str = "getty@tty2.service";

/// `systemctl --failed` without the last column. What somebody runs with
/// `systemd-run` has its whole command line there (ADR 0062).
fn names_only(list: &str) -> String {
    list.lines()
        .map(|l| l.split_whitespace().take(4).collect::<Vec<_>>().join(" ") + "\n")
        .collect()
}

/// systemd's own lines without a unit's description, for the same reason:
/// `Failed to start run-u7.service - curl -u name:password.`
fn without_descriptions(log: &str) -> String {
    log.lines()
        .map(|l| {
            let cut = [".service - ", ".scope - ", ".timer - ", ".mount - "]
                .iter()
                .filter_map(|e| l.find(e).map(|at| at + e.len() - " - ".len()))
                .min()
                .filter(|_| l.contains(" systemd["));
            format!("{}\n", cut.map_or(l, |at| &l[..at]))
        })
        .collect()
}

/// The boot log: what still waits (jobs), what failed, the state of
/// ALPArchive's units and their messages, warnings of the whole system.
/// No secrets: ALPArchive never logs passwords or keys, nginx logs paths
/// without query strings, and lines about the Secret folder are left out
/// ([`for_others`]).
pub fn boot_log_text(now: &str) -> String {
    let mut t = format!(
        "ALPArchive boot log, {now} (updated every minute at first, then every hour and when a program fails)\n\n== Version ==\n"
    );
    t += &fs::read_to_string("/usr/lib/alp/build").unwrap_or_else(|_| "(unknown)\n".into());
    t += "\n== The way this start took ==\n";
    t += &crate::startway::text(Path::new("/"));
    t += "\n== Up for ==\n";
    t += &fs::read_to_string("/proc/uptime").unwrap_or_default();
    t += "\n== Waiting jobs (a stuck start shows here) ==\n";
    t += &out_bounded(10, "systemctl", &["list-jobs", "--no-pager"]);
    t += "\n== Failed units ==\n";
    t += &names_only(&out_bounded(
        10,
        "systemctl",
        &["--failed", "--no-pager", "--plain", "--no-legend"],
    ));
    t += "\n== ALPArchive units ==\n";
    let mut args = vec!["status", "--no-pager", "-n", "0"];
    // The login's state without its processes: `status` lists what is typed
    // after a program's name there (ADR 0062).
    args.extend(BOOT_UNITS.iter().filter(|u| **u != LOGIN_UNIT));
    t += &out_bounded(15, "systemctl", &args);
    t += &out_bounded(
        5,
        "systemctl",
        &[
            "show",
            LOGIN_UNIT,
            "-p",
            "Id,ActiveState,SubState,Result,NRestarts",
        ],
    );
    t += "\n== Screen seat (kiosk on tty1, maintenance login on tty2) ==\n";
    t += &out_bounded(5, "loginctl", &["seat-status", "seat0", "--no-pager"]);
    t += &out_bounded(5, "loginctl", &["list-sessions", "--no-pager"]);
    t += "\n== Console (alpd) answers ==\n";
    t += &out_bounded(
        8,
        "curl",
        &[
            "-s",
            "--unix-socket",
            "/run/alp/api/console.sock",
            "-o",
            "/dev/null",
            "-m",
            "5",
            "-w",
            "%{http_code} in %{time_total} s\n",
            "http://127.0.0.1:8411/",
        ],
    );
    t += "\n== Messages of ALPArchive units ==\n";
    let mut args = vec!["-b", "--no-pager", "-o", "short-iso", "-n", "400"];
    for u in BOOT_UNITS {
        args.extend(["-u", u]);
    }
    t += &out_bounded(20, "journalctl", &args);
    // Boot text size (owner, 0.2.92: it starts big and changes once): the
    // kernel prints the console size ("frame buffer device 120x33"), the
    // firmware framebuffer's mode and the graphics driver's takeover with
    // their times, so the report shows when and to what size it changes.
    t += "\n== Screen: kernel console and graphics lines (with seconds since start) ==\n";
    t += &out_bounded(10, "journalctl", &SCREEN_LOG_ARGS);
    t += "\n== Programs ended because the memory was used up (empty: none) ==\n";
    t += &out_bounded(10, "journalctl", &MEMORY_LOG_ARGS);
    t += &fs::read_to_string("/proc/meminfo")
        .unwrap_or_default()
        .lines()
        .filter(|l| {
            ["MemTotal", "MemAvailable", "SwapTotal", "SwapFree"]
                .iter()
                .any(|w| l.starts_with(w))
        })
        .fold(String::new(), |t, l| t + l + "\n");
    t += "\n== Warnings and errors (whole system) ==\n";
    t += &out_bounded(
        20,
        "journalctl",
        &[
            "-b",
            "--no-pager",
            "-o",
            "short-iso",
            "-p",
            "warning",
            "-n",
            "300",
        ],
    );
    for_others(&t) + "\n"
}

/// A log that others get to read, without the lines that tell of the Secret
/// folder: that there is one, and when it was used.
fn for_others(text: &str) -> String {
    let about = |l: &str| {
        let l = l.to_ascii_lowercase();
        // Also where it is seen while it is open (`/run/alp/secret…`).
        [
            "secret folder",
            "alp-secret",
            "gocryptfs-secret",
            "alp/secret",
        ]
        .iter()
        .any(|w| l.contains(w))
    };
    text.split('\n')
        .filter(|l| !about(l))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The Terminal's log page (docs/plans/live-terminal.md, review T6).
pub const TERM_LOGS_DIR: &str = "/run/alp-terminal-logs";
const TERM_LOGS: &str = "/run/alp-terminal-logs/logs.txt";

/// The Terminal's log page (docs/plans/live-terminal.md, review T6), written
/// as root by alpd before a session (and by `alpctl live term-logs`): the
/// boot log's text (fixed `journalctl` arguments, a fixed list of units, the
/// same text that goes on the stick). alp-terminal.service binds the folder
/// read-only into the session; nothing typed there reaches `journalctl`.
pub fn term_logs() -> i32 {
    let text = boot_log_text(&now_utc());
    // Fresh for each session: root's folder (0755) and file (0644); the
    // session's user can read them, never write them.
    term_logs_clear();
    let r = fs::create_dir(TERM_LOGS_DIR)
        .and_then(|()| fs::write(TERM_LOGS, text.as_bytes()))
        .and_then(|()| {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(TERM_LOGS_DIR, fs::Permissions::from_mode(0o755))?;
            fs::set_permissions(TERM_LOGS, fs::Permissions::from_mode(0o644))
        });
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("alp: the Terminal's log page was not written: {e}");
            1
        }
    }
}

/// Remove the Terminal's log page (the session ended).
pub fn term_logs_clear() {
    let _ = fs::remove_dir_all(TERM_LOGS_DIR);
}

/// What had failed when the boot log was last saved (in RAM).
const BOOT_LOG_SAVED: &str = "/run/alp/bootlog.saved";

/// Which units failed, and how often each of ours started again.
fn failures() -> String {
    let failed = names_only(&out_bounded(
        10,
        "systemctl",
        &["--failed", "--no-pager", "--plain", "--no-legend"],
    ));
    let mut args = vec!["show", "-p", "NRestarts"];
    args.extend(BOOT_UNITS);
    failed + &out_bounded(10, "systemctl", &args)
}

/// Is it time to write the boot log to the stick? Its timer asks every
/// minute. A start that hangs needs every minute; after a quarter of an hour
/// it is written when something new failed (`same` false) and once an hour:
/// a USB stick does not take 1440 writes a day for years.
fn boot_log_due(up: Option<u64>, saved: Option<u64>, same: bool) -> bool {
    up.is_none_or(|u| u < 15 * 60) || !same || saved.is_none_or(|s| s >= 59 * 60)
}

/// How long ago, in seconds. `None` for a time to come: the clock was set
/// back since, and nobody knows.
fn age(t: std::time::SystemTime) -> Option<u64> {
    t.elapsed().ok().map(|d| d.as_secs())
}

/// `alpctl live bootlog`: write the boot log to the ALP-REPORT drive. The
/// first write of a new boot moves the earlier logs one place older
/// (`boot-log-previous.txt`, then `boot-log-2.txt` to `-4.txt`), so a start
/// that hung can be read after the next ones (or from Windows: the drive
/// opens there). The first write comes early (alp-live-bootlog-early, T44),
/// so even a start that hangs before the timer leaves its own log.
pub fn boot_log() -> i32 {
    let state = failures();
    let up = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|u| u.split('.').next()?.parse::<u64>().ok());
    let saved = fs::metadata(BOOT_LOG_SAVED)
        .and_then(|m| m.modified())
        .ok()
        .and_then(age);
    let same = fs::read_to_string(BOOT_LOG_SAVED).is_ok_and(|s| s == state);
    if !boot_log_due(up, saved, same) {
        return 0;
    }
    let done = save_boot_log();
    if done.is_ok() {
        let _ = fs::write(BOOT_LOG_SAVED, state);
    }
    match done {
        Ok(()) => 0,
        // An installed system or another stick: nothing to do, not a failure.
        Err(e) if e == NO_REPORT_DRIVE => {
            eprintln!("ALP-OS Live: no report drive, boot log not saved");
            0
        }
        Err(e) => {
            eprintln!("ALP-OS Live: the boot log could not be saved on the stick: {e}");
            1
        }
    }
}

/// How many earlier starts the report drive keeps.
pub const EARLIER_STARTS: u8 = BOOT_LOG_OLDER.len() as u8 + 1;

/// The log of a start as people get to read it (Settings > Advanced > System
/// log): this one (`start` 0) as it is now, or an earlier one from the
/// report drive.
pub fn system_log(start: u8) -> Result<String, String> {
    if start == 0 {
        return Ok(boot_log_text(&now_utc()));
    }
    let name = *boot_log_names().get(start as usize).ok_or(NO_LOG)?;
    let mut text = String::new();
    on_report_drive(&inspect::inspect(&inspect::Roots::system()), |dir| {
        text = read_log(&dir.join(name))?;
        Ok(())
    })?;
    Ok(text)
}

/// There is no log of that start (the drive is new, or it hung too early).
pub const NO_LOG: &str = "no log of that start";
/// More of a log is not read: a damaged drive may say anything.
const LOG_MOST: u64 = 2 * 1024 * 1024;

fn read_log(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let f = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(NO_LOG.into()),
        Err(e) => return Err(e.to_string()),
    };
    let mut raw = Vec::new();
    f.take(LOG_MOST)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    // Written by an older version, perhaps: the same lines are left out.
    Ok(for_others(
        &String::from_utf8_lossy(&raw).replace("\r\n", "\n"),
    ))
}

/// Writes this start's log to the report drive now.
pub fn save_boot_log() -> Result<(), String> {
    let r = inspect::inspect(&inspect::Roots::system());
    // Asked first: the text takes seconds to gather.
    report_part_in(&r).ok_or(NO_REPORT_DRIVE)?;
    let now = now_utc();
    let text = boot_log_text(&now).replace('\n', "\r\n");
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default();
    on_report_drive(&r, |dir| {
        let id = dir.join(BOOT_LOG_ID);
        let log = dir.join(BOOT_LOG);
        if fs::read_to_string(&id).unwrap_or_default().trim() != boot.trim() {
            rotate_boot_logs(dir)?;
            fs::write(&id, boot.trim()).map_err(|e| e.to_string())?;
        }
        let tmp = dir.join("boot-log.tmp");
        let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&tmp, &log).map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod boot_log_tests {
    #[test]
    fn the_wifi_part_takes_the_kernels_wifi_lines() {
        for l in [
            "kernel: wlan0: deauthenticating from 02:00:00:00:00:01 by local choice (Reason: 15=4WAY_HANDSHAKE_TIMEOUT)",
            "kernel: b43-phy0: Loading firmware version 784.2",
            "kernel: cfg80211: Loaded X.509 cert",
        ] {
            assert!(kernel_line_wifi(l, "wlan0"), "{l}");
        }
        assert!(!kernel_line_wifi(
            "kernel: sd 2:0:0:0: [sdb] Attached SCSI disk",
            "wlan0"
        ));
    }

    #[test]
    fn the_stick_is_not_written_every_minute_for_ever() {
        let due = super::boot_log_due;
        assert!(due(Some(40), None, false));
        assert!(due(Some(800), Some(60), true));
        assert!(!due(Some(5000), Some(60), true));
        assert!(due(Some(5000), Some(60), false));
        assert!(due(Some(5000), Some(3590), true));
        assert!(due(None, Some(60), true));
        // The clock was set back after the last write.
        let now = std::time::SystemTime::now();
        let hours = std::time::Duration::from_secs(4 * 3600);
        assert_eq!(super::age(now + hours), None);
        assert!(super::age(now - hours).is_some_and(|s| s >= 4 * 3600));
        assert!(due(Some(5000), super::age(now + hours), true));
    }

    #[test]
    fn an_earlier_log_is_read_without_the_secret_folder() {
        let d = std::env::temp_dir().join(format!("alp-syslog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("boot-log-previous.txt");
        assert_eq!(super::read_log(&p), Err(super::NO_LOG.into()));
        std::fs::write(&p, b"a\r\nalpd: the Secret folder was opened\r\nb\xff\r\n").unwrap();
        assert_eq!(super::read_log(&p).unwrap(), "a\nb\u{fffd}\n");
        assert_eq!(
            super::boot_log_names().len(),
            super::EARLIER_STARTS as usize + 1
        );
        assert_eq!(super::system_log(200), Err(super::NO_LOG.into()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn nothing_of_the_secret_folder_is_given_away() {
        let t = "a\n12:00 alpd: the Secret folder was opened\n\
            12:01 systemd: Started alp-secret-folder.scope.\n\
            12:02 alpd: secret folder: 3 of 3 files moved\nb\n";
        assert_eq!(super::for_others(t), "a\nb\n");
    }

    #[test]
    fn screen_lines_use_the_kernel_log_of_this_boot_only() {
        use super::SCREEN_LOG_ARGS as a;
        assert!(a.contains(&"-k") && a.contains(&"-b"));
        assert!(a.iter().any(|x| x.contains("frame buffer device")));
        assert!(a.iter().any(|x| x.contains("segfault")));
    }

    /// Questions the 0.2.95 laptop test's log could not answer: why the
    /// screen ended, and whether an upload came direct or by the relay.
    #[test]
    fn the_screen_and_the_tunnel_are_in_the_boot_log() {
        for u in ["alp-screen.service", "alp-tunnel.service"] {
            assert!(super::BOOT_UNITS.contains(&u), "{u}");
        }
    }

    use super::*;

    #[test]
    fn five_boot_logs_rotate() {
        let d = std::env::temp_dir().join(format!("alp-bootlog-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        for start in 1..=7 {
            rotate_boot_logs(&d).unwrap();
            fs::write(d.join(BOOT_LOG), format!("start {start}")).unwrap();
        }
        let got: Vec<String> = boot_log_names()
            .iter()
            .map(|n| fs::read_to_string(d.join(n)).unwrap())
            .collect();
        assert_eq!(got, ["start 7", "start 6", "start 5", "start 4", "start 3"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_command_given_to_systemd_is_not_in_the_boot_log() {
        assert_eq!(
            super::names_only("run-u7.service loaded failed failed curl -u me:made-up\n"),
            "run-u7.service loaded failed failed\n"
        );
        let log = "2026 host systemd[1]: Failed to start run-u7.service - curl -u me:made-up.\n\
            2026 host systemd[1]: run-u7.service: Failed with result 'exit-code'.\n\
            2026 host alpd[9]: x.service - stays\n";
        assert_eq!(
            super::without_descriptions(log),
            "2026 host systemd[1]: Failed to start run-u7.service\n\
            2026 host systemd[1]: run-u7.service: Failed with result 'exit-code'.\n\
            2026 host alpd[9]: x.service - stays\n"
        );
    }
}

/// Kernel lines worth keeping for a disk problem (USB resets, I/O errors,
/// filesystems, loop and dm devices, tasks stuck waiting for a disk).
pub fn kernel_line_relevant(line: &str) -> bool {
    const WORDS: [&str; 16] = [
        "usb",
        "exfat",
        "ntfs",
        "ext4",
        "btrfs",
        "loop",
        "dm-",
        "device-mapper",
        "i/o error",
        "blk_update",
        "reset",
        "scsi",
        " sd ",
        "blocked for more than",
        "hung_task",
        "uas",
    ];
    let l = line.to_ascii_lowercase();
    WORDS.iter().any(|w| l.contains(w))
}

/// alpd lines worth keeping: jobs and the archive.
pub fn alpd_line_relevant(line: &str) -> bool {
    line.contains(crate::job::LOG_PREFIX) || line.to_ascii_lowercase().contains("archive")
}

fn last_lines(text: &str, keep: impl Fn(&str) -> bool, n: usize) -> String {
    let v: Vec<&str> = text.lines().filter(|l| keep(l)).collect();
    v[v.len().saturating_sub(n)..].join("\n")
}

/// For a diagnosis, which is asked for when something hangs.
fn out(cmd: &str, args: &[&str]) -> String {
    out_bounded(20, cmd, args)
}

/// The diagnosis text: last job status, disks, loop devices, dirty memory,
/// the job and archive lines of alpd and the disk lines of the kernel.
/// No secrets: alpd never logs any, and only these lines are taken.
pub fn diag_text(now: &str) -> String {
    let mut t = format!("ALPArchive diagnosis, {now}\n\n== Last archive job ==\n");
    t += &crate::job::read_last().unwrap_or_else(|| "(none recorded)\n".into());
    t += "\n== Disks ==\n";
    t += &out("lsblk", &["-o", "NAME,SIZE,FSTYPE,TRAN,RO,MOUNTPOINTS"]);
    t += "\n== Loop devices ==\n";
    t += &out("losetup", &["-l"]);
    t += "\n== Memory ==\n";
    t += &fs::read_to_string("/proc/meminfo")
        .unwrap_or_default()
        .lines()
        .filter(|l| {
            ["MemTotal", "MemAvailable", "Dirty", "Writeback:"]
                .iter()
                .any(|k| l.starts_with(k))
        })
        .collect::<Vec<_>>()
        .join("\n");
    t += "\n\n== alpd (jobs and archive) ==\n";
    let alpd = out(
        "journalctl",
        &[
            "-b",
            "--no-pager",
            "-o",
            "short-iso",
            "-u",
            "alpd.service",
            "-n",
            "5000",
        ],
    );
    t += &last_lines(&alpd, alpd_line_relevant, 300);
    t += "\n\n== Wi-Fi ==\n";
    t += &wifi_diag();
    t += "\n\n== Kernel (disks) ==\n";
    let kernel = out(
        "journalctl",
        &["-b", "-k", "--no-pager", "-o", "short-iso", "-n", "20000"],
    );
    t += &last_lines(&kernel, kernel_line_relevant, 300);
    for_others(&t) + "\n"
}

/// The diagnosis's Wi-Fi part: device, driver, whether WPA3 is switched
/// off for it, iwd's view of the adapter and its recent messages (iwd logs
/// no passwords; network names do appear).
fn wifi_diag() -> String {
    let Some(dev) = crate::wifi::device() else {
        return "(no Wi-Fi device)\n".into();
    };
    let mut t = format!(
        "device {dev}, driver {}, WPA3 {}\n",
        crate::wifi::driver_name(&dev)
            .as_deref()
            .unwrap_or("(unknown)"),
        if crate::wifi::wpa3_off() {
            "switched off (WPA2 only)"
        } else {
            "on"
        }
    );
    t += &out_bounded(10, "iwctl", &["station", &dev, "show"]);
    let iwd = out_bounded(
        10,
        "journalctl",
        &[
            "-b",
            "--no-pager",
            "-o",
            "short-iso",
            "-u",
            "iwd.service",
            "-n",
            "200",
        ],
    );
    t += &iwd;
    // The channel, the signal and the kind of security decide whether a radio
    // can be reached, and iwd's log has none of them but the signal.
    t += "\n-- channel rules --\n";
    t += &out_bounded(10, "iw", &["reg", "get"]);
    t += "\n-- the network's radios --\n";
    t += &crate::wifi::radios_tried(&iwd, &out_bounded(10, "iw", &["dev", &dev, "scan", "dump"]));
    // How each try to join ended (wifi.rs, `try_join`), and what the kernel's
    // Wi-Fi side said: a sign-in that got lost shows only there.
    let log = |unit: &[&str]| {
        let mut args = vec!["-b", "--no-pager", "-o", "short-iso", "-n", "20000"];
        args.extend(unit);
        out("journalctl", &args)
    };
    t += "\n-- alpd: tries to join --\n";
    t += &last_lines(
        &log(&["-u", "alpd.service"]),
        |l| l.contains("alp: Wi-Fi"),
        60,
    );
    t += "\n-- kernel --\n";
    t += &last_lines(&log(&["-k"]), |l| kernel_line_wifi(l, &dev), 120);
    t += "\n";
    t
}

/// A kernel line about the wireless interface, its driver or its channels.
fn kernel_line_wifi(line: &str, dev: &str) -> bool {
    let l = line.to_ascii_lowercase();
    l.contains(&format!("{dev}:"))
        || [
            "80211",
            "b43",
            "brcm",
            "iwlwifi",
            "ath9k",
            "ath10k",
            "ath11k",
            "ath12k",
            "mt76",
            "mt79",
            "rtw",
            "rtl8",
            "regulatory",
        ]
        .iter()
        .any(|w| l.contains(w))
}

/// All that helps to find a fault, as one text: this start's log and the
/// diagnosis (disks, jobs, Wi-Fi).
pub fn report_text() -> String {
    let now = now_utc();
    format!("{}\n\n{}", boot_log_text(&now), diag_text(&now))
}

/// "Save report" on ALP-OS's own report drive: this start's log, and the
/// diagnosis beside it.
pub fn report_save() -> Result<(), String> {
    save_boot_log()?;
    diag_save().map(|_| ())
}

/// Save the diagnosis on the stick's ALP-REPORT drive; returns its name.
pub fn diag_save() -> Result<String, String> {
    let now = now_utc();
    save_diag(&now, &diag_text(&now))
}

fn save_diag(now: &str, text: &str) -> Result<String, String> {
    let r = inspect::inspect(&inspect::Roots::system());
    save_as(&r, &diag_file_name(&r.machine, now), text)
}

/// `diag-<machine>-<YYYYMMDD-HHMM>.txt`.
pub fn diag_file_name(machine: &str, now: &str) -> String {
    file_name(machine, now).replacen("hw-", "diag-", 1)
}

/// `alpctl live diag`: save the diagnosis on the ALP-REPORT drive (the
/// owner sends that file).
pub fn diag() -> i32 {
    let now = now_utc();
    let text = diag_text(&now);
    match save_diag(&now, &text) {
        Ok(name) => {
            println!("Saved on the stick: drive {REPORT_LABEL}, file {name}");
            0
        }
        Err(e) => {
            eprintln!(
                "ALP-OS Live: the diagnosis could not be saved on the stick ({e}); here it is:"
            );
            println!("{text}");
            1
        }
    }
}

/// The report drive's commands: a stick that hangs must not hold the
/// shutdown up.
fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    match crate::within::output(
        Command::new(cmd).args(args),
        std::time::Duration::from_secs(30),
    ) {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!(
            "{cmd} failed ({}): {}",
            o.status,
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => Err(format!("{cmd}: {e}")),
    }
}

/// `hw-<machine>-<YYYYMMDD-HHMM>.txt`, safe on FAT and Windows.
pub fn file_name(machine: &str, now: &str) -> String {
    let m: String = machine
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let stamp: String = now
        .chars()
        .filter(|c| c.is_ascii_digit())
        .take(12)
        .collect();
    let (date, time) = stamp.split_at(stamp.len().min(8));
    format!("hw-{}-{date}-{time}.txt", clip(&m, 40).replace('…', ""))
}

/// RFC 3339 UTC time, e.g. `2026-10-19T09:41:00Z`.
pub fn now_rfc3339() -> String {
    rfc3339_ago(0)
}

/// The time `ago` seconds before now, as [`now_rfc3339`] writes it.
pub fn rfc3339_ago(ago: u64) -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        .saturating_sub(ago);
    let d = utc(secs); // YYYY-MM-DD HH:MM UTC
    format!("{}T{}:{:02}Z", &d[..10], &d[11..16], secs % 60)
}

/// `YYYY-MM-DD HH:MM UTC` from the system clock (civil-from-days, Howard
/// Hinnant's public-domain algorithm).
fn now_utc() -> String {
    utc(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()))
}

pub(crate) fn utc(secs: u64) -> String {
    let (days, rem) = ((secs / 86400) as i64, secs % 86400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_name_comes_from_the_image() {
        assert_eq!(
            release_name_of(Some("ALP-OS Live alpha 0.2.6\n")),
            "ALP-OS Live alpha 0.2.6"
        );
        let own = format!("ALP-OS Live {}", env!("CARGO_PKG_VERSION"));
        assert_eq!(release_name_of(None), own);
        assert_eq!(release_name_of(Some("\n")), own);
        assert_eq!(release_name_of(Some("bad\x1b[31m name")), own);
    }

    #[test]
    fn reads_minimums_from_the_profile() {
        let p = include_str!("../../../profiles/generic-x86_64.toml");
        let m = minimums(p).unwrap();
        assert_eq!(
            (m.ram_bytes, m.single_disk_bytes),
            (4_000_000_000, 64_000_000_000)
        );
        assert!(minimums("name = 'x'").is_err());
    }

    #[test]
    fn the_text_screen_offers_the_normal_screen_back() {
        // Installed version: one key, plain words.
        let hint = screen_back_hint(true);
        assert!(hint.contains("type s and press Enter"), "{hint}");
        assert!(hint.contains("normal screen back"), "{hint}");
        assert!(hint.ends_with('\n'));
        // Live (no alp-screen unit): nothing offered.
        assert_eq!(screen_back_hint(false), "");
        // Forget the failures first (it stopped after too many restarts),
        // then start it without waiting: starting it stops this screen.
        let [reset, start] = screen_back_calls();
        assert_eq!(reset, ["reset-failed", "alp-screen.service"]);
        assert_eq!(start, ["--no-block", "start", "alp-screen.service"]);
    }

    #[test]
    fn the_installed_text_screen_leaves_the_report_out() {
        let saved = || Some(" CPU ok\n".repeat(40));
        assert_eq!(screen_report(true, saved()), "");
        assert_eq!(screen_report(true, None), "");
        assert_eq!(screen_report(false, saved()), " CPU ok\n".repeat(40));
        assert!(screen_report(false, None).contains("not available"));
    }

    #[test]
    fn the_screen_unit_conflicts_with_the_text_screen() {
        // "s" relies on it: starting the normal screen ends the text one.
        let unit = include_str!(
            "../../../image/mkosi.profiles/installed/extra/usr/lib/systemd/system/alp-screen.service"
        );
        let conflicts = unit
            .lines()
            .find(|l| l.starts_with("Conflicts="))
            .unwrap_or("");
        assert!(conflicts.contains("alp-live-screen.service"), "{conflicts}");
        // The memory ceiling goes on the logind session scope, where
        // pam_systemd moves the screen (the unit's own cgroup is empty).
        // It runs in its own unit: systemd resets the screen's TTY for
        // every command of this unit, and an ExecStartPost= hung up tty1
        // under cage (CI run 50951670027). Only ExecStartPre=, ExecStart=
        // and ExecStopPost= may run here.
        for l in unit.lines() {
            assert!(
                !l.starts_with("ExecStartPost=")
                    && !l.starts_with("ExecReload=")
                    && !l.starts_with("ExecStop="),
                "a command that would reset tty1 under cage: {l}"
            );
        }
        assert!(unit.lines().any(|l| {
            l.starts_with("Wants=")
                && l.split_whitespace()
                    .any(|w| w.ends_with("alp-screen-limits.service"))
        }));
        // The device wait opens no PAM session of its own ("!").
        assert!(
            unit.lines()
                .any(|l| l.starts_with("ExecStartPre=!/bin/sh "))
        );
        let limits_unit = include_str!(
            "../../../image/mkosi.profiles/installed/extra/usr/lib/systemd/system/alp-screen-limits.service"
        );
        assert!(
            limits_unit
                .lines()
                .any(|l| l == "ExecStart=-/usr/lib/alp/alp-screen-limits")
        );
        assert!(limits_unit.lines().any(|l| l == "After=alp-screen.service"));
        assert!(
            !limits_unit
                .lines()
                .any(|l| l.starts_with("TTY") || l.starts_with("Standard")),
            "the limits unit must never touch the screen's terminal"
        );
        let helper = include_str!(
            "../../../image/mkosi.profiles/installed/extra/usr/lib/alp/alp-screen-limits"
        );
        assert!(helper.contains("set-property --runtime \"$scope\" MemoryMax="));
        assert!(!unit.lines().any(|l| l.starts_with("MemoryMax=")));
        // The hidden session bus made WebKit's sandbox end every web
        // window (0.2.86 field crash): it must not reach the screen.
        assert!(
            unit.lines()
                .any(|l| l == "UnsetEnvironment=DBUS_SESSION_BUS_ADDRESS")
        );
    }

    /// Which program the kernel ends first when the memory is used up. All had
    /// the same number, so it took the largest: often the screen.
    #[test]
    fn background_work_ends_before_the_gallery_and_the_gallery_before_the_screen() {
        let score = |unit: &str| -> i32 {
            unit.lines()
                .find_map(|l| l.strip_prefix("OOMScoreAdjust="))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        };
        let screen = score(include_str!(
            "../../../image/mkosi.profiles/installed/extra/usr/lib/systemd/system/alp-screen.service"
        ));
        let alpd = score(include_str!("../../../image/units/alpd.service"));
        let faces = score(include_str!("../../../image/faces/alp-faces-sync.service"));
        let ml = score(include_str!("../../../image/ml/alp-ml.service"));
        let web: i32 = include_str!("../../alp-screen/src/webview.rs")
            .split_once("OOM_SCORE: &str = \"")
            .and_then(|(_, r)| r.split('"').next()?.parse().ok())
            .unwrap();
        assert!(alpd < screen && screen < 0, "{alpd} {screen}");
        assert!(0 < web && web < faces && faces < ml, "{web} {faces} {ml}");
    }

    #[test]
    fn file_names_are_windows_safe() {
        assert_eq!(
            file_name("LENOVO 20L5CTO1WW ThinkPad T480", "2026-10-18 09:41 UTC"),
            "hw-LENOVO-20L5CTO1WW-ThinkPad-T480-20261018-0941.txt"
        );
        assert_eq!(
            file_name("A/B:C*?", "2026-01-02 03:04 UTC"),
            "hw-A-B-C-20260102-0304.txt"
        );
    }

    #[test]
    fn each_port_gets_its_own_address_from_one_question() {
        let out = "2: eth0    inet 192.168.1.5/24 brd 192.168.1.255 scope global dynamic eth0\\       valid_lft 1sec\n\
                   2: eth0    inet 192.168.1.6/24 scope global secondary eth0\n\
                   3: eth01    inet 10.0.0.7/8 scope global eth01\n\
                   4: wlan0@if9    inet 192.168.1.8/24 scope global wlan0\n";
        let a = |n: &str| address_of(out, n);
        assert_eq!(a("eth0").as_deref(), Some("192.168.1.5"));
        assert_eq!(a("eth01").as_deref(), Some("10.0.0.7"));
        assert_eq!(a("wlan0").as_deref(), Some("192.168.1.8"));
        assert_eq!(a("eth1"), None);
        assert_eq!(address_of("", "eth0"), None);
    }

    #[test]
    fn ip_and_main_address() {
        let out = "3: wlan0    inet 192.168.1.23/24 brd 192.168.1.255 scope global dynamic wlan0\n";
        assert_eq!(parse_ip_addr(out).as_deref(), Some("192.168.1.23"));
        assert_eq!(parse_ip_addr(""), None);
        let p = |name: &str, wifi, a: Option<&str>| Port {
            name: name.into(),
            wifi,
            carrier: true,
            address: a.map(String::from),
        };
        let v = [
            p("wlan0", true, Some("10.0.0.5")),
            p("enp1s0", false, Some("10.0.0.4")),
        ];
        assert_eq!(main_address(&v).as_deref(), Some("10.0.0.4"));
        assert_eq!(main_address(&v[..1]).as_deref(), Some("10.0.0.5"));
        assert!(now_rfc3339().ends_with('Z'));
    }

    #[test]
    fn shutdown_log_keeps_the_last_lines() {
        assert_eq!(log_with("", "a 1", 3), "a 1\n");
        assert_eq!(log_with("x\r\ny\r\nz\r\n", "a 1", 3), "y\nz\na 1\n");
        assert_eq!(log_with("x\n\n", " b ", 5), "x\nb\n");
    }

    #[test]
    fn diag_keeps_only_relevant_lines() {
        assert!(kernel_line_relevant(
            "usb 2-1: reset high-speed USB device number 3"
        ));
        assert!(kernel_line_relevant(
            "INFO: task alpd:812 blocked for more than 120 seconds."
        ));
        assert!(kernel_line_relevant("I/O error, dev sdb, sector 123"));
        assert!(!kernel_line_relevant("wlan0: associated"));
        assert!(alpd_line_relevant(
            "alpd[1]: ALP-JOB archive.create: step=reserving"
        ));
        assert!(!alpd_line_relevant(
            "alpd[1]: the security chip opened the index"
        ));
        let text = "a usb 1\nb\nc usb 2\nd usb 3\n";
        assert_eq!(
            last_lines(text, kernel_line_relevant, 2),
            "c usb 2\nd usb 3"
        );
        assert_eq!(
            diag_file_name("ASUS VivoBook", "2026-10-21 09:41 UTC"),
            "diag-ASUS-VivoBook-20261021-0941.txt"
        );
    }

    #[test]
    fn clock_format() {
        let s = now_utc();
        assert_eq!(s.len(), "2026-10-18 09:41 UTC".len(), "{s}");
        assert!(s.starts_with("20"));
    }
}
