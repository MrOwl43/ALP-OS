// SPDX-License-Identifier: AGPL-3.0-or-later
//! `alp-tunnel` (ADR 0033): accepts iroh connections from approved phones
//! only and forwards each of their streams, byte for byte, to the tunnel
//! door (nginx on 127.0.0.1:8414, which demands the phone's own
//! certificate). It runs as the user `alp-tunnel` with no rights; alpd
//! starts and stops it and writes its files:
//!
//!   $ALP_TUNNEL_DIR/home.key   the home's iroh secret key (32 bytes)
//!   $ALP_TUNNEL_DIR/allow      approved phone ids, one per line
//!   $ALP_TUNNEL_RELAY          the relay's https URL (environment)
//!
//! It writes `$ALP_TUNNEL_STATUS` (default `/run/alp-tunnel/status.json`,
//! its own runtime directory; counts only). SIGHUP re-reads
//! the approved list and closes the connections of every phone no longer on
//! it. No secret is ever logged; phone ids are logged shortened.

use std::collections::HashSet;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alp_tunnel::{Refusal, Registry, parse_allow, status_json, stream_summary};
use iroh::dns::DnsResolver;
use iroh::endpoint::{Builder, Connection, presets};
use iroh::{Endpoint, EndpointId, RelayMode, RelayUrl, SecretKey, Watcher};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::signal::unix::{SignalKind, signal};

/// Must match the phone (Alparchive-mobile `mobile/alparchive/tunnel`).
const ALPN: &[u8] = b"alparchive/tunnel/0";
/// The tunnel door (ADR 0033 §6).
const TARGET: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8414));
/// The one UDP port nftables opens to the home network (ADR 0033 §9).
const PORT: u16 = 8415;
const STATUS_EVERY: Duration = Duration::from_secs(5);
/// A stream open this long is worth a line in the journal when it ends.
const SLOW_STREAM_SECS: u64 = 30;

type Reg = Arc<Mutex<Registry<EndpointId, Connection>>>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn short(id: &EndpointId) -> String {
    id.to_string().chars().take(10).collect()
}

/// How the connection carries data now: "direct", "relay" or "unknown".
fn path_word(conn: &Connection) -> &'static str {
    let paths = conn.paths();
    match paths.iter().find(|p| p.is_selected()).map(|p| p.is_relay()) {
        Some(false) => "direct",
        Some(true) => "relay",
        None => "unknown",
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("alp-tunnel: {msg}");
    std::process::exit(1)
}

fn read_key(dir: &Path) -> SecretKey {
    let b = std::fs::read(dir.join("home.key")).unwrap_or_else(|_| fail("no home key"));
    let b: [u8; 32] = b
        .try_into()
        .unwrap_or_else(|_| fail("the home key is not 32 bytes"));
    SecretKey::from_bytes(&b)
}

/// Read the approved list; a missing or unreadable file approves nobody.
fn read_allow(dir: &Path) -> HashSet<EndpointId> {
    let text = std::fs::read_to_string(dir.join("allow")).unwrap_or_default();
    let (set, bad) = parse_allow(&text, |l| EndpointId::from_str(l).ok());
    if bad > 0 {
        eprintln!("alp-tunnel: {bad} line(s) of the approved list skipped");
    }
    set
}

fn reload(dir: &Path, reg: &Reg) {
    let gone = lock(reg).replace_allowed(read_allow(dir));
    let n = lock(reg).approved();
    for c in &gone {
        c.close(2u32.into(), b"removed");
    }
    eprintln!(
        "alp-tunnel: approved list read: {n} phone(s); {} connection(s) closed",
        gone.len()
    );
}

/// A setting only the tests may change (feature `test-switches`, never in
/// the image build): the product reads none of these.
fn test_env(name: &str) -> Option<String> {
    if cfg!(feature = "test-switches") {
        std::env::var(name).ok()
    } else {
        None
    }
}

