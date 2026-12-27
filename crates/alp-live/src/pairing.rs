// SPDX-License-Identifier: AGPL-3.0-or-later
//! Phone pairing (ADR 0017): a 5-minute window opened on the console shows a
//! QR with the server's identity (K_id), the CA's key hash, the addresses and
//! a single-use token. A phone sends the token, its name and a P-256 CSR; the
//! first request burns the token. The console then shows the device and a
//! short code that the phone shows too; the user approves with a slide, and
//! the device gets a client certificate signed by the device's CA, listed in
//! the K_id-signed, append-only device register and in nginx's allowlist.
//!
//! No own cryptography: openssl signs certificates and register entries
//! (Ed25519 with K_id, made by `alp-live-tls`); bitcoin_hashes hashes the
//! token. Window and requests live in alpd's memory only.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use bitcoin_hashes::{Hash, sha256};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::fail::Fail;
use crate::immich::TLS_DIR;

/// How long a pairing window (and its token) is valid.
pub const WINDOW: Duration = Duration::from_secs(5 * 60);
/// How long an unanswered request waits for the console.
pub const REQUEST_TTL: Duration = Duration::from_secs(5 * 60);
/// How long an approved request still reads as pending, so nginx has loaded
/// the new allowlist before the phone gets its certificate.
const APPROVE_SETTLE: Duration = Duration::from_secs(3);
/// Wrong tokens before an open window closes.
pub const MAX_WRONG: u32 = 10;
/// Days a device certificate was valid until 0.2.95: the end of a register
/// line that does not say it. New certificates end with their CA (access is
/// decided by the allowlist, so a removed phone is refused whatever its
/// certificate says; an expired one gets a 400 from nginx).
const OLD_DEVICE_SECS: u64 = 825 * 86_400;
/// How long before its certificate ends a phone shows "pair again".
const PAIR_AGAIN_SECS: u64 = 60 * 86_400;
/// nginx's allowlist of device certificate serials (`map` include).
pub const DEVICES_MAP: &str = "/run/alp/devices-map.conf";
/// Strict mode for nginx (ADR 0017 §3): only paired devices on the API.
pub const STRICT_CONF: &str = "/run/alp/pairing-mode.conf";
/// Remote access (ADR 0033 §8): what alp-tunnel reads, read-only to it.
pub const TUNNEL_RUN: &str = "/run/alp/tunnel";
/// The group of the `alp-tunnel` user (image/extra/usr/lib/sysusers.d).
pub const TUNNEL_GID: u32 = 58414;

/// The register of paired devices, inside the index.
fn register_path() -> PathBuf {
    Path::new(TLS_DIR).join("devices.jsonl")
}

/// What `alp-live-tls` publishes about this server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub id: String,
    pub ca: String,
    pub endorsement: String,
    /// Endorsement v2 (0.2.6, security review S1): the CA's sequence number
    /// on this stick and K_id's signature that covers it. `None` on an
    /// identity file written before 0.2.6 (rewritten by `alp-live-tls`).
    pub seq: Option<u64>,
    pub endorsement2: Option<String>,
    pub ca_cert: String,
    /// Remote access (ADR 0033 §13): the K_id-signed tunnel block made by
    /// `alp-live-tls`. `None` before the first run after this change.
    pub tunnel: Option<Tunnel>,
}

/// The tunnel block: the home's tunnel id, the relay ("" when none), its
/// sequence number and K_id's signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tunnel {
    pub id: String,
    pub relay: String,
    pub seq: u64,
    pub sig: String,
}

impl Tunnel {
    pub fn json(&self) -> Value {
        json!({"id": self.id, "relay": self.relay, "seq": self.seq, "sig": self.sig})
    }
}

/// `tunnel.json` as `alp-live-tls` wrote it; a block that does not parse,
/// or whose id is not 64 hex characters, counts as none.
pub fn tunnel_block() -> Option<Tunnel> {
    let v: Value =
        serde_json::from_str(&fs::read_to_string(Path::new(TLS_DIR).join("tunnel.json")).ok()?)
            .ok()?;
    let t = Tunnel {
        id: v["id"].as_str()?.to_string(),
        relay: v["relay"].as_str()?.to_string(),
        seq: v["seq"].as_u64()?,
        sig: v["sig"].as_str()?.to_string(),
    };
    tunnel_id_ok(&t.id).then_some(t)
}

