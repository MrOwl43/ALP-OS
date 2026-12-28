// SPDX-License-Identifier: AGPL-3.0-or-later
//! The server certificate phones see, made sure of (0.2.5 field report).
//!
//! `alp-live-tls` writes a new server certificate when an address is missing
//! from it, and alpd reloads nginx. Nothing checked that nginx really sent
//! the new certificate: on the owner's laptop the phone got one without the
//! computer's address ("the server's certificate does not name
//! 192.168.0.12") and the official Immich app failed the same hostname check
//! without saying why. Now alpd connects to each address on 443 itself,
//! compares the certificate it gets with the file, restarts nginx when they
//! differ, and reports what it found. The QR is shown only when this holds.
//!
//! Only the system's `openssl` and `timeout` are used (already in the image):
//! no new dependency, no cryptography of our own. Certificates are public;
//! nothing secret is logged.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::immich::{TLS_DIR, TLS_TOOL};

/// nginx's HTTPS port for phones.
pub const PORT: u16 = 443;

/// What a phone connecting to one address gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Served {
    pub address: String,
    /// SHA-256 of the certificate nginx sent, `AB:CD:…`; `None` if no TLS
    /// answer came within 5 s.
    pub sha256: Option<String>,
    /// The names in that certificate (`DNS:…`, `IP Address:…`).
    pub names: Vec<String>,
}

impl Served {
    /// The certificate sent is the one on the stick and names this address.
    pub fn ok(&self, file_sha256: Option<&str>) -> bool {
        self.sha256.is_some()
            && self.sha256.as_deref() == file_sha256
            && self
                .names
                .iter()
                .any(|n| n == &format!("IP Address:{}", self.address))
    }

    pub fn json(&self, file_sha256: Option<&str>) -> Value {
        json!({
            "address": self.address,
            "answers": self.sha256.is_some(),
            "sha256": self.sha256,
            "names": self.names,
            "same_as_file": self.sha256.is_some() && self.sha256.as_deref() == file_sha256,
            "names_address": self.names.iter().any(|n| n == &format!("IP Address:{}", self.address)),
            "ok": self.ok(file_sha256),
        })
    }
}

/// Why phones cannot use the certificate now; the message is for the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotServed {
    pub message: String,
    pub served: Vec<Served>,
}

/// The last (file fingerprint, addresses) that checked out, so the phone
/// screen's frequent calls do not open a TLS connection each time.
static VERIFIED: Mutex<Option<Verified>> = Mutex::new(None);

/// The certificate and addresses that were seen to be right, and when.
type Verified = (String, Vec<String>, Instant);
/// Seen to be right counts for so long; nginx may stop or change meanwhile.
const VERIFIED_FOR: Duration = Duration::from_secs(60);
/// One whole look, with its waits: the phone screen waits for it.
const LOOK_MOST: Duration = Duration::from_secs(25);

/// One `ensure` at a time: alp-live-tls writes fixed temporary file names,
/// and the watcher and the phone screen may call at the same moment.
static ENSURE: Mutex<()> = Mutex::new(());

/// When nginx was last restarted for a wrong certificate: at most once a
/// minute, however often the phone screen asks.
static LAST_RESTART: Mutex<Option<std::time::Instant>> = Mutex::new(None);

fn verified_lock() -> std::sync::MutexGuard<'static, Option<Verified>> {
    VERIFIED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Only plain IPv4 text goes to a command line (it comes from `ip`, but
/// nothing else is ever passed on).
pub fn is_ipv4(a: &str) -> bool {
    let parts: Vec<&str> = a.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 3
                && p.bytes().all(|b| b.is_ascii_digit())
                && p.parse::<u8>().is_ok()
                && (*p == "0" || !p.starts_with('0'))
        })
}

/// The addresses the certificate names: the private IPv4 ranges the CA's
/// name constraints permit. A provider's 100.64/10 or a self-given 169.254
/// is left out on purpose (no phone would accept it), so it is never
/// checked for either. `alp-live-tls` filters by the same rule (tested).
pub fn in_certificate(a: &str) -> bool {
    a.parse::<std::net::Ipv4Addr>()
        .is_ok_and(|a| a.is_private())
}

/// Those of `addresses` the certificate names: what is checked, what goes
/// into the pairing QR and what phones are told.
pub fn named(addresses: &[String]) -> Vec<String> {
    addresses
        .iter()
        .filter(|a| in_certificate(a))
        .cloned()
        .collect()
}

