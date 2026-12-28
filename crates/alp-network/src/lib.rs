// SPDX-License-Identifier: AGPL-3.0-or-later
//! Network settings (spec block 9, ADR 0045): automatic (DHCP) or a fixed
//! IPv4 address for one network port, and the DNS servers.
//!
//! The confirmed settings live in [`STORED`] on the stick's plain state
//! (not secret). The root and `/etc` are read-only, so they reach
//! systemd-networkd as files in its runtime directory [`RUN_DIR`]
//! (`/run/systemd/network`), written by [`write`]: one `.network` file for
//! the fixed address (sorted before the image's `80-alp-*.network` DHCP
//! files, so it wins for that port) and drop-ins on the DHCP files for the
//! DNS servers. `alp-network-config.service` writes them before networkd
//! starts; alpd writes them again on a change and asks networkd to reload.
//!
//! Every value that reaches a file is a parsed address or number, never
//! the text that came in: nothing typed can add a line to a networkd file.
//! The same checks run on the API's input and on the stored file read
//! back, so a hand-edited file cannot carry anything the API refuses.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

use serde_json::{Value, json};

/// The confirmed settings (the stick's plain state, next to `prefs.json`).
pub const STORED: &str = "/var/lib/alp/live/network.json";

/// systemd-networkd's runtime configuration directory (systemd.network(5)).
pub const RUN_DIR: &str = "/run/systemd/network";

/// The fixed-address file. "70" sorts before the image's
/// `80-alp-wired.network` and `80-alp-wireless.network`; networkd applies
/// the first file that matches a link (systemd.network(5), v257).
pub const MANUAL_FILE: &str = "70-alp-manual.network";

/// The DNS drop-ins on the image's DHCP files: the chosen DNS servers apply
/// to every port, wired and Wi-Fi.
pub const DNS_DROPINS: [&str; 2] = [
    "80-alp-wired.network.d/50-alp-dns.conf",
    "80-alp-wireless.network.d/50-alp-dns.conf",
];

/// Every file [`write`] may leave in [`RUN_DIR`].
const OWN_FILES: [&str; 3] = [MANUAL_FILE, DNS_DROPINS[0], DNS_DROPINS[1]];

/// At most this many DNS servers.
pub const MAX_DNS: usize = 3;

/// The stored file's format version. A later version (the advanced part:
/// active port, bonding, failover) adds fields under a new number; this one
/// reads only its own.
const VERSION: u64 = 1;

/// The private IPv4 ranges (RFC 1918): the same list as the firewall's
/// `LAN4` (`image/extra/etc/nftables.conf`), which admits home-network
/// clients only from these. A fixed address must lie in one, with its whole
/// subnet (ADR 0045).
const PRIVATE4: [(Ipv4Addr, u8); 3] = [
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
];

/// A network card's hardware address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mac(pub [u8; 6]);

impl Mac {
    /// `aa:bb:cc:dd:ee:ff` (also upper case); not all zero, not a group
    /// (multicast or broadcast) address.
    pub fn parse(s: &str) -> Option<Self> {
        let mut out = [0u8; 6];
        let mut parts = s.split(':');
        for b in &mut out {
            let p = parts.next()?;
            if p.len() != 2 || !p.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            *b = u8::from_str_radix(p, 16).ok()?;
        }
        if parts.next().is_some() || out == [0; 6] || out[0] & 1 == 1 {
            return None;
        }
        Some(Self(out))
    }

    /// The address of network port `name` (`/sys/class/net/<name>/address`).
    pub fn of_port(sys_net: &Path, name: &str) -> Option<Self> {
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return None;
        }
        Self::parse(
            fs::read_to_string(sys_net.join(name).join("address"))
                .ok()?
                .trim(),
        )
    }
}

impl fmt::Display for Mac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = self.0;
        write!(
            f,
            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5]
        )
    }
}

/// A fixed IPv4 address on one port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Manual {
    /// The port it applies to, by hardware address (names can change).
    pub port: Mac,
    pub address: Ipv4Addr,
    pub prefix: u8,
    pub gateway: Ipv4Addr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ipv4 {
    /// The router gives the address (the image's default).
    #[default]
    Dhcp,
    Manual(Manual),
}

/// The network settings. IPv6 always stays automatic.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Settings {
    pub ipv4: Ipv4,
    /// Empty: the router's DNS servers.
    pub dns: Vec<IpAddr>,
}