/// A tunnel id as iroh prints it: 64 lower-case hex characters.
pub fn tunnel_id_ok(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn identity() -> Option<Identity> {
    let v: Value =
        serde_json::from_str(&fs::read_to_string(Path::new(TLS_DIR).join("identity.json")).ok()?)
            .ok()?;
    let s = |k: &str| v[k].as_str().map(str::to_string);
    Some(Identity {
        id: s("id")?,
        ca: s("ca")?,
        endorsement: s("endorsement")?,
        seq: v["seq"].as_u64(),
        endorsement2: s("endorsement2"),
        ca_cert: s("ca_cert")?,
        tunnel: tunnel_block(),
    })
}

/// Lower-case unpadded base32 (RFC 4648 alphabet) of `b`.
pub fn base32(b: &[u8]) -> String {
    const A: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::new();
    let mut acc: u32 = 0;
    let mut bits = 0;
    for &x in b {
        acc = (acc << 8) | u32::from(x);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(A[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(A[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn random<const N: usize>() -> Result<[u8; N], Fail> {
    use std::io::Read;
    let mut b = [0u8; N];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| Fail::new("pair.failed", format!("No random numbers: {e}")))?;
    Ok(b)
}

fn token_hash(token: &str) -> [u8; 32] {
    sha256::Hash::hash(token.trim().to_ascii_lowercase().as_bytes()).to_byte_array()
}

fn eq32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `alparchive://pair?…` (ADR 0017 §2).
pub fn pair_uri(id: &Identity, token: &str, addresses: &[String], name: &str, exp: u64) -> String {
    let enc = |s: &str| {
        s.bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect::<String>()
    };
    // e= (T45, owner D2 2026-11-03): the family login, so the app fills it
    // in and the user types only the ALP password. Never the admin account
    // (security review P3): the family user is made without admin rights.
    // tid= and r= (ADR 0033 §12): the home's tunnel id and, once set, the
    // relay, so a phone paired at home can reach it away from home.
    let mut tunnel = String::new();
    if let Some(t) = &id.tunnel {
        tunnel = format!("&tid={}", t.id);
        if !t.relay.is_empty() {
            tunnel.push_str(&format!("&r={}", enc(&t.relay)));
        }
    }
    format!(
        "alparchive://pair?v=1&id={}&ca={}&t={token}&a={}&p=443&n={}&e={}{tunnel}&exp={exp}",
        id.id.to_ascii_lowercase(),
        id.ca,
        enc(&addresses.join(",")),
        enc(name),
        enc(crate::immich::FAMILY_EMAIL)
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestState {
    Pending,
    Approved { cert: String, serial: String },
    Rejected,
}

#[derive(Clone)]
pub struct Request {
    pub id: String,
    pub name: String,
    pub model: String,
    pub os: String,
    pub code: String,
    csr: String,
    /// The phone's own tunnel id (ADR 0033 §14), if its app sent one.
    tunnel_id: Option<String>,
    /// The same-phone code (ADR 0033 §16), if its app sent one.
    phone_ref: Option<String>,
    created: Instant,
    pub state: RequestState,
    /// This phone's own password, once approved: in memory only, for the
    /// phone and the screen; the register keeps its hash (ADR 0073).
    password: Option<Zeroizing<String>>,
}

/// Without its codes (ADR 0062).
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "pairing::Request({}, {:?})", self.id, self.state)
    }
}

struct Window {
    token_hash: [u8; 32],
    expires: Instant,
    used: bool,
    wrong: u32,
}

/// alpd's pairing state (in memory).
#[derive(Default)]
pub struct Pairing {
    window: Option<Window>,
    requests: Vec<Request>,
}

fn device_text(v: &Value, k: &str, max: usize) -> String {
    v[k].as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control() && !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

impl Request {
    /// This phone was paired here before and is still listed (same
    /// `phone_ref`): approving replaces that entry (ADR 0033 §16).
    pub fn paired_before(&self) -> bool {
        self.phone_ref.as_ref().is_some_and(|p| {
            devices()
                .iter()
                .any(|d| !d.revoked && d.phone_ref.as_ref() == Some(p))
        })
    }
}

impl Pairing {
    /// Open (or reopen) the window: a new token, the old one is gone.
    /// Returns the QR text and when it ends (unix seconds).
    pub fn open(
        &mut self,
        addresses: &[String],
        name: &str,
        now_unix: u64,
    ) -> Result<String, Fail> {
        let id = identity().ok_or_else(|| {
            Fail::new(
                "pair.not_ready",
                "ALPArchive is still preparing its certificate. Please try again in a moment.",
            )
        })?;
        let token = base32(&random::<16>()?);
        self.window = Some(Window {
            token_hash: token_hash(&token),
            expires: Instant::now() + WINDOW,
            used: false,
            wrong: 0,
        });
        Ok(pair_uri(
            &id,
            &token,
            addresses,
            name,
            now_unix + WINDOW.as_secs(),
        ))
    }

    pub fn close(&mut self) {
        self.window = None;
    }

    /// Seconds left in the open window, if one is open and unused.
    pub fn window_left(&self) -> Option<u64> {
        let w = self.window.as_ref()?;
        (!w.used)
            .then(|| w.expires.checked_duration_since(Instant::now()))
            .flatten()
            .map(|d| d.as_secs())
    }

    /// `POST /alp/pair/v1/request` from a phone. The token is burnt by the
    /// first request that carries it, whatever happens next.
    pub fn request(&mut self, body: &Value) -> Result<(String, String), Fail> {
        let unknown = || {
            Fail::new(
                "pair.token",
                "This pairing code is not valid any more. Open \"Connect a phone\" on the ALPArchive screen again.",
            )
        };
        let token = body["token"].as_str().unwrap_or("");
        let w = self.window.as_mut().ok_or_else(unknown)?;
        if w.used || Instant::now() > w.expires {
            return Err(unknown());
        }
        if !eq32(&w.token_hash, &token_hash(token)) {
            w.wrong += 1;
            if w.wrong >= MAX_WRONG {
                self.window = None;
            }
            return Err(unknown());
        }
        w.used = true;
        let csr = body["csr"].as_str().unwrap_or("").to_string();
        check_csr(&csr)?;
        let tunnel_id = phone_tunnel_id(body)?;
        let phone_ref = phone_ref(body)?;
        let req = Request {
            id: base32(&random::<10>()?),
            name: device_text(body, "name", 60),
            model: device_text(body, "model", 60),
            os: device_text(body, "os", 40),
            code: format!("{:04}", u16::from_le_bytes(random::<2>()?) % 10000),
            csr,
            tunnel_id,
            phone_ref,
            created: Instant::now(),
            state: RequestState::Pending,
            password: None,
        };
        let out = (req.id.clone(), req.code.clone());
        self.requests.retain(|r| r.created.elapsed() < REQUEST_TTL);
        self.requests.push(req);
        Ok(out)
    }

    /// Requests waiting for the console (newest first).
    pub fn pending(&mut self) -> Vec<Request> {
        self.requests.retain(|r| r.created.elapsed() < REQUEST_TTL);
        let mut v: Vec<Request> = self
            .requests
            .iter()
            .filter(|r| r.state == RequestState::Pending)
            .cloned()
            .collect();
        v.reverse();
        v
    }

    /// `GET /alp/pair/v1/status?id=`: what the phone polls.
    pub fn status(&mut self, id: &str) -> Value {
        self.status_in(id, Path::new(TLS_DIR))
    }

    /// [`Self::status`] with the device register in the folder `dir`.
    fn status_in(&mut self, id: &str, dir: &Path) -> Value {
        self.requests.retain(|r| r.created.elapsed() < REQUEST_TTL);
        match self.requests.iter().find(|r| r.id == id) {
            None => json!({"state": "unknown"}),
            Some(r) => match &r.state {
                RequestState::Pending => json!({"state": "pending", "code": r.code}),
                // nginx loads the new allowlist a moment after the approval
                // (`nginx -s reload` only signals it): a phone that got its
                // certificate at once was refused on its first call (0.2.7
                // field report: "server not reachable" right after the slide).
                RequestState::Approved { .. } if r.created.elapsed() < APPROVE_SETTLE => {
                    json!({"state": "pending", "code": r.code})
                }
                RequestState::Rejected => json!({"state": "rejected"}),
                // Removed again within the 5 minutes: "approved" also hands
                // out the phone password, so only a phone still on the list
                // gets it.
                RequestState::Approved { serial, .. } if listed(serial, dir).is_none() => {
                    json!({"state": "unknown"})
                }
                RequestState::Approved { cert, .. } => {
                    let ident = identity();
                    json!({
                        "state": "approved", "certificate": cert,
                        "ca_cert": ident.as_ref().map(|i| i.ca_cert.clone()),
                        "identity": ident.map(|i| json!({"id": i.id, "ca": i.ca, "endorsement": i.endorsement,
                            "seq": i.seq, "endorsement2": i.endorsement2,
                            "tunnel": i.tunnel.as_ref().map(Tunnel::json)})),
                    })
                }
            },
        }
    }

    /// Approve on the console: sign the device certificate, register it,
    /// allow it in nginx.
    pub fn approve(&mut self, id: &str, now: &str) -> Result<Device, Fail> {
        // Its five minutes count here too, whoever looked in between.
        self.requests.retain(|r| r.created.elapsed() < REQUEST_TTL);
        let r = self
            .requests
            .iter_mut()
            .find(|r| r.id == id && r.state == RequestState::Pending)
            .ok_or_else(|| {
                Fail::new(
                    "pair.unknown",
                    "This phone's request is not waiting any more.",
                )
            })?;
        // A tunnel id another device already holds (even a removed one) is
        // never registered twice: the approved list stays one id per phone.
        let tunnel_id = r
            .tunnel_id
            .clone()
            .filter(|t| !devices().iter().any(|d| d.tunnel_id.as_deref() == Some(t)));
        if r.tunnel_id.is_some() && tunnel_id.is_none() {
            eprintln!("alpd: pairing: a remote-access key already in use was not registered");
        }
        let serial = serial_hex(random::<16>()?);
        let password = crate::phonelogin::new_password()?;
        let signin = crate::phonelogin::hash(&password)?;
        let (cert, ends) = sign_device(Path::new(TLS_DIR), &r.csr, &serial)?;
        let dev = Device {
            serial,
            name: r.name.clone(),
            model: r.model.clone(),
            os: r.os.clone(),
            added: now.to_string(),
            ends: Some(ends),
            revoked: false,
            tunnel_id,
            phone_ref: r.phone_ref.clone(),
            signin: Some(signin),
        };
        // This phone's earlier pairings (ADR 0033 §16): their keys are gone
        // with the old app data, so they only clutter the list.
        let older: Vec<String> = match &dev.phone_ref {
            Some(p) => devices()
                .into_iter()
                .filter(|d| !d.revoked && d.phone_ref.as_ref() == Some(p))
                .map(|d| d.serial)
                .collect(),
            None => Vec::new(),
        };
        register_append(&dev)?;
        if let Err(e) = write_map() {
            // Not let in: then not on the list either, or a second try
            // would put it there twice.
            if let Err(e) = revoke(&dev.serial, now) {
                eprintln!(
                    "alpd: pairing: a phone that was not let in stays on the list: {}",
                    e.key
                );
            }
            return Err(e);
        }
        // A running tunnel lets the new phone in at once (review should-fix 2).
        reload_tunnel();
        for serial in older {
            // The new phone is in already; a failed removal leaves an old
            // entry the owner can still remove by hand.
            match revoke(&serial, now) {
                // Its old photo sign-in goes too (ADR 0033 §17), in the
                // background: the approval does not wait on the photo service.
                Ok(told) => {
                    if let Err(e) = told {
                        eprintln!("alpd: pairing: nginx not told: {}", e.key);
                    }
                    std::thread::spawn(move || crate::immich::sign_out_pairing(&serial));
                }
                Err(e) => eprintln!(
                    "alpd: pairing: an earlier entry of this phone stayed: {}",
                    e.key
                ),
            }
        }
        r.state = RequestState::Approved {
            cert,
            serial: dev.serial.clone(),
        };
        r.password = Some(password);
        // The phone has 5 minutes from now to fetch it.
        r.created = Instant::now();
        // A new code that no phone used yet is for the next phone.
        if self.window.as_ref().is_some_and(|w| w.used) {
            self.window = None;
        }
        Ok(dev)
    }

    /// The password of the phone behind the request `id`: only for a request
    /// that [`Self::status`] calls approved now.
    pub fn password_of_request(&self, id: &str) -> Option<Zeroizing<String>> {
        self.requests.iter().find(|r| r.id == id)?.password.clone()
    }

    /// The password of the phone approved a moment ago as `serial`, for the
    /// screen; `None` once its 5 minutes are over or it was removed.
    pub fn password_of(&mut self, serial: &str) -> Option<Zeroizing<String>> {
        self.requests.retain(|r| r.created.elapsed() < REQUEST_TTL);
        listed(serial, Path::new(TLS_DIR))?;
        self.requests
            .iter()
            .find(|r| matches!(&r.state, RequestState::Approved { serial: s, .. } if s == serial))?
            .password
            .clone()
    }

    pub fn reject(&mut self, id: &str) -> Result<(), Fail> {
        self.requests.retain(|r| r.created.elapsed() < REQUEST_TTL);
        let r = self
            .requests
            .iter_mut()
            .find(|r| r.id == id && r.state == RequestState::Pending)
            .ok_or_else(|| {
                Fail::new(
                    "pair.unknown",
                    "This phone's request is not waiting any more.",
                )
            })?;
        r.state = RequestState::Rejected;
        Ok(())
    }
}

/// A serial nginx prints the same way (`$ssl_client_serial`: upper-case hex
/// of the integer's bytes): 16 bytes, positive (top bit clear), no leading
/// zero byte.
pub fn serial_hex(mut b: [u8; 16]) -> String {
    b[0] = (b[0] & 0x7f) | 0x10;
    b.iter().map(|x| format!("{x:02X}")).collect()
}

fn run_in(cmd: &str, args: &[&str], input: &str) -> Result<String, String> {
    crate::index::run_stdin_pub(cmd, args, input)
}

/// A P-256 CSR whose signature is valid (proof the phone holds the key).
fn check_csr(csr: &str) -> Result<(), Fail> {
    let bad = |why: &str| {
        Fail::new(
            "pair.csr",
            format!("The phone sent an unusable key request ({why})."),
        )
    };
    if csr.len() > 4096 || !csr.contains("-----BEGIN CERTIFICATE REQUEST-----") {
        return Err(bad("format"));
    }
    run_in(
        "openssl",
        &["req", "-in", "/dev/stdin", "-noout", "-verify"],
        csr,
    )
    .map_err(|_| bad("signature"))?;
    // Only the key itself is read: the rest of the request is text the phone
    // chooses, and could say "P-256" about any key.
    let text = run_in(
        "openssl",
        &["req", "-in", "/dev/stdin", "-noout", "-pubkey"],
        csr,
    )
    .and_then(|key| {
        run_in(
            "openssl",
            &["pkey", "-pubin", "-in", "/dev/stdin", "-noout", "-text_pub"],
            &key,
        )
    })
    .map_err(|_| bad("unreadable"))?;
    if !p256_key_text(&text) {
        return Err(bad("only P-256 keys"));
    }
    Ok(())
}

/// `openssl pkey -text_pub` of a P-256 (prime256v1) EC public key.
pub fn p256_key_text(text: &str) -> bool {
    text.lines().any(|l| l.trim() == "ASN1 OID: prime256v1")
        && text
            .lines()
            .any(|l| l.trim().starts_with("Public-Key: (256 bit)"))
}

/// When the CA in `dir` ends, RFC 3339.
fn ca_end(dir: &Path) -> Result<String, String> {
    let out = run_in(
        "openssl",
        &[
            "x509",
            "-in",
            &dir.join("ca.crt").to_string_lossy(),
            "-noout",
            "-enddate",
            "-dateopt",
            "iso_8601",
        ],
        "",
    )?;
    out.trim()
        .strip_prefix("notAfter=")
        .map(|d| d.replace(' ', "T"))
        .filter(|d| crate::immich::unix_of_iso(d).is_some())
        .ok_or_else(|| "the certificate authority's end could not be read".into())
}

/// `date -u -d '1 day ago'` as `openssl ca` wants it (YYYYMMDDHHMMSSZ).
fn yesterday() -> Result<String, String> {
    let out = std::process::Command::new("date")
        .args(["-u", "-d", "1 day ago", "+%Y%m%d%H%M%SZ"])
        .output()
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() && text.len() == 15 && text.ends_with('Z') {
        Ok(text)
    } else {
        Err("the date could not be read".into())
    }
}

/// The throwaway configuration for `openssl ca` in directory `w`: its
/// bookkeeping files live there, and `[dev]` holds the device
/// certificate's extensions.
fn device_ca_config(w: &str) -> String {
    format!(
        "[ca]\ndefault_ca = alp\n[alp]\ndatabase = {w}/index\nnew_certs_dir = {w}\nserial = {w}/serial\n\
         default_md = sha256\npolicy = any\nunique_subject = no\ncopy_extensions = none\n\
         [any]\norganizationName = optional\ncommonName = supplied\n\
         [dev]\nbasicConstraints = critical,CA:FALSE\nkeyUsage = critical,digitalSignature\n\
         extendedKeyUsage = clientAuth\nsubjectKeyIdentifier = hash\nauthorityKeyIdentifier = keyid\n"
    )
}

/// Sign a device certificate (clientAuth) with the CA; the subject is ours,
/// not the phone's. Like the server's certificates (`alp-live-tls`), it
/// starts one day back: the computer's clock can be hours ahead of the
/// phone's, and the phone refuses a certificate that is "not valid yet"
/// (alpha 0.2.6 field report). `openssl ca` is used because it takes an
/// explicit start date; its bookkeeping files are thrown away. It ends when
/// the CA in `dir` ends (never later); returns the certificate and that end.
// shortcut: nothing renews the CA (10 years); "pair again" cannot help then.
// Renew or replace it in an update before the first homes get there.
fn sign_device(dir: &Path, csr: &str, serial: &str) -> Result<(String, String), Fail> {
    let failed = |e: String| {
        Fail::new(
            "pair.failed",
            format!("The phone's certificate could not be made: {e}."),
        )
    };
    let w = dir.join(format!("sign-{}", &serial[..8]));
    let _ = fs::remove_dir_all(&w);
    let made = (|| -> Result<(String, String), String> {
        let ws = w.to_string_lossy().to_string();
        fs::create_dir(&w).map_err(|e| e.to_string())?;
        fs::write(w.join("index"), "").map_err(|e| e.to_string())?;
        fs::write(w.join("serial"), format!("{serial}\n")).map_err(|e| e.to_string())?;
        let cnf = w.join("ca.cnf");
        fs::write(&cnf, device_ca_config(&ws)).map_err(|e| e.to_string())?;
        let start = yesterday()?;
        let ends = ca_end(dir)?;
        let mut end: String = ends.chars().filter(char::is_ascii_digit).collect();
        end.push('Z');
        let pem = run_in(
            "openssl",
            &[
                "ca",
                "-batch",
                "-notext",
                "-config",
                &cnf.to_string_lossy(),
                "-startdate",
                &start,
                "-enddate",
                &end,
                "-cert",
                &dir.join("ca.crt").to_string_lossy(),
                "-keyfile",
                &dir.join("ca.key").to_string_lossy(),
                "-subj",
                &format!("/O=ALPArchive/CN=alp-device-{}", &serial[..8]),
                "-extensions",
                "dev",
                "-in",
                "/dev/stdin",
            ],
            csr,
        )?;
        Ok((pem, ends))
    })();
    let _ = fs::remove_dir_all(&w);
    let (pem, ends) = made.map_err(failed)?;
    if pem.contains("-----BEGIN CERTIFICATE-----") {
        Ok((pem, ends))
    } else {
        Err(failed("no certificate came back".into()))
    }
}

/// A paired device, as kept in the register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub serial: String,
    pub name: String,
    pub model: String,
    pub os: String,
    pub added: String,
    /// When its certificate ends (RFC 3339); `None` for phones paired
    /// before this was kept (825 days after `added`).
    pub ends: Option<String>,
    pub revoked: bool,
    /// The phone's tunnel id (ADR 0033 §14); `None` for phones paired
    /// without one (older app, or before remote access).
    pub tunnel_id: Option<String>,
    /// The same-phone code (ADR 0033 §16): equal for one phone and app
    /// at one home, also after the app is installed again. Never shown.
    pub phone_ref: Option<String>,
    /// The hash of this phone's own password (ADR 0073); `None` for phones
    /// paired before each phone had one. Never shown.
    pub signin: Option<String>,
}

impl Device {
    /// `soon` or `ended` when the phone must be paired again.
    pub fn pair_again(&self, now: u64) -> Option<&'static str> {
        let t = crate::immich::unix_of_iso;
        let ends = match &self.ends {
            Some(e) => t(e)?,
            None => t(&self.added)? + OLD_DEVICE_SECS,
        };
        match ends.checked_sub(now) {
            _ if self.revoked => None,
            None | Some(0) => Some("ended"),
            Some(left) => (left <= PAIR_AGAIN_SECS).then_some("soon"),
        }
    }

    /// For the console: never the tunnel id, only whether there is one.
    pub fn json(&self) -> Value {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        json!({"serial": self.serial, "name": self.name, "model": self.model, "os": self.os,
               "added": self.added, "revoked": self.revoked, "remote": self.tunnel_id.is_some(),
               "pair_again": self.pair_again(now)})
    }

    /// A register line's entry (signed into the chain). `tunnel_id` only
    /// when there is one, so lines of phones without it look as before.
    pub fn entry(&self) -> Value {
        let mut e = json!({"serial": self.serial, "name": self.name, "model": self.model,
                           "os": self.os, "added": self.added, "revoked": self.revoked});
        if let Some(t) = &self.ends {
            e["ends"] = t.as_str().into();
        }
        if let Some(t) = &self.tunnel_id {
            e["tunnel_id"] = t.as_str().into();
        }
        if let Some(p) = &self.phone_ref {
            e["phone_ref"] = p.as_str().into();
        }
        if let Some(h) = &self.signin {
            e["signin"] = h.as_str().into();
        }
        e
    }
}

/// `tunnel_id` of a pair request: absent, null or "" is none; anything
/// else must be an iroh id (64 hex characters; upper case is accepted).
fn phone_tunnel_id(body: &Value) -> Result<Option<String>, Fail> {
    match &body["tunnel_id"] {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(None),
        Value::String(s) if tunnel_id_ok(&s.to_ascii_lowercase()) => {
            Ok(Some(s.to_ascii_lowercase()))
        }
        _ => Err(Fail::new(
            "pair.tunnel_id",
            "This phone sent a remote-access key ALPArchive cannot use. Update the app and scan again.",
        )),
    }
}

/// `phone_ref` of a pair request (ADR 0033 §16): absent, null or "" is
/// none; else 64 hex (a SHA-256), lower-cased.
fn phone_ref(body: &Value) -> Result<Option<String>, Fail> {
    match &body["phone_ref"] {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(None),
        Value::String(s) if tunnel_id_ok(&s.to_ascii_lowercase()) => {
            Ok(Some(s.to_ascii_lowercase()))
        }
        _ => Err(Fail::new(
            "pair.phone_ref",
            "This phone sent something ALPArchive cannot use. Update the app and scan again.",
        )),
    }
}

/// The message K_id signs for a register line: the previous line's
/// signature (chaining the lines) and this entry.
pub fn register_message(prev_sig: &str, entry: &str) -> String {
    format!("alparchive-device-register-v1\n{prev_sig}\n{entry}\n")
}

fn sign_kid(msg: &str) -> Result<String, String> {
    // pkeyutl needs Ed25519's message as a file (one-shot signing).
    let dir = Path::new(TLS_DIR);
    let m = dir.join("sign.msg");
    let sig = dir.join("sign.sig");
    fs::write(&m, msg).map_err(|e| e.to_string())?;
    let res = crate::index::run_stdin_pub(
        "openssl",
        &[
            "pkeyutl",
            "-sign",
            "-inkey",
            &dir.join("kid.key").to_string_lossy(),
            "-rawin",
            "-in",
            &m.to_string_lossy(),
            "-out",
            &sig.to_string_lossy(),
        ],
        "",
    )
    .and_then(|_| crate::index::run_stdin_pub("base64", &["-w0", &sig.to_string_lossy()], ""));
    let _ = fs::remove_file(&m);
    let _ = fs::remove_file(&sig);
    res.map(|s| s.trim().to_string()).and_then(|s| {
        if s.is_empty() {
            Err("empty signature".into())
        } else {
            Ok(s)
        }
    })
}

/// Register lines: `{"entry": {…}, "sig": "<base64>"}`.
fn lines_of(register: &Path) -> Vec<Value> {
    lines_read(register).unwrap_or_default()
}

/// The register's lines. Only one that is not there is empty: a register
/// that cannot be read now must never become an empty allowlist, or a line
/// that is signed as if it were the first one (K042-02).
fn lines_read(register: &Path) -> std::io::Result<Vec<Value>> {
    let text = match fs::read(register) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect())
}

fn register_append(d: &Device) -> Result<(), Fail> {
    let _w = write_lock();
    register_append_entry(&d.entry())
}

/// One writer at a time for the register, the signing files and the
/// allowlist (approve, revoke, strict and alpd's timer).
static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn write_lock() -> std::sync::MutexGuard<'static, ()> {
    WRITE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn register_append_entry(entry: &Value) -> Result<(), Fail> {
    let failed = |e: String| {
        Fail::new(
            "pair.failed",
            format!("The device list could not be saved: {e}."),
        )
    };
    let prev = lines_read(&register_path())
        .map_err(|e| failed(e.to_string()))?
        .last()
        .and_then(|l| l["sig"].as_str().map(str::to_string))
        .unwrap_or_default();
    let e = entry.to_string();
    let sig = sign_kid(&register_message(&prev, &e)).map_err(failed)?;
    let line = json!({"entry": entry, "sig": sig}).to_string();
    append_line(&register_path(), &line).map_err(|e| failed(e.to_string()))
}

/// Add `line` as a line of its own, durably: after a power cut in the middle
/// of a write it must not be glued to the half line (both would be lost, a
/// removal among them).
fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    let len = f.metadata()?.len();
    let mut text = format!("{line}\n");
    if len > 0 {
        let mut last = [0u8; 1];
        f.seek(SeekFrom::Start(len - 1))?;
        f.read_exact(&mut last)?;
        if last[0] != b'\n' {
            text.insert(0, '\n');
        }
    }
    let r = f.write_all(text.as_bytes()).and_then(|()| f.sync_all());
    if r.is_err() {
        // Not said to be saved, so nothing of it stays.
        let _ = f.set_len(len);
    }
    r
}

/// The devices now: later lines override earlier ones (a revocation is a
/// new line with `revoked: true`).
pub fn devices() -> Vec<Device> {
    devices_in(Path::new(TLS_DIR))
}

/// [`devices`] of the register in the folder `dir`.
pub(crate) fn devices_in(dir: &Path) -> Vec<Device> {
    devices_from(lines_of(&dir.join("devices.jsonl")))
}

/// [`devices`], or why the register cannot be read now.
fn devices_read() -> std::io::Result<Vec<Device>> {
    lines_read(&register_path()).map(devices_from)
}

fn devices_from(lines: Vec<Value>) -> Vec<Device> {
    let mut out: Vec<Device> = Vec::new();
    for l in lines {
        let e = &l["entry"];
        let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
        let d = Device {
            serial: s("serial"),
            name: s("name"),
            model: s("model"),
            os: s("os"),
            added: s("added"),
            ends: e["ends"].as_str().map(str::to_string),
            revoked: e["revoked"].as_bool().unwrap_or(false),
            tunnel_id: e["tunnel_id"]
                .as_str()
                .filter(|t| tunnel_id_ok(t))
                .map(str::to_string),
            phone_ref: e["phone_ref"]
                .as_str()
                .filter(|t| tunnel_id_ok(t))
                .map(str::to_string),
            signin: e["signin"].as_str().map(str::to_string),
        };
        if d.serial.is_empty() {
            continue;
        }
        match out.iter_mut().find(|x| x.serial == d.serial) {
            Some(x) if d.revoked => x.revoked = true,
            Some(_) => {}
            None => out.push(d),
        }
    }
    out
}

/// The phone `serial` in the register in `dir`, if it is not removed.
pub(crate) fn listed(serial: &str, dir: &Path) -> Option<Device> {
    devices_in(dir)
        .into_iter()
        .find(|d| !d.revoked && d.serial == serial)
}

/// nginx's allowlist from the register (only devices not revoked).
pub fn map_text(devs: &[Device]) -> String {
    devs.iter()
        .filter(|d| !d.revoked && d.serial.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|d| format!("{} 1;\n", d.serial))
        .collect()
}

/// alp-tunnel's approved list (ADR 0033 §8): the tunnel ids of devices not
/// revoked. An empty list lets nobody in.
pub fn allow_text(devs: &[Device]) -> String {
    let mut out = String::from("# Approved phones (written by alpd from the device register)\n");
    for d in devs.iter().filter(|d| !d.revoked) {
        if let Some(t) = d.tunnel_id.as_deref().filter(|t| tunnel_id_ok(t)) {
            out.push_str(t);
            out.push('\n');
        }
    }
    out
}

/// Write a file alp-tunnel may read but not change: 0640 root:alp-tunnel,
/// in `/run/alp/tunnel` (0750 root:alp-tunnel), atomically.
pub fn write_tunnel_file(name: &str, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, chown};
    let dir = Path::new(TUNNEL_RUN);
    if !dir.is_dir() {
        fs::create_dir_all(dir)?;
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o750))?;
    chown(dir, Some(0), Some(TUNNEL_GID))?;
    let tmp = dir.join(format!(".{name}.new"));
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o640)
        .open(&tmp)?;
    chown(&tmp, Some(0), Some(TUNNEL_GID))?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(&tmp, dir.join(name))
}

