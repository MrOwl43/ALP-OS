// SPDX-License-Identifier: AGPL-3.0-or-later
//! Test only (T-REMOTE-01, the Docker end-to-end test): a phone stand-in.
//! It dials the home by its tunnel id and offers a local TCP port; every
//! connection to that port becomes one stream through the tunnel, as the
//! app's proxy does (ADR 0033 §3). TLS is then spoken by the test (curl),
//! end to end with nginx's tunnel door.
//!
//!   alp-tunnel-sim id <key-file>
//!       print the phone's tunnel id (a new key is made if the file is missing)
//!   alp-tunnel-sim proxy <key-file> <home-id> <relay-url> <listen-addr> [<home ip:port>]
//!       RELAY_ONLY=1: no direct path at all (the phone is "away from home")

use std::net::SocketAddr;
use std::str::FromStr;
use std::time::Instant;

use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey};
use tokio::net::TcpListener;

const ALPN: &[u8] = b"alparchive/tunnel/0";

fn fail(msg: &str) -> ! {
    eprintln!("alp-tunnel-sim: {msg}");
    std::process::exit(1)
}

fn key(path: &str) -> SecretKey {
    if let Ok(b) = std::fs::read(path) {
        let b: [u8; 32] = b.try_into().unwrap_or_else(|_| fail("key file"));
        return SecretKey::from_bytes(&b);
    }
    let k = SecretKey::generate();
    std::fs::write(path, k.to_bytes()).unwrap_or_else(|_| fail("cannot write the key file"));
    k
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("id") if a.len() == 3 => println!("{}", key(&a[2]).public()),
        Some("proxy") if a.len() >= 6 => proxy(&a[2], &a[3], &a[4], &a[5], a.get(6)).await,
        _ => fail("usage: id <key> | proxy <key> <home-id> <relay-url> <listen> [<home ip:port>]"),
    }
}

async fn proxy(keyf: &str, home: &str, relay: &str, listen: &str, direct: Option<&String>) {
    let relay = RelayUrl::from_str(relay).unwrap_or_else(|_| fail("relay URL"));
    let mut b = Endpoint::builder(presets::Minimal)
        .secret_key(key(keyf))
        .relay_mode(RelayMode::Custom(relay.clone().into()));
    if std::env::var("RELAY_ONLY").is_ok() {
        b = b.clear_ip_transports();
    }
    let ep = b
        .bind()
        .await
        .unwrap_or_else(|e| fail(&format!("bind: {e}")));
    let mut addr =
        EndpointAddr::new(EndpointId::from_str(home).unwrap_or_else(|_| fail("home id")))
            .with_relay_url(relay);
    if let Some(d) = direct {
        addr = addr.with_ip_addr(SocketAddr::from_str(d).unwrap_or_else(|_| fail("home ip:port")));
    }
    let t = Instant::now();
    let conn = ep
        .connect(addr, ALPN)
        .await
        .unwrap_or_else(|e| fail(&format!("connect: {e}")));
    eprintln!("alp-tunnel-sim: connected in {:?}", t.elapsed());
    let l = TcpListener::bind(listen)
        .await
        .unwrap_or_else(|e| fail(&format!("listen: {e}")));
    println!("ready");
    // Ends when the home closes the connection (e.g. the phone was removed).
    let closed = conn.clone();
    tokio::spawn(async move {
        let why = closed.closed().await;
        eprintln!("alp-tunnel-sim: closed by the home: {why}");
        std::process::exit(3);
    });
    loop {
        let Ok((tcp, _)) = l.accept().await else {
            continue;
        };
        let conn = conn.clone();
        tokio::spawn(async move {
            let Ok((mut send, mut recv)) = conn.open_bi().await else {
                return;
            };
            let (mut r, mut w) = tcp.into_split();
            let up = async {
                let n = tokio::io::copy(&mut r, &mut send).await;
                let _ = send.finish();
                n
            };
            let down = tokio::io::copy(&mut recv, &mut w);
            let _ = tokio::join!(up, down);
        });
    }
}