/// A refused value: which field, and a plain sentence for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    pub field: &'static str,
    pub message: &'static str,
}

fn bad(field: &'static str, message: &'static str) -> Invalid {
    Invalid { field, message }
}

/// The subnet mask for a prefix length.
fn mask(prefix: u8) -> u32 {
    u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0)
}

/// `24`, `"24"`, `"/24"` or a netmask such as `"255.255.255.0"`.
fn prefix_of(v: &Value) -> Option<u8> {
    if let Some(n) = v.as_u64() {
        return u8::try_from(n).ok().filter(|n| *n <= 32);
    }
    let s = v.as_str()?.trim();
    let s = s.strip_prefix('/').unwrap_or(s);
    if !s.is_empty() && s.len() <= 2 && s.bytes().all(|c| c.is_ascii_digit()) {
        return s.parse::<u8>().ok().filter(|n| *n <= 32);
    }
    let m = u32::from(s.parse::<Ipv4Addr>().ok()?);
    // Only a mask whose ones come first, without gaps.
    (m.leading_ones() + m.trailing_zeros() == 32)
        .then(|| u8::try_from(m.leading_ones()).ok())
        .flatten()
}

/// A short text field (addresses are at most 45 characters).
fn text<'a>(b: &'a Value, k: &str) -> Option<&'a str> {
    b.get(k)?.as_str().map(str::trim).filter(|s| s.len() <= 64)
}

fn ipv4_of(b: &Value, k: &str) -> Option<Ipv4Addr> {
    text(b, k)?.parse().ok()
}

/// The private range (and its prefix) that holds `a`.
fn private_range(a: Ipv4Addr) -> Option<u8> {
    PRIVATE4
        .iter()
        .find(|(net, p)| u32::from(a) & mask(*p) == u32::from(*net))
        .map(|(_, p)| *p)
}

/// A DNS server: a single host that can be asked over the network.
fn dns_ok(a: IpAddr) -> bool {
    match a {
        IpAddr::V4(v) => {
            !(v.is_unspecified()
                || v.is_loopback()
                || v.is_multicast()
                || v.is_broadcast()
                || v.is_link_local()
                || v.octets()[0] == 0)
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            !(v.is_unspecified()
                || v.is_loopback()
                || v.is_multicast()
                // Link-local (fe80::/10) needs a port name; mapped IPv4
                // must be written as IPv4.
                || s[0] & 0xffc0 == 0xfe80
                || v.to_ipv4_mapped().is_some())
        }
    }
}

fn dns_of(b: &Value) -> Result<Vec<IpAddr>, Invalid> {
    const WRONG: &str = "Each DNS address must look like 192.168.1.1 or 1.1.1.1.";
    let list = match b.get("dns") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(a)) => a,
        Some(_) => return Err(bad("dns", WRONG)),
    };
    if list.len() > MAX_DNS {
        return Err(bad("dns", "Enter at most three DNS addresses."));
    }
    let mut out: Vec<IpAddr> = Vec::new();
    for v in list {
        let a = v
            .as_str()
            .map(str::trim)
            .filter(|s| s.len() <= 64)
            .and_then(|s| s.parse::<IpAddr>().ok())
            .filter(|a| dns_ok(*a))
            .ok_or_else(|| bad("dns", WRONG))?;
        if out.contains(&a) {
            return Err(bad("dns", "The same DNS address is listed twice."));
        }
        out.push(a);
    }
    Ok(out)
}

/// The settings from a request (`{mode, address, prefix, gateway, dns}`),
/// checked: alpd is the trust boundary. `port` is the port a fixed address
/// would apply to (alpd chooses it; None: the computer has none). The
/// address fields are ignored for `"dhcp"`.
pub fn parse_request(b: &Value, port: Option<Mac>) -> Result<Settings, Invalid> {
    let dns = dns_of(b)?;
    let ipv4 = match b.get("mode").and_then(Value::as_str) {
        Some("dhcp") => Ipv4::Dhcp,
        Some("manual") => Ipv4::Manual(manual_of(b, port)?),
        _ => return Err(bad("mode", "Choose automatic or manual.")),
    };
    if matches!(ipv4, Ipv4::Manual(_)) && dns.is_empty() {
        return Err(bad(
            "dns",
            "Enter at least one DNS address, for example your router's address.",
        ));
    }
    Ok(Settings { ipv4, dns })
}