/// Tell a running alp-tunnel that its approved list changed (it closes the
/// tunnels of removed phones at once). Nothing happens when it is off.
pub fn reload_tunnel() {
    let ask = |what: &str| {
        Command::new("systemctl")
            .args(["--no-block", what, "alp-tunnel.service"])
            .status()
            .is_ok_and(|s| s.success())
    };
    // One that cannot be told still lets a removed phone in: it ends.
    if !ask("try-reload-or-restart") && !ask("stop") {
        eprintln!("alpd: the tunnel could not be told about the new list of phones");
    }
}

/// Write the allowlist and the mode for nginx (also at start, from the
/// register).
pub fn write_map() -> Result<(), Fail> {
    let _w = write_lock();
    write_map_locked()
}

fn write_map_locked() -> Result<(), Fail> {
    let failed = |e: String| {
        Fail::new(
            "pair.failed",
            format!("The device allowlist could not be written: {e}."),
        )
    };
    let _ = fs::create_dir_all("/run/alp");
    // Not *.conf: nginx's include pattern must never see a half-written file.
    let devs = devices_read().map_err(|e| failed(e.to_string()))?;
    let tmp = format!("{DEVICES_MAP}.new");
    fs::write(&tmp, map_text(&devs)).map_err(|e| failed(e.to_string()))?;
    fs::rename(&tmp, DEVICES_MAP).map_err(|e| failed(e.to_string()))?;
    // Fail closed: a list that cannot be written must not leave a removed
    // phone with a running tunnel.
    write_tunnel_file("allow", allow_text(&devs).as_bytes()).map_err(|e| {
        let _ = Command::new("systemctl")
            .args(["--no-block", "stop", "alp-tunnel.service"])
            .status();
        failed(e.to_string())
    })?;
    let mode = if strict() {
        "set $alp_strict 1;\n"
    } else {
        "set $alp_strict 0;\n"
    };
    let tmp = format!("{STRICT_CONF}.new");
    fs::write(&tmp, mode).map_err(|e| failed(e.to_string()))?;
    fs::rename(&tmp, STRICT_CONF).map_err(|e| failed(e.to_string()))
}