/// The first PEM certificate in `text` (as `openssl s_client` prints it).
pub fn first_pem(text: &str) -> Option<String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let start = text.find(BEGIN)?;
    let end = text[start..].find(END)? + start + END.len();
    Some(format!("{}\n", &text[start..end]))
}

/// The names in `openssl x509 -noout -ext subjectAltName` output.
pub fn parse_names(out: &str) -> Vec<String> {
    out.lines()
        .skip_while(|l| !l.contains("Subject Alternative Name"))
        .skip(1)
        .flat_map(|l| l.split(','))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// `openssl x509 -fingerprint -sha256` output to `AB:CD:…` (`None` otherwise).
pub fn parse_fingerprint(out: &str) -> Option<String> {
    crate::immich::fingerprint(out)
}

fn x509(pem: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new("openssl")
        .arg("x509")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let given = child.stdin.take().map(|mut i| i.write_all(pem.as_bytes()));
    // Waited for either way: a program nobody waits for is never gone.
    let out = child.wait_with_output().ok()?;
    (out.status.success() && matches!(given, Some(Ok(()))))
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn describe(pem: &str) -> (Option<String>, Vec<String>) {
    let sha = x509(pem, &["-noout", "-fingerprint", "-sha256"]).and_then(|o| parse_fingerprint(&o));
    let names = x509(pem, &["-noout", "-ext", "subjectAltName"])
        .map(|o| parse_names(&o))
        .unwrap_or_default();
    (sha, names)
}

/// SHA-256 and names of the certificate file nginx is configured with.
pub fn file_certificate() -> (Option<String>, Vec<String>) {
    match std::fs::read_to_string(Path::new(TLS_DIR).join("server.crt")) {
        Ok(pem) => describe(&pem),
        Err(_) => (None, Vec::new()),
    }
}

/// What nginx sends a client connecting to `address`:443 right now.
pub fn served(address: &str) -> Served {
    let mut s = Served {
        address: address.to_string(),
        sha256: None,
        names: Vec::new(),
    };
    if !is_ipv4(address) {
        return s;
    }
    // No client certificate, no SNI (phones connect to the bare address).
    let out = Command::new("timeout")
        .args([
            "5",
            "openssl",
            "s_client",
            "-connect",
            &format!("{address}:{PORT}"),
            "-noservername",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    if let Some(pem) = out
        .ok()
        .and_then(|o| first_pem(&String::from_utf8_lossy(&o.stdout)))
    {
        let (sha, names) = describe(&pem);
        s.sha256 = sha;
        s.names = names;
    }
    s
}

fn served_all(addresses: &[String]) -> Vec<Served> {
    addresses.iter().map(|a| served(a)).collect()
}

/// Asks those that were not right yet again, up to `times` and until `by`.
fn look_again(all: &mut [Served], file_sha: &str, times: u32, by: Instant) {
    for _ in 0..times {
        if all.iter().all(|s| s.ok(Some(file_sha))) || Instant::now() >= by {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
        for s in all.iter_mut().filter(|s| !s.ok(Some(file_sha))) {
            *s = served(&s.address);
        }
    }
}

fn systemctl(args: &[&str]) -> bool {
    Command::new("systemctl")
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

/// systemd says that nginx does not run (3: not active, 4: no such unit). No
/// answer from systemd is not that.
fn stopped() -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", "nginx.service"])
        .status()
        .is_ok_and(|s| matches!(s.code(), Some(3 | 4)))
}

/// Make sure phones connecting to every one of `addresses` get a
/// certificate that names it: run `alp-live-tls`, reload nginx when the
/// certificate changed, then check what nginx really sends. When it is not
/// the file's certificate, restart nginx and check again (up to ~10 s).
pub fn ensure(addresses: &[String]) -> Result<(), NotServed> {
    let _one = ENSURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let addresses = named(addresses);
    let by = Instant::now() + LOOK_MOST;
    let out = Command::new("timeout")
        .args(["60", TLS_TOOL])
        .args(&addresses)
        .output();
    let changed = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .any(|l| l.trim() == "changed"),
        Ok(o) => {
            let e = String::from_utf8_lossy(&o.stderr).trim().to_string();
            eprintln!("alpd: tls: certificate not made: {e}");
            return Err(NotServed {
                message: "The secure connection for phones could not be prepared. Restart the computer and try again.".into(),
                served: Vec::new(),
            });
        }
        Err(e) => {
            eprintln!("alpd: tls: certificate not made: {e}");
            return Err(NotServed {
                message: "The secure connection for phones could not be prepared. Restart the computer and try again.".into(),
                served: Vec::new(),
            });
        }
    };
    let (file_sha, file_names) = file_certificate();
    let Some(file_sha) = file_sha else {
        eprintln!("alpd: tls: the server certificate file cannot be read");
        return Err(NotServed {
            message:
                "The secure connection for phones is not ready. Restart the computer and try again."
                    .into(),
            served: Vec::new(),
        });
    };
    if changed {
        eprintln!(
            "alpd: tls: new server certificate {file_sha} naming {}",
            file_names.join(", ")
        );
        *verified_lock() = None;
        if !systemctl(&["try-reload-or-restart", "nginx.service"]) {
            eprintln!("alpd: tls: nginx reload failed");
        }
    }
    if verified_lock().as_ref().is_some_and(|(sha, at, t)| {
        *sha == file_sha && *at == addresses && t.elapsed() < VERIFIED_FOR
    }) {
        return Ok(());
    }
    if addresses.is_empty() {
        return Ok(()); // nothing a phone could connect to yet
    }
    let mut served = served_all(&addresses);
    // Decided by what answers on 443, not only by systemd's state (security
    // review of 976b802): an nginx that is activating, reloading or failing
    // but still answers TLS gets the full check below.
    if stopped() && served.iter().all(|s| s.sha256.is_none()) {
        // Nothing answers: nginx runs only with Immich. While it is stopped nothing stale can
        // be served: the file now names every address, and nginx reads that
        // file when it starts. The phone screen says that the photo service
        // is not ready (its own reason), so a QR made now is not a broken
        // promise; pairing itself does not need nginx (T-PAIR-01, CI run
        // 42780229103: pair/open was refused in a VM without Immich).
        // Not cached as verified: the first call after nginx starts checks.
        return Ok(());
    }
    // A reload takes a moment to reach new connections.
    look_again(&mut served, &file_sha, 3, by);
    let may_restart = {
        let mut last = LAST_RESTART
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ok = last.is_none_or(|t| t.elapsed() >= Duration::from_secs(60));
        if ok && !served.iter().all(|s| s.ok(Some(&file_sha))) {
            *last = Some(std::time::Instant::now());
        }
        ok
    };
    if may_restart && !served.iter().all(|s| s.ok(Some(&file_sha))) {
        for s in &served {
            eprintln!(
                "alpd: tls: {} serves {} naming {} (file {file_sha}); restarting nginx",
                s.address,
                s.sha256.as_deref().unwrap_or("nothing"),
                s.names.join(", ")
            );
        }
        if !systemctl(&["restart", "nginx.service"]) {
            eprintln!("alpd: tls: nginx restart failed");
        }
        // It is another nginx now: every address is asked anew.
        for s in &mut served {
            s.sha256 = None;
        }
        look_again(&mut served, &file_sha, 5, by);
    }
    if served.iter().all(|s| s.ok(Some(&file_sha))) {
        eprintln!(
            "alpd: tls: phones get certificate {file_sha} on {}",
            addresses.join(", ")
        );
        *verified_lock() = Some((file_sha, addresses, Instant::now()));
        return Ok(());
    }
    for s in &served {
        eprintln!(
            "alpd: tls: still wrong: {} serves {} naming {}",
            s.address,
            s.sha256.as_deref().unwrap_or("nothing"),
            s.names.join(", ")
        );
    }
    Err(NotServed {
        message: "Phones cannot connect safely yet: this computer's certificate does not match this network address. Restart the computer with Wi-Fi or the cable connected, then try again.".into(),
        served,
    })
}

/// For the connection check screen: the file, what each address serves,
/// nginx's state and the pairing mode. Opens one TLS connection per address.
pub fn check(addresses: &[String]) -> Value {
    let (file_sha, file_names) = file_certificate();
    let served: Vec<Value> = addresses
        .iter()
        .filter(|a| is_ipv4(a))
        .map(|a| served(a).json(file_sha.as_deref()))
        .collect();
    json!({
        "certificate": {"sha256": file_sha, "names": file_names},
        "ca_sha256": crate::immich::certificate_sha256(),
        "nginx_active": systemctl(&["is-active", "--quiet", "nginx.service"]),
        "served": served,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_only() {
        assert!(is_ipv4("192.168.0.12"));
        assert!(is_ipv4("10.0.0.1"));
        assert!(!is_ipv4("192.168.0.256"));
        assert!(!is_ipv4("192.168.0"));
        assert!(!is_ipv4("1.2.3.4;rm"));
        assert!(!is_ipv4("-connect"));
        assert!(!is_ipv4("fe80::1"));
    }

    /// The check and the tool agree on which addresses belong in the
    /// certificate (a disagreement restarted nginx every 5 minutes), and a
    /// changed address is picked up. Runs the real `alp-live-tls`.
    #[test]
    fn tool_and_check_name_the_same_addresses() {
        let tool = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../image/extra/usr/lib/alp/alp-live-tls"
        );
        let dir = std::env::temp_dir().join(format!("alp-tls-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The addresses the certificate names after a run.
        let run = |addrs: &[&str]| -> Vec<String> {
            let out = Command::new("sh")
                .arg(tool)
                .args(addrs)
                .env("ALP_TLS_DIR", dir.join("tls"))
                .env("ALP_TLS_PUB", dir.join("pub/tls"))
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let pem = std::fs::read_to_string(dir.join("tls/server.crt")).unwrap();
            describe(&pem)
                .1
                .iter()
                .filter_map(|n| n.strip_prefix("IP Address:").map(str::to_string))
                .collect()
        };
        let all = [
            "10.0.0.9",
            "100.64.1.2",
            "169.254.7.7",
            "172.15.0.1",
            "172.16.0.1",
            "172.31.255.1",
            "172.32.0.1",
            "192.168.1.5",
            "203.0.113.4",
        ];
        let expected: Vec<&str> = all.into_iter().filter(|a| in_certificate(a)).collect();
        assert_eq!(
            expected,
            ["10.0.0.9", "172.16.0.1", "172.31.255.1", "192.168.1.5"]
        );
        assert_eq!(run(&all), expected);
        // The router gives a new address: it is named after the next run.
        assert_eq!(run(&["192.168.1.77", "100.64.1.2"]), ["192.168.1.77"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_named_addresses_are_checked() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            named(&a(&["100.64.0.9", "192.168.1.5", "169.254.1.1"])),
            a(&["192.168.1.5"])
        );
    }

    #[test]
    fn names_from_openssl() {
        let out = "X509v3 Subject Alternative Name: \n    DNS:alparchive.local, IP Address:192.168.0.12\n";
        assert_eq!(
            parse_names(out),
            ["DNS:alparchive.local", "IP Address:192.168.0.12"]
        );
        assert!(parse_names("").is_empty());
    }

    #[test]
    fn pem_from_s_client() {
        let out = "CONNECTED(00000003)\n---\nServer certificate\n-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\nsubject=CN=x\n";
        assert_eq!(
            first_pem(out).unwrap(),
            "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n"
        );
        assert!(first_pem("CONNECTED\nno peer certificate available\n").is_none());
    }

    #[test]
    fn served_ok_needs_same_cert_and_address() {
        let s = Served {
            address: "192.168.0.12".into(),
            sha256: Some("AA".into()),
            names: vec![
                "DNS:alparchive.local".into(),
                "IP Address:192.168.0.12".into(),
            ],
        };
        assert!(s.ok(Some("AA")));
        assert!(!s.ok(Some("BB")));
        let old = Served {
            names: vec!["DNS:alparchive.local".into()],
            ..s.clone()
        };
        assert!(!old.ok(Some("AA")));
        let none = Served { sha256: None, ..s };
        assert!(!none.ok(None));
    }

    #[test]
    fn tls_parser_edges() {
        // Helper to build a string with 32 colon‑separated hex pairs.
        let build_fp = || {
            let pairs: Vec<String> = (0..32)
                .map(|i| if i % 2 == 0 { "AB".into() } else { "CD".into() })
                .collect();
            let fp = pairs.join(":");
            let fp_input = format!("sha256 Fingerprint={}\n", fp.clone());
            (fp, fp_input)
        };

        // --- is_ipv4 -------------------------------------------------------
        assert!(is_ipv4("192.168.0.1"));
        assert!(is_ipv4("0.0.0.0"));
        assert!(is_ipv4("255.255.255.255"));
        // Leading zeros are refused (B2).
        assert!(!is_ipv4("01.2.3.4"));

        assert!(!is_ipv4("256.1.1.1"));
        assert!(!is_ipv4("1.2.3"));
        assert!(!is_ipv4("1.2.3.4.5"));
        assert!(!is_ipv4("0001.2.3.4")); // 4 digits
        assert!(!is_ipv4(" 1.2.3.4"));
        assert!(!is_ipv4("1.2.3.4 "));
        assert!(!is_ipv4("::1"));
        assert!(!is_ipv4(""));
        assert!(!is_ipv4("1..3.4"));
        assert!(!is_ipv4("+1.2.3.4"));

        // --- first_pem -------------------------------------------------------
        // two certificates, only first returned
        let text_two = concat!(
            "noise",
            "-----BEGIN CERTIFICATE-----",
            "AAA",
            "-----END CERTIFICATE-----",
            "noise",
            "-----BEGIN CERTIFICATE-----",
            "BBB",
            "-----END CERTIFICATE-----"
        );
        let expected_first = "-----BEGIN CERTIFICATE-----AAA-----END CERTIFICATE-----\n";
        assert_eq!(first_pem(text_two), Some(expected_first.to_string()));

        // BEGIN without END
        let text_no_end = "-----BEGIN CERTIFICATE-----AAA";
        assert_eq!(first_pem(text_no_end), None);

        // No BEGIN
        let text_no_begin = "some text";
        assert_eq!(first_pem(text_no_begin), None);

        // CRLF input
        let crlf_input = "-----BEGIN CERTIFICATE-----\r\nAAA\r\n-----END CERTIFICATE-----\r\n";
        let crlf_slice = "-----BEGIN CERTIFICATE-----\r\nAAA\r\n-----END CERTIFICATE-----";
        let crlf_expected = format!("{}\n", crlf_slice);
        assert_eq!(first_pem(crlf_input), Some(crlf_expected));

        // --- parse_names ------------------------------------------------------
        let names_output = "X509v3 Subject Alternative Name: \n    DNS:alparchive.local, IP Address:192.168.0.12\n";
        let expected_names = vec![
            "DNS:alparchive.local".to_string(),
            "IP Address:192.168.0.12".to_string(),
        ];
        assert_eq!(parse_names(names_output), expected_names);

        // empty string
        assert_eq!(parse_names(""), Vec::<String>::new());

        // garbage without header
        assert_eq!(parse_names("garbage\n"), Vec::<String>::new());

        // header but nothing after
        assert_eq!(
            parse_names("X509v3 Subject Alternative Name: \n"),
            Vec::<String>::new()
        );

        // --- parse_fingerprint -----------------------------------------------
        let (fp_string, fp_input) = build_fp();
        let fp_expected = fp_string.to_ascii_uppercase();
        assert_eq!(parse_fingerprint(&fp_input), Some(fp_expected));

        // garbage
        assert_eq!(parse_fingerprint("hello"), None);
        assert_eq!(parse_fingerprint(""), None);
    }

    #[test]
    fn ipv4_leading_zeros() {
        // Accepted
        assert!(is_ipv4("0.0.0.0"));
        assert!(is_ipv4("10.0.0.1"));
        assert!(is_ipv4("192.168.0.1"));
        assert!(is_ipv4("255.255.255.255"));
        assert!(is_ipv4("1.2.3.4"));

        // Rejected
        assert!(!is_ipv4("256.1.1.1"));
        assert!(!is_ipv4("01.2.3.4"));
        assert!(!is_ipv4("1.2.3.010"));
        assert!(!is_ipv4("00.0.0.0"));
    }

    #[test]
    fn ipv4_leading_zeros_acceptance() {
        for ok in ["0.0.0.0", "10.0.0.1", "192.168.0.1", "255.255.255.255"] {
            assert!(is_ipv4(ok), "{ok}");
        }
        for bad in [
            "01.2.3.4",
            "1.2.3.010",
            "00.0.0.0",
            "1.2.3.00",
            "256.1.1.1",
            "1.2.3",
            "",
        ] {
            assert!(!is_ipv4(bad), "{bad}");
        }
    }
}