fn manual_of(b: &Value, port: Option<Mac>) -> Result<Manual, Invalid> {
    let port = port.ok_or_else(|| bad("port", "This computer has no network port to set."))?;
    let address = ipv4_of(b, "address").ok_or_else(|| {
        bad(
            "address",
            "Enter the address as four numbers with dots, like 192.168.1.50.",
        )
    })?;
    let range = private_range(address).ok_or_else(|| {
        bad(
            "address",
            "Use a home-network address: one starting with 192.168., 10. or 172.16. to 172.31.",
        )
    })?;
    let prefix = b.get("prefix").and_then(prefix_of).ok_or_else(|| {
        bad(
            "prefix",
            "Enter the network size like 24, or a mask like 255.255.255.0.",
        )
    })?;
    if prefix < range || prefix > 30 {
        return Err(bad(
            "prefix",
            "This network size does not fit a home network. Most homes use 24 (255.255.255.0).",
        ));
    }
    let m = mask(prefix);
    let host = |a: Ipv4Addr| {
        let h = u32::from(a) & !m;
        h != 0 && h != !m
    };
    if !host(address) {
        return Err(bad(
            "address",
            "This address names the whole network, not one computer. Choose another number at the end.",
        ));
    }
    let gateway = ipv4_of(b, "gateway").ok_or_else(|| {
        bad(
            "gateway",
            "Enter the router's address as four numbers with dots, like 192.168.1.1.",
        )
    })?;
    if u32::from(gateway) & m != u32::from(address) & m || !host(gateway) {
        return Err(bad(
            "gateway",
            "The router's address must be in the same network as this computer's address.",
        ));
    }
    if gateway == address {
        return Err(bad(
            "gateway",
            "The router's address must differ from this computer's address.",
        ));
    }
    Ok(Manual {
        port,
        address,
        prefix,
        gateway,
    })
}

/// The settings as JSON: the stored file and the API's answer.
pub fn to_json(s: &Settings) -> Value {
    let dns: Vec<String> = s.dns.iter().map(ToString::to_string).collect();
    match s.ipv4 {
        Ipv4::Dhcp => json!({"version": VERSION, "mode": "dhcp", "dns": dns}),
        Ipv4::Manual(m) => json!({
            "version": VERSION, "mode": "manual", "port": m.port.to_string(),
            "address": m.address.to_string(), "prefix": m.prefix,
            "gateway": m.gateway.to_string(), "dns": dns,
        }),
    }
}

/// The stored settings: the defaults when the file is missing; an error
/// (the caller then uses the defaults) when it is unreadable or holds
/// anything [`parse_request`] would refuse.
pub fn load(path: &Path) -> Result<Settings, String> {
    // Some hundred bytes; more is not ours.
    const MOST: u64 = 64 << 10;
    let mut raw = Vec::new();
    let read = fs::File::open(path)
        .and_then(|f| io::Read::read_to_end(&mut io::Read::take(f, MOST + 1), &mut raw));
    match read {
        Ok(n) if n as u64 > MOST => return Err(format!("{}: too long", path.display())),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let v: Value = serde_json::from_slice(&raw).map_err(|e| format!("{}: {e}", path.display()))?;
    if v.get("version").and_then(Value::as_u64) != Some(VERSION) {
        return Err(format!("{}: not version {VERSION}", path.display()));
    }
    let port = v.get("port").and_then(Value::as_str).and_then(Mac::parse);
    parse_request(&v, port).map_err(|e| format!("{}: {}: {}", path.display(), e.field, e.message))
}

/// Writes `data` to `path` so that a power cut leaves the old or the new
/// file, never half of one. One writer at a time: they share the name of the
/// temporary file.
fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    // The new file is in place: a failed folder sync only means it might
    // not survive a power cut right now. Reporting that as a failure would
    // let the caller believe the old file is still there (review 5).
    if let Err(e) = fs::File::open(dir).and_then(|d| d.sync_all()) {
        eprintln!("{}: folder not synced: {e}", dir.display());
    }
    Ok(())
}

/// Keeps `s` as the confirmed settings.
pub fn save(path: &Path, s: &Settings) -> io::Result<()> {
    let mut data = serde_json::to_vec_pretty(&to_json(s)).map_err(io::Error::other)?;
    data.push(b'\n');
    write_atomic(path, &data)
}

const HEADER: &str = "# SPDX-License-Identifier: AGPL-3.0-or-later\n\
# Written by alpd from /var/lib/alp/live/network.json (ADR 0045).\n\
# Do not edit: change it in Settings > Network.\n";