/// Strict mode chosen (kept in the index; compatibility mode otherwise).
///
/// No flag means compatibility mode: the stock Immich app can back up
/// ("Allow the Immich app" on, owner 2026-12-12). When the ALPArchive app
/// ships, new setups write the flag so strict becomes the default; existing
/// archives keep what they have.
pub fn strict() -> bool {
    Path::new(TLS_DIR).join("strict").exists()
}

/// Turn strict mode on or off and reload nginx.
pub fn set_strict(on: bool) -> Result<(), Fail> {
    let failed = |e: String| {
        Fail::new(
            "pair.failed",
            format!("The setting could not be saved: {e}."),
        )
    };
    let flag = Path::new(TLS_DIR).join("strict");
    if on {
        fs::write(&flag, "").map_err(|e| failed(e.to_string()))?;
    } else if flag.exists() {
        fs::remove_file(&flag).map_err(|e| failed(e.to_string()))?;
    }
    // Durable now: without it a power cut soon after (CI: the VM is stopped
    // seconds later) could bring back the old mode at the next start, and
    // phones were refused with 403 after "Only paired phones" was turned off.
    fs::File::open(TLS_DIR)
        .and_then(|d| d.sync_all())
        .map_err(|e| failed(e.to_string()))?;
    write_map()?;
    // Off lets more in, so a running upload may finish; on must cut off.
    let verb = if on {
        "try-restart"
    } else {
        "try-reload-or-restart"
    };
    tell_nginx("systemctl", verb).map_err(|_| {
        failed("the part that lets phones in could not be told. Restart the computer".into())
    })
}