/// Our relay only, the system's own DNS only (no public fallback
/// resolvers, spec rule 9), the one UDP port on IPv4 and, when the computer
/// has it, IPv6.
fn builder(key: SecretKey, relay: &RelayUrl, port: u16, v6: bool) -> Builder {
    let dns = DnsResolver::builder()
        .with_system_defaults()
        .disable_fallback()
        .build();
    // Minimal: no public n0 relays, no n0 DNS discovery.
    let b = Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .relay_mode(RelayMode::Custom(relay.clone().into()))
        .dns_resolver(dns)
        .alpns(vec![ALPN.to_vec()])
        .clear_ip_transports()
        .bind_addr(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))
        .unwrap_or_else(|e| fail(&format!("UDP port {port}: {e}")));
    if v6 {
        b.bind_addr(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)))
            .unwrap_or_else(|e| fail(&format!("UDP port {port} (IPv6): {e}")))
    } else {
        b
    }
}

/// `$ALP_TUNNEL_RELAY` as the relay to use; only https (tests: plain http).
fn relay_from_env() -> RelayUrl {
    let relay = std::env::var("ALP_TUNNEL_RELAY").unwrap_or_default();
    // Tests only: a plain relay (the CI test runs one in dev mode).
    let plain_ok = test_env("ALP_TUNNEL_TEST_PLAIN_RELAY").as_deref() == Some("1");
    let relay = RelayUrl::from_str(&relay)
        .ok()
        .filter(|u| u.scheme() == "https" || (plain_ok && u.scheme() == "http"))
        .unwrap_or_else(|| fail("ALP_TUNNEL_RELAY is not an https URL"));
    if relay.scheme() == "http" {
        eprintln!("alp-tunnel: TEST MODE: plain relay connection");
    }
    relay
}