fn dns_lines(dns: &[IpAddr]) -> String {
    dns.iter().map(|a| format!("DNS={a}\n")).collect()
}

/// The networkd files for `s`, by name under [`RUN_DIR`]. A file not in the
/// list must not exist.
pub fn render(s: &Settings) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Ipv4::Manual(m) = s.ipv4 {
        let mut f = format!(
            "{HEADER}\
# The fixed address for one port (by its hardware address). Other ports
# keep the image's DHCP files. IPv6 stays automatic.
[Match]
MACAddress={}
Kind=!*

[Network]
DHCP=no
Gateway={}
{}IPv6AcceptRA=yes
LinkLocalAddressing=ipv6
IgnoreCarrierLoss=3s

[Address]
Address={}/{}
# Asks the network first: an address another device has is not taken.
DuplicateAddressDetection=ipv4

[DHCPv6]
# As in the image's files (ADR 0031); used only when the router asks.
DUIDType=link-layer
",
            m.port,
            m.gateway,
            dns_lines(&s.dns),
            m.address,
            m.prefix,
        );
        if !s.dns.is_empty() {
            f.push_str("UseDNS=no\n\n[IPv6AcceptRA]\nUseDNS=no\n");
        }
        out.push((MANUAL_FILE, f));
    }
    if !s.dns.is_empty() {
        let f = format!(
            "{HEADER}\
# Only the chosen DNS servers, not the router's.
[Network]
{}
[DHCPv4]
UseDNS=no

[DHCPv6]
UseDNS=no

[IPv6AcceptRA]
UseDNS=no
",
            dns_lines(&s.dns)
        );
        for d in DNS_DROPINS {
            out.push((d, f.clone()));
        }
    }
    out
}

/// Makes `dir` hold exactly the files of [`render`] for `s` (and removes
/// ours that are not wanted). Returns whether anything changed, so the
/// caller asks networkd to reload only then. They belong together: when one
/// cannot be written, those before it are put back as they were (K054-02).
pub fn write(dir: &Path, s: &Settings) -> io::Result<bool> {
    let mut before = Vec::new();
    for name in OWN_FILES {
        let path = dir.join(name);
        let was = match fs::read(&path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        before.push((path, was));
    }
    write_all(dir, s).inspect_err(|_| {
        for (path, was) in &before {
            let back = match was {
                Some(b) if fs::read(path).is_ok_and(|now| now == *b) => Ok(()),
                Some(b) => write_atomic(path, b),
                None => match fs::remove_file(path) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                    _ => Ok(()),
                },
            };
            if let Err(e) = back {
                eprintln!("{}: not put back: {e}", path.display());
            }
        }
    })
}