/// nginx takes the new allowlist. `try-restart` ends every open connection;
/// `try-reload-or-restart` lets them go on. Nothing to do when it is not
/// running.
fn tell_nginx(systemctl: &str, verb: &str) -> Result<(), Fail> {
    let told = Command::new(systemctl)
        .args([verb, "nginx.service"])
        .status()
        .is_ok_and(|s| s.success());
    told.then_some(()).ok_or_else(|| {
        Fail::new(
            "pair.reload",
            "The phone was taken off the list, but the part that lets phones in could not be told, so the phone may still get in. Restart the computer now.",
        )
    })
}

/// Revoke a paired device: a register line, a new allowlist, nginx
/// restarted so its open connections close at once (ADR 0017 §4).
/// The outer error: nothing was removed. The inner one: it is removed, but
/// nginx still serves the old list. Asked again for a phone that is off the
/// list already, it does the rest once more: the first time may have stopped
/// between the register and the lists (K042-01).
pub fn revoke(serial: &str, now: &str) -> Result<Result<(), Fail>, Fail> {
    let all = devices_read().map_err(|e| {
        Fail::new(
            "pair.failed",
            format!("The device list could not be read: {e}."),
        )
    })?;
    let Some(d) = all.into_iter().find(|d| d.serial == serial) else {
        return Err(Fail::new("pair.unknown", "This device is not paired."));
    };
    {
        let _w = write_lock();
        if !d.revoked {
            let mut gone = d;
            gone.revoked = true;
            let mut e = gone.entry();
            e["revoked_at"] = now.into();
            register_append_entry(&e)?;
        }
        write_map_locked()?;
    }
    let told = tell_nginx("systemctl", "try-restart");
    reload_tunnel();
    Ok(told)
}