/// `alp-tunnel --check-relay` ("Check Relay" in Settings): make the real
/// relay connection with a throwaway key and a random UDP port, as the
/// service would, and exit 0 only when the relay accepts it within 10 s.
/// Nothing is read from or written to disk; the key is never kept.
async fn check_relay() -> ! {
    let relay = relay_from_env();
    let ep = builder(SecretKey::generate(), &relay, 0, false)
        .bind()
        .await
        .unwrap_or_else(|e| fail(&format!("could not start: {e}")));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut state = (false, false);
    while tokio::time::Instant::now() < deadline {
        let relays = ep.home_relay_status().get();
        state = (
            relays.iter().any(iroh::endpoint::RelayStatus::is_connected),
            relays.iter().any(|s| s.last_error().is_some()),
        );
        if state.0 {
            eprintln!("alp-tunnel: the relay accepted the connection");
            std::process::exit(0);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    eprintln!(
        "alp-tunnel: the relay did not accept the connection{}",
        if state.1 {
            " (it answered with an error)"
        } else {
            ""
        }
    );
    std::process::exit(1)
}

/// A panic logs its place, and its message only when that is a fixed text: a
/// made-up one can hold a key (ADR 0062; as `alp_crypto::hide::quiet_panics`,
/// which this workspace of its own does not have).
fn quiet_panics() {
    std::panic::set_hook(Box::new(|p| {
        let fixed = p.payload().downcast_ref::<&'static str>();
        eprintln!(
            "alp-tunnel: panicked at {}: {}",
            p.location().map(ToString::to_string).unwrap_or_default(),
            fixed.unwrap_or(&"(its message is not logged)")
        );
    }));
}

#[tokio::main]
async fn main() {
    quiet_panics();
    if std::env::args().nth(1).as_deref() == Some("--check-relay") {
        check_relay().await;
    }
    let dir = PathBuf::from(test_env("ALP_TUNNEL_DIR").unwrap_or_else(|| "/run/alp/tunnel".into()));
    let relay = relay_from_env();
    let target = test_env("ALP_TUNNEL_TARGET")
        .and_then(|s| SocketAddr::from_str(&s).ok())
        .unwrap_or(TARGET);
    let port = test_env("ALP_TUNNEL_PORT")
        .and_then(|s| s.parse().ok())
        .unwrap_or(PORT);
    let status = PathBuf::from(
        test_env("ALP_TUNNEL_STATUS").unwrap_or_else(|| "/run/alp-tunnel/status.json".into()),
    );
    let reg: Reg = Arc::new(Mutex::new(Registry::default()));
    reload(&dir, &reg);

    let key = read_key(&dir);
    let ep = match builder(key.clone(), &relay, port, true).bind().await {
        Ok(ep) => ep,
        Err(e) => {
            // A computer without IPv6: IPv4 alone.
            eprintln!("alp-tunnel: IPv6 not used: {e}");
            builder(key, &relay, port, false)
                .bind()
                .await
                .unwrap_or_else(|e| fail(&format!("could not start: {e}")))
        }
    };
    eprintln!("alp-tunnel: home id {}", ep.id());

    let mut hup = signal(SignalKind::hangup()).unwrap_or_else(|_| fail("no SIGHUP handler"));
    {
        let (dir, reg) = (dir.clone(), reg.clone());
        tokio::spawn(async move {
            while hup.recv().await.is_some() {
                reload(&dir, &reg);
            }
        });
    }
    {
        let (ep, reg) = (ep.clone(), reg.clone());
        tokio::spawn(async move {
            loop {
                let relays = ep.home_relay_status().get();
                let relay_up = relays.iter().any(iroh::endpoint::RelayStatus::is_connected);
                // Until the first attempt ends: starting; then online or not.
                let state = match (relay_up, relays.iter().any(|s| s.last_error().is_some())) {
                    (true, _) => "online",
                    (false, true) => "relay_unreachable",
                    (false, false) => "starting",
                };
                let text = status_json(state, relay_up, lock(&reg).phones());
                let tmp = status.with_extension("json.tmp");
                if tokio::fs::write(&tmp, text).await.is_ok() {
                    let _ = tokio::fs::rename(&tmp, &status).await;
                }
                tokio::time::sleep(STATUS_EVERY).await;
            }
        });
    }

    while let Some(incoming) = ep.accept().await {
        let reg = reg.clone();
        tokio::spawn(async move {
            let Ok(conn) = incoming.await else { return };
            let who = conn.remote_id();
            let n = match lock(&reg).admit(&who, conn.clone()) {
                Ok(n) => n,
                Err(why) => {
                    let (code, text): (u32, &[u8]) = match why {
                        Refusal::NotApproved => (1, b"not approved"),
                        Refusal::TooMany => (3, b"too many connections"),
                    };
                    eprintln!(
                        "alp-tunnel: refused {} ({})",
                        short(&who),
                        String::from_utf8_lossy(text)
                    );
                    conn.close(code.into(), text);
                    return;
                }
            };
            eprintln!("alp-tunnel: phone {} connected", short(&who));
            while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                let conn = conn.clone();
                tokio::spawn(async move {
                    let Ok(Ok(tcp)) =
                        tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(target))
                            .await
                    else {
                        return;
                    };
                    let (mut r, mut w) = tcp.into_split();
                    // When the phone's side ends (done, or the app gave up
                    // on a request), nginx must see it at once: otherwise it
                    // waits for the rest of an upload for up to 10 minutes,
                    // holding one of the phone's connection slots (field
                    // report 0.2.89: remote uploads failing with 503).
                    // nginx takes this end as the request given up, so the
                    // phone's door ends its side only when its answer is
                    // no longer wanted (proxy.rs in the app).
                    let up = async {
                        let n = tokio::io::copy(&mut recv, &mut w).await;
                        let _ = w.shutdown().await;
                        n
                    };
                    let down = async {
                        let n = tokio::io::copy(&mut r, &mut send).await;
                        let _ = send.finish();
                        n
                    };
                    let started = tokio::time::Instant::now();
                    let (up, down) = tokio::join!(up, down);
                    // Field report 0.2.93: remote uploads stalled for minutes
                    // and nothing on the home side said why. A stream that
                    // lived long or ended with an error is logged with its
                    // byte counts, how it ended and the path (direct or
                    // relay). Counts and words, and the phone's short id
                    // (first 10 characters of its public endpoint id, as in
                    // the connected/disconnected lines): no address, never
                    // the full id.
                    let secs = started.elapsed().as_secs();
                    if secs >= SLOW_STREAM_SECS || up.is_err() || down.is_err() {
                        eprintln!(
                            "alp-tunnel: stream of {} ended after {secs} s: {}",
                            short(&who),
                            stream_summary(&up, &down, path_word(&conn)),
                        );
                    }
                });
            }
            lock(&reg).forget(&who, n);
            eprintln!("alp-tunnel: phone {} disconnected", short(&who));
        });
    }
}