fn write_all(dir: &Path, s: &Settings) -> io::Result<bool> {
    let want = render(s);
    let mut changed = false;
    for name in OWN_FILES {
        let path = dir.join(name);
        match want.iter().find(|(n, _)| *n == name) {
            Some((_, text)) => {
                // What cannot be read is written anew.
                if fs::read(&path).ok().as_deref() != Some(text.as_bytes()) {
                    write_atomic(&path, text.as_bytes())?;
                    changed = true;
                }
            }
            // Asked by name: a link to nowhere is there too.
            None => match fs::remove_file(&path) {
                Ok(()) => changed = true,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            },
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: Mac = Mac([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);

    fn manual(address: &str, prefix: Value, gateway: &str) -> Result<Settings, Invalid> {
        parse_request(
            &json!({"mode": "manual", "address": address, "prefix": prefix,
                    "gateway": gateway, "dns": ["192.168.1.1"]}),
            Some(PORT),
        )
    }

    fn field(r: Result<Settings, Invalid>) -> &'static str {
        r.unwrap_err().field
    }

    #[test]
    fn mac_parse_and_print() {
        let m = Mac::parse("52:54:00:12:34:56").unwrap();
        assert_eq!(m, PORT);
        assert_eq!(m.to_string(), "52:54:00:12:34:56");
        assert_eq!(
            Mac::parse("AA:BB:CC:DD:EE:FE").unwrap().to_string(),
            "aa:bb:cc:dd:ee:fe"
        );
        for bad in [
            "",
            "52:54:00:12:34",
            "52:54:00:12:34:56:78",
            "00:00:00:00:00:00",
            "ff:ff:ff:ff:ff:ff",
            "01:00:5e:00:00:fb",
            "52:54:00:12:34:5",
            "52-54-00-12-34-56",
            "52:54:00:12:34:5g",
            "52:54:00:12:34:+5",
        ] {
            assert_eq!(Mac::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_write_that_fails_half_way_puts_the_others_back() {
        let d = std::env::temp_dir().join(format!("alpnet-half-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let old = manual("192.168.1.20", json!(24), "192.168.1.1").unwrap();
        write(&d, &old).unwrap();
        let files = || {
            let mut v: Vec<_> = fs::read_dir(&d)
                .unwrap()
                .flatten()
                .filter(|e| e.path().is_file())
                .map(|e| (e.file_name(), fs::read(e.path()).unwrap()))
                .collect();
            v.sort();
            v
        };
        let before = files();
        // The last file's temporary name is taken by a folder.
        let last = render(&Settings::default())
            .iter()
            .map(|(n, _)| n.to_string())
            .chain(render(&old).iter().map(|(n, _)| n.to_string()))
            .max()
            .unwrap();
        let new = manual("192.168.1.21", json!(24), "192.168.1.1").unwrap();
        fs::create_dir_all(d.join(&last).with_extension("tmp")).unwrap();
        if write(&d, &new).is_err() {
            assert_eq!(files(), before);
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn mac_of_port_refuses_odd_names() {
        let d = std::env::temp_dir().join(format!("alpnet-sys-{}", std::process::id()));
        fs::create_dir_all(d.join("enp1s0")).unwrap();
        fs::write(d.join("enp1s0/address"), "52:54:00:12:34:56\n").unwrap();
        assert_eq!(Mac::of_port(&d, "enp1s0"), Some(PORT));
        assert_eq!(Mac::of_port(&d, "../enp1s0"), None);
        assert_eq!(Mac::of_port(&d, ""), None);
        assert_eq!(Mac::of_port(&d, "wlan0"), None);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn dhcp_needs_nothing_else() {
        let s = parse_request(&json!({"mode": "dhcp"}), None).unwrap();
        assert_eq!(s, Settings::default());
        // Leftover form fields are ignored for DHCP.
        let s = parse_request(
            &json!({"mode": "dhcp", "address": "nonsense", "dns": ["1.1.1.1", "2606:4700:4700::1111"]}),
            None,
        )
        .unwrap();
        assert_eq!(s.ipv4, Ipv4::Dhcp);
        assert_eq!(s.dns.len(), 2);
    }

    #[test]
    fn mode_is_required() {
        for b in [json!({}), json!({"mode": "static"}), json!({"mode": 1})] {
            assert_eq!(field(parse_request(&b, Some(PORT))), "mode");
        }
    }

    #[test]
    fn manual_accepts_a_home_network() {
        let s = manual("192.168.1.50", json!("24"), "192.168.1.1").unwrap();
        assert_eq!(
            s.ipv4,
            Ipv4::Manual(Manual {
                port: PORT,
                address: Ipv4Addr::new(192, 168, 1, 50),
                prefix: 24,
                gateway: Ipv4Addr::new(192, 168, 1, 1),
            })
        );
        // Prefix as a number, with a slash, or as a mask; spaces around.
        for p in [json!(24), json!("/24"), json!(" 255.255.255.0 ")] {
            assert!(
                manual("192.168.1.50", p.clone(), "192.168.1.1").is_ok(),
                "{p}"
            );
        }
        assert!(manual("10.1.2.3", json!(8), "10.0.0.1").is_ok());
        assert!(manual("172.20.0.5", json!(12), "172.16.0.1").is_ok());
        assert!(manual("192.168.0.2", json!(30), "192.168.0.1").is_ok());
    }

    #[test]
    fn manual_refuses_bad_addresses() {
        for a in [
            "",
            "192.168.1",
            "192.168.1.256",
            "192.168.001.5",
            "::1",
            "192.168.1.50/24",
            "192.168.1.50\nDNS=6.6.6.6",
        ] {
            assert_eq!(
                field(manual(a, json!(24), "192.168.1.1")),
                "address",
                "{a:?}"
            );
        }
        // Public, carrier-grade, link-local, loopback: not a home network.
        for a in [
            "8.8.8.8",
            "100.64.0.5",
            "169.254.1.5",
            "127.0.0.2",
            "172.32.0.5",
        ] {
            assert_eq!(field(manual(a, json!(24), "192.168.1.1")), "address", "{a}");
        }
        // Network and broadcast addresses.
        assert_eq!(
            field(manual("192.168.1.0", json!(24), "192.168.1.1")),
            "address"
        );
        assert_eq!(
            field(manual("192.168.1.255", json!(24), "192.168.1.1")),
            "address"
        );
    }

    #[test]
    fn manual_refuses_bad_prefixes() {
        for p in [
            json!(""),
            json!("abc"),
            json!("255.0.255.0"),
            json!("255.255.255.1"),
            json!(33),
            json!(-1),
            json!(24.5),
            json!(null),
            json!("024x"),
        ] {
            assert_eq!(
                field(manual("192.168.1.50", p.clone(), "192.168.1.1")),
                "prefix",
                "{p}"
            );
        }
        // Wider than the private range (the subnet would hold public
        // addresses), or too small for a router and a computer.
        assert_eq!(
            field(manual("192.168.1.50", json!(15), "192.168.1.1")),
            "prefix"
        );
        assert_eq!(
            field(manual("172.16.1.50", json!(11), "172.16.1.1")),
            "prefix"
        );
        assert_eq!(field(manual("10.0.0.5", json!(7), "10.0.0.1")), "prefix");
        assert_eq!(
            field(manual("192.168.1.50", json!(31), "192.168.1.51")),
            "prefix"
        );
        assert_eq!(
            field(manual("192.168.1.50", json!(0), "192.168.1.1")),
            "prefix"
        );
    }

    #[test]
    fn manual_refuses_bad_gateways() {
        for g in [
            "",
            "192.168.2.1",
            "192.168.1.50",
            "192.168.1.0",
            "192.168.1.255",
            "router",
        ] {
            assert_eq!(
                field(manual("192.168.1.50", json!(24), g)),
                "gateway",
                "{g:?}"
            );
        }
        assert!(manual("192.168.1.50", json!(16), "192.168.2.1").is_ok());
    }

    #[test]
    fn manual_needs_a_port_and_a_dns_server() {
        let b = json!({"mode": "manual", "address": "192.168.1.50", "prefix": 24,
                       "gateway": "192.168.1.1", "dns": ["192.168.1.1"]});
        assert_eq!(field(parse_request(&b, None)), "port");
        let mut nodns = b.clone();
        nodns["dns"] = json!([]);
        assert_eq!(field(parse_request(&nodns, Some(PORT))), "dns");
    }

    #[test]
    fn dns_rules() {
        let with = |d: Value| parse_request(&json!({"mode": "dhcp", "dns": d}), None);
        assert!(with(json!(["1.1.1.1", "9.9.9.9", "192.168.1.1"])).is_ok());
        assert!(with(json!(["2001:4860:4860::8888", "fd00::1"])).is_ok());
        for d in [
            json!(["1.1.1.1", "1.1.1.1"]),
            json!(["1.1.1.1", "8.8.8.8", "9.9.9.9", "8.8.4.4"]),
            json!("1.1.1.1"),
            json!([1]),
            json!(["0.0.0.0"]),
            json!(["127.0.0.53"]),
            json!(["224.0.0.251"]),
            json!(["255.255.255.255"]),
            json!(["169.254.1.1"]),
            json!(["0.1.2.3"]),
            json!(["::"]),
            json!(["::1"]),
            json!(["ff02::fb"]),
            json!(["fe80::1"]),
            json!(["fe80::1%eth0"]),
            json!(["::ffff:1.1.1.1"]),
            json!(["dns.example"]),
            json!(["1.1.1.1\n[Network]"]),
        ] {
            assert_eq!(field(with(d.clone())), "dns", "{d}");
        }
    }

    #[test]
    fn stored_file_round_trip_and_defaults() {
        let d = std::env::temp_dir().join(format!("alpnet-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let f = d.join("network.json");
        assert_eq!(load(&f).unwrap(), Settings::default());
        let s = manual("192.168.1.50", json!(24), "192.168.1.1").unwrap();
        save(&f, &s).unwrap();
        assert_eq!(load(&f).unwrap(), s);
        let dhcp = parse_request(&json!({"mode": "dhcp", "dns": ["1.1.1.1"]}), None).unwrap();
        save(&f, &dhcp).unwrap();
        assert_eq!(load(&f).unwrap(), dhcp);
        // A hand-edited file gets the same checks; other versions are not read.
        for bad in [
            r#"{"version": 1, "mode": "manual", "port": "52:54:00:12:34:56", "address": "8.8.8.8", "prefix": 24, "gateway": "8.8.8.1", "dns": ["1.1.1.1"]}"#,
            r#"{"version": 1, "mode": "manual", "address": "192.168.1.5", "prefix": 24, "gateway": "192.168.1.1", "dns": ["1.1.1.1"]}"#,
            r#"{"version": 2, "mode": "dhcp"}"#,
            r#"{"mode": "dhcp"}"#,
            "not json",
        ] {
            fs::write(&f, bad).unwrap();
            assert!(load(&f).is_err(), "{bad}");
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn render_dhcp_default_writes_nothing() {
        assert!(render(&Settings::default()).is_empty());
    }

    #[test]
    fn render_manual() {
        let s = manual("192.168.1.50", json!(24), "192.168.1.1").unwrap();
        let files = render(&s);
        let names: Vec<_> = files.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, [MANUAL_FILE, DNS_DROPINS[0], DNS_DROPINS[1]]);
        let m = &files[0].1;
        for line in [
            "\n[Match]\nMACAddress=52:54:00:12:34:56\nKind=!*\n",
            "\nDHCP=no\nGateway=192.168.1.1\nDNS=192.168.1.1\nIPv6AcceptRA=yes\n",
            "\n[Address]\nAddress=192.168.1.50/24\n",
            "\nDuplicateAddressDetection=ipv4\n",
            "\nLinkLocalAddressing=ipv6\n",
            "\n[DHCPv6]\n",
            "\nDUIDType=link-layer\nUseDNS=no\n",
            "\n[IPv6AcceptRA]\nUseDNS=no\n",
        ] {
            assert!(m.contains(line), "{line:?} not in\n{m}");
        }
        assert!(
            files[1]
                .1
                .contains("\n[Network]\nDNS=192.168.1.1\n\n[DHCPv4]\nUseDNS=no\n")
        );
        assert!(files[1].1.contains("\n[DHCPv6]\nUseDNS=no\n"));
        assert!(files[1].1.contains("\n[IPv6AcceptRA]\nUseDNS=no\n"));
        // Every line is a comment, a section, blank or a known key.
        for (_, f) in &files {
            for l in f.lines() {
                assert!(
                    l.is_empty()
                        || l.starts_with('#')
                        || l.starts_with('[')
                        || [
                            "MACAddress=",
                            "Kind=",
                            "DHCP=",
                            "Address=",
                            "Gateway=",
                            "DNS=",
                            "IPv6AcceptRA=",
                            "LinkLocalAddressing=",
                            "IgnoreCarrierLoss=",
                            "DUIDType=",
                            "UseDNS=",
                            "DuplicateAddressDetection="
                        ]
                        .iter()
                        .any(|k| l.starts_with(k)),
                    "unexpected line {l:?}"
                );
            }
        }
    }

    #[test]
    fn write_creates_replaces_and_removes() {
        let d = std::env::temp_dir().join(format!("alpnet-run-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let manual = manual("10.0.0.5", json!(8), "10.0.0.1").unwrap();
        assert!(write(&d, &manual).unwrap());
        assert!(d.join(MANUAL_FILE).is_file());
        assert!(d.join(DNS_DROPINS[0]).is_file() && d.join(DNS_DROPINS[1]).is_file());
        // The same again changes nothing (no networkd reload).
        assert!(!write(&d, &manual).unwrap());
        // DHCP with own DNS: the fixed address goes, the DNS drop-ins stay.
        let dhcp = parse_request(&json!({"mode": "dhcp", "dns": ["9.9.9.9"]}), None).unwrap();
        assert!(write(&d, &dhcp).unwrap());
        assert!(!d.join(MANUAL_FILE).exists());
        assert!(
            fs::read_to_string(d.join(DNS_DROPINS[1]))
                .unwrap()
                .contains("DNS=9.9.9.9\n")
        );
        // Back to the defaults: none of our files, others untouched.
        fs::write(d.join("10-other.network"), "x").unwrap();
        assert!(write(&d, &Settings::default()).unwrap());
        for f in OWN_FILES {
            assert!(!d.join(f).exists(), "{f}");
        }
        assert!(d.join("10-other.network").exists());
        assert!(!write(&d, &Settings::default()).unwrap());
        fs::remove_dir_all(&d).unwrap();
    }
}