/// `alpctl live pair write-map`: the allowlist and mode for nginx, from the
/// register (before nginx starts or reloads). Without the index, the mode
/// file is not written and nginx stays strict with an empty list.
pub fn cli(args: &[&str]) -> i32 {
    match args {
        ["write-map"] => {
            if !crate::index::is_open() {
                eprintln!("alpctl: the index is not open; nginx stays strict");
                return 0;
            }
            match write_map() {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("alpctl: {}", e.message);
                    1
                }
            }
        }
        _ => {
            eprintln!("usage: alpctl live pair write-map");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new phone's certificate ends with its CA, never later; and the
    /// phone list says "pair again" 60 days before an end, old phones too.
    /// The status answer carries the phone password while "approved": a phone
    /// removed within its 5 minutes must not get it any more.
    #[test]
    fn a_removed_phone_is_not_approved_any_more() {
        let dir = std::env::temp_dir().join(format!("alp-removed-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let register = dir.join("devices.jsonl");
        let line = |revoked: bool| {
            let entry = json!({"serial": "AB", "name": "Phone", "revoked": revoked});
            format!("{}\n", json!({"entry": entry}))
        };
        let mut p = Pairing::default();
        p.requests.push(Request {
            id: "one".into(),
            name: "Phone".into(),
            model: String::new(),
            os: String::new(),
            code: "0000".into(),
            csr: String::new(),
            tunnel_id: None,
            phone_ref: None,
            created: Instant::now().checked_sub(APPROVE_SETTLE).unwrap(),
            state: RequestState::Approved {
                cert: "cert".into(),
                serial: "AB".into(),
            },
            password: Some(Zeroizing::new("cake".into())),
        });
        fs::write(&register, line(false)).unwrap();
        assert_eq!(p.status_in("one", &dir)["state"], "approved");
        assert_eq!(p.password_of_request("one").unwrap().as_str(), "cake");
        assert!(!format!("{:?}", p.requests[0]).contains("cake"));
        fs::write(&register, line(false) + &line(true)).unwrap();
        assert_eq!(p.status_in("one", &dir), json!({"state": "unknown"}));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(p.status_in("one", &dir), json!({"state": "unknown"}));
    }

    #[test]
    fn a_phone_certificate_ends_with_its_ca_and_warns_before() {
        let dir = std::env::temp_dir().join(format!("alp-dev-cert-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p = |n: &str| dir.join(n).to_string_lossy().into_owned();
        let key = [
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-noenc",
        ];
        let ssl = |args: &[&str]| run_in("openssl", args, "").unwrap();
        let ca: Vec<&str> = [&["req", "-x509"][..], &key].concat();
        let (ck, cc) = (p("ca.key"), p("ca.crt"));
        ssl(&[
            &ca[..],
            &[
                "-days", "3000", "-subj", "/CN=ca", "-keyout", &ck, "-out", &cc,
            ],
        ]
        .concat());
        let req: Vec<&str> = [&["req", "-new"][..], &key].concat();
        let pk = p("phone.key");
        let csr = ssl(&[&req[..], &["-subj", "/CN=phone", "-keyout", &pk]].concat());
        let serial = serial_hex([7; 16]);
        let (pem, ends) = sign_device(&dir, &csr, &serial).unwrap();
        fs::write(p("dev.crt"), pem).unwrap();
        let end = |f: &str| ssl(&["x509", "-in", f, "-noout", "-enddate"]);
        assert_eq!(end(&p("dev.crt")), end(&cc));
        ssl(&[
            "verify",
            "-purpose",
            "sslclient",
            "-CAfile",
            &cc,
            &p("dev.crt"),
        ]);
        let _ = fs::remove_dir_all(&dir);

        let day = 86_400;
        let t = |s: &str| crate::immich::unix_of_iso(s).unwrap();
        let mut d = Device {
            serial,
            name: "A".into(),
            model: String::new(),
            os: String::new(),
            added: "2026-01-01T00:00:00Z".into(),
            ends: Some(ends.clone()),
            revoked: false,
            tunnel_id: None,
            phone_ref: None,
            signin: None,
        };
        assert_eq!(d.entry()["ends"], ends.as_str());
        assert_eq!(d.pair_again(t(&ends) - 61 * day), None);
        assert_eq!(d.pair_again(t(&ends) - 59 * day), Some("soon"));
        assert_eq!(d.pair_again(t(&ends)), Some("ended"));
        // Paired before the end was kept: 825 days after it was added.
        d.ends = None;
        let added = t("2026-01-01T00:00:00Z");
        assert_eq!(d.pair_again(added + 764 * day), None);
        assert_eq!(d.pair_again(added + 766 * day), Some("soon"));
        assert_eq!(d.pair_again(added + 826 * day), Some("ended"));
        d.revoked = true;
        assert_eq!(d.pair_again(added + 826 * day), None);
    }

    #[test]
    fn a_register_line_is_never_glued_to_a_half_line() {
        let f = std::env::temp_dir().join(format!("alp-register-half-{}", std::process::id()));
        let _ = fs::remove_file(&f);
        append_line(&f, "one").unwrap();
        append_line(&f, "two").unwrap();
        fs::write(&f, "one\n{\"entry\": {\"ser").unwrap();
        append_line(&f, "three").unwrap();
        let text = fs::read_to_string(&f).unwrap();
        assert_eq!(text, "one\n{\"entry\": {\"ser\nthree\n");
        let _ = fs::remove_file(&f);
    }

    #[test]
    fn a_reload_that_fails_is_reported() {
        assert!(tell_nginx("true", "try-restart").is_ok());
        assert_eq!(
            tell_nginx("false", "try-restart").unwrap_err().key,
            "pair.reload"
        );
    }

    #[test]
    fn only_a_p256_key_passes() {
        let p256 =
            "Public-Key: (256 bit)\npub:\n    04:aa\nASN1 OID: prime256v1\nNIST CURVE: P-256\n";
        assert!(p256_key_text(p256));
        assert!(!p256_key_text(
            "Public-Key: (2048 bit)\nModulus:\n    00:aa\nExponent: 65537\n"
        ));
        assert!(!p256_key_text(
            "Public-Key: (384 bit)\nASN1 OID: secp384r1\n"
        ));
    }

    /// A key request as a phone sends it; `None` where openssl is missing.
    fn request(key: &[&str], subject: &str) -> Option<String> {
        let mut args = vec!["req", "-new", "-nodes", "-batch", "-keyout", "/dev/null"];
        args.extend(key);
        args.extend(["-subj", subject]);
        let out = std::process::Command::new("openssl")
            .args(args)
            .output()
            .ok()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).ok()
    }

    #[test]
    fn a_request_cannot_talk_its_key_into_p256() {
        let ec = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256"];
        let Some(good) = request(&ec, "/CN=phone") else {
            return;
        };
        if let Err(e) = check_csr(&good) {
            panic!("{}", e.message);
        }
        // A comment in the request (as hex: "\nPublic-Key: (256 bit)\nASN1 OID:
        // prime256v1\n") prints the very lines a P-256 key prints.
        let said = [
            "-newkey",
            "rsa:1024",
            "-addext",
            "2.16.840.1.113730.1.13=DER:162c0a5075626c69632d4b65793a202832\
             353620626974290a41534e31204f49443a207072696d6532353676310a",
        ];
        let bad = request(&said, "/CN=phone").unwrap();
        let all = run_in(
            "openssl",
            &["req", "-in", "/dev/stdin", "-noout", "-text"],
            &bad,
        );
        assert!(p256_key_text(&all.unwrap()), "the trick itself");
        assert!(check_csr(&bad).is_err());
        let p384 = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-384"];
        assert!(check_csr(&request(&p384, "/CN=phone").unwrap()).is_err());
    }

    #[test]
    fn a_cut_off_line_never_swallows_the_next() {
        let f = std::env::temp_dir().join(format!("alp-register-{}", std::process::id()));
        let _ = fs::remove_file(&f);
        append_line(&f, "one").unwrap();
        append_line(&f, "two").unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "one\ntwo\n");
        fs::write(&f, "one\n{\"entry\": {\"se").unwrap();
        append_line(&f, "three").unwrap();
        let text = fs::read_to_string(&f).unwrap();
        assert_eq!(text.lines().last(), Some("three"));
        assert_eq!(text.lines().count(), 3);
        fs::remove_file(&f).unwrap();
    }

    #[test]
    fn base32_matches_rfc4648() {
        assert_eq!(base32(b""), "");
        assert_eq!(base32(b"f"), "my");
        assert_eq!(base32(b"foobar"), "mzxw6ytboi");
    }

    #[test]
    fn serials_are_positive_without_leading_zero() {
        let s = serial_hex([0xff; 16]);
        assert_eq!(s.len(), 32);
        assert!(s.starts_with("7F"));
        assert!(serial_hex([0; 16]).starts_with("10"));
    }

    #[test]
    fn uri_carries_identity_token_and_addresses() {
        let id = Identity {
            id: "ABC".into(),
            ca: "00ff".into(),
            endorsement: String::new(),
            seq: Some(1),
            endorsement2: None,
            ca_cert: String::new(),
            tunnel: None,
        };
        let u = pair_uri(
            &id,
            "tok",
            &["192.168.1.2".into(), "10.0.0.3".into()],
            "Home ALP",
            99,
        );
        assert_eq!(
            u,
            "alparchive://pair?v=1&id=abc&ca=00ff&t=tok&a=192.168.1.2%2C10.0.0.3&p=443&n=Home%20ALP&e=family%40alparchive.local&exp=99"
        );
    }

    #[test]
    fn map_lists_only_devices_not_revoked() {
        let d = |s: &str, r| Device {
            serial: s.into(),
            name: String::new(),
            model: String::new(),
            os: String::new(),
            added: String::new(),
            ends: None,
            revoked: r,
            tunnel_id: None,
            phone_ref: None,
            signin: None,
        };
        assert_eq!(
            map_text(&[d("1A", false), d("2B", true), d("x;", false)]),
            "1A 1;\n"
        );
    }

    const TID: &str = "713677d37cdbb26519e804eab03c848a7e7a3b1616d80ecf40f9440b43391bdb";

    #[test]
    fn uri_carries_the_tunnel_and_relay_when_known() {
        let mut id = Identity {
            id: "ABC".into(),
            ca: "00ff".into(),
            endorsement: String::new(),
            seq: Some(1),
            endorsement2: None,
            ca_cert: String::new(),
            tunnel: Some(Tunnel {
                id: TID.into(),
                relay: String::new(),
                seq: 1,
                sig: "s".into(),
            }),
        };
        let u = pair_uri(&id, "tok", &["192.168.1.2".into()], "H", 99);
        assert!(
            u.ends_with(&format!("&e=family%40alparchive.local&tid={TID}&exp=99")),
            "{u}"
        );
        id.tunnel.as_mut().unwrap().relay = "https://relay.example.org/".into();
        let u = pair_uri(&id, "tok", &["192.168.1.2".into()], "H", 99);
        assert!(
            u.ends_with(&format!(
                "&tid={TID}&r=https%3A%2F%2Frelay.example.org%2F&exp=99"
            )),
            "{u}"
        );
    }

    #[test]
    fn tunnel_ids_are_64_hex() {
        assert!(tunnel_id_ok(TID));
        assert!(!tunnel_id_ok(&TID.to_ascii_uppercase()));
        assert!(!tunnel_id_ok(&TID[1..]));
        assert!(!tunnel_id_ok(&format!("{}g", &TID[1..])));
        let t = |v: Value| phone_tunnel_id(&json!({"tunnel_id": v}));
        assert_eq!(t(Value::Null).unwrap(), None);
        assert_eq!(phone_tunnel_id(&json!({})).unwrap(), None);
        assert_eq!(t(json!("")).unwrap(), None);
        assert_eq!(
            t(json!(TID.to_ascii_uppercase())).unwrap().as_deref(),
            Some(TID)
        );
        assert_eq!(t(json!("abc")).unwrap_err().key, "pair.tunnel_id");
        assert_eq!(t(json!(5)).unwrap_err().key, "pair.tunnel_id");
    }

    #[test]
    fn the_tunnel_list_has_live_phones_with_an_id_only() {
        let d = |s: &str, r, t: Option<&str>| Device {
            serial: s.into(),
            name: String::new(),
            model: String::new(),
            os: String::new(),
            added: String::new(),
            ends: None,
            revoked: r,
            tunnel_id: t.map(str::to_string),
            phone_ref: None,
            signin: None,
        };
        let other = "a".repeat(64);
        let text = allow_text(&[
            d("1A", false, Some(TID)),
            d("2B", true, Some(other.as_str())),
            d("3C", false, None),
            d("4D", false, Some("bogus")),
        ]);
        let ids: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(ids, vec![TID]);
    }

    #[test]
    fn register_entries_keep_their_old_shape_without_a_tunnel() {
        let mut d = Device {
            serial: "1A".into(),
            name: "P".into(),
            model: String::new(),
            os: String::new(),
            added: "t".into(),
            ends: None,
            revoked: false,
            tunnel_id: None,
            phone_ref: None,
            signin: None,
        };
        assert!(d.entry().get("tunnel_id").is_none());
        assert!(d.entry().get("phone_ref").is_none());
        assert!(d.entry().get("signin").is_none());
        d.signin = Some("$6$s$h".into());
        assert_eq!(d.entry()["signin"], "$6$s$h");
        assert!(d.json().get("signin").is_none(), "never shown");
        d.signin = None;
        assert_eq!(d.json()["remote"], false);
        d.tunnel_id = Some(TID.into());
        assert_eq!(d.entry()["tunnel_id"], TID);
        assert_eq!(d.json()["remote"], true);
        assert!(d.json().get("tunnel_id").is_none());
        // The same-phone code is signed into the register, never shown.
        d.phone_ref = Some("b".repeat(64));
        assert_eq!(d.entry()["phone_ref"], "b".repeat(64));
        assert!(d.json().get("phone_ref").is_none());
    }

    #[test]
    fn the_same_phone_code_is_64_hex_or_none() {
        let r = |v: Value| phone_ref(&json!({"phone_ref": v}));
        assert_eq!(phone_ref(&json!({})).unwrap(), None);
        assert_eq!(r(Value::Null).unwrap(), None);
        assert_eq!(r(json!("")).unwrap(), None);
        assert_eq!(
            r(json!(TID.to_ascii_uppercase())).unwrap().as_deref(),
            Some(TID)
        );
        assert_eq!(r(json!("abc")).unwrap_err().key, "pair.phone_ref");
        assert_eq!(r(json!(7)).unwrap_err().key, "pair.phone_ref");
    }

    #[test]
    fn a_token_is_used_once_and_wrong_ones_close_the_window() {
        let fresh = || Window {
            token_hash: token_hash("good"),
            expires: Instant::now() + WINDOW,
            used: false,
            wrong: 0,
        };
        let mut p = Pairing {
            window: Some(fresh()),
            requests: Vec::new(),
        };
        // A wrong token counts; the right one is burnt even when its CSR is bad.
        assert!(p.request(&json!({"token": "bad"})).is_err());
        assert_eq!(
            p.request(&json!({"token": "good", "csr": "x"}))
                .unwrap_err()
                .key,
            "pair.csr"
        );
        assert_eq!(
            p.request(&json!({"token": "good"})).unwrap_err().key,
            "pair.token"
        );
        assert_eq!(p.window_left(), None);
        p.window = Some(fresh());
        for _ in 0..MAX_WRONG {
            let _ = p.request(&json!({"token": "nope"}));
        }
        assert!(p.window.is_none());
    }

    #[test]
    fn base32_and_pair_uri_edges() {
        // base32 tests
        let zeros = [0u8; 5];
        let ones = [0xff; 5];
        let vecs = vec![
            (&b""[..], ""),
            (&b"f"[..], "my"),
            (&b"fo"[..], "mzxq"),
            (&b"foo"[..], "mzxw6"),
            (&b"foob"[..], "mzxw6yq"),
            (&b"fooba"[..], "mzxw6ytb"),
            (&b"foobar"[..], "mzxw6ytboi"),
            (&zeros[..], "aaaaaaaa"),
            (&ones[..], "77777777"),
        ];
        for (input, expected) in vecs {
            assert_eq!(base32(input), expected, "base32({:?})", input);
        }

        // length formula
        for n in 0..=20 {
            let data = vec![0xabu8; n];
            let len = base32(&data).len();
            let expected_len = (n * 8).div_ceil(5);
            assert_eq!(len, expected_len, "len(base32({}))", n);
        }

        // pair_uri tests
        let id = Identity {
            id: "ABC".into(),
            ca: "00ff".into(),
            endorsement: String::new(),
            seq: Some(1),
            endorsement2: None,
            ca_cert: String::new(),
            tunnel: None,
        };
        let token = "tok";
        let name = "Home ALP";
        let exp = 99;

        // 0 addresses
        let u0 = pair_uri(&id, token, &[], name, exp);
        let expected0 = "alparchive://pair?v=1&id=abc&ca=00ff&t=tok&a=&p=443&n=Home%20ALP&e=family%40alparchive.local&exp=99";
        assert_eq!(u0, expected0, "pair_uri with 0 addresses");

        // 1 address
        let u1 = pair_uri(&id, token, &["192.168.1.2".into()], name, exp);
        let expected1 = "alparchive://pair?v=1&id=abc&ca=00ff&t=tok&a=192.168.1.2&p=443&n=Home%20ALP&e=family%40alparchive.local&exp=99";
        assert_eq!(u1, expected1, "pair_uri with 1 address");

        // 3 addresses
        let u3 = pair_uri(&id, token, &["1".into(), "2".into(), "3".into()], name, exp);
        let expected3 = "alparchive://pair?v=1&id=abc&ca=00ff&t=tok&a=1%2C2%2C3&p=443&n=Home%20ALP&e=family%40alparchive.local&exp=99";
        assert_eq!(u3, expected3, "pair_uri with 3 addresses");

        // IPv6 address
        let u6 = pair_uri(&id, token, &["fe80::1".into()], name, exp);
        let expected6 = "alparchive://pair?v=1&id=abc&ca=00ff&t=tok&a=fe80%3A%3A1&p=443&n=Home%20ALP&e=family%40alparchive.local&exp=99";
        assert_eq!(u6, expected6, "pair_uri with IPv6 address");

        // name with non‑ASCII and special chars
        let name2 = "Café 1-._~";
        let u2 = pair_uri(&id, token, &["192.168.1.2".into()], name2, exp);
        let expected2 = "alparchive://pair?v=1&id=abc&ca=00ff&t=tok&a=192.168.1.2&p=443&n=Caf%C3%A9%201-._~&e=family%40alparchive.local&exp=99";
        assert_eq!(u2, expected2, "pair_uri with non‑ASCII name");
    }
}
