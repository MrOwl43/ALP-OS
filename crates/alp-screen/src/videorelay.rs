// SPDX-License-Identifier: AGPL-3.0-or-later
//! Video in the large preview of Files (demo 0.35): GTK plays a video only
//! from an address GStreamer can open itself, and alpd's console socket is
//! not one (a Unix socket with the console's sign-in). This relay is that
//! address for one video while it is shown:
//!
//! - it listens on the loopback only (`127.0.0.1`, a port the system
//!   chooses) and answers one path, a random 128-bit word; everything else
//!   is 404 and nothing is ever written;
//! - each request is passed to alpd as `live/files/play` in parts of at
//!   most [`PART`] bytes (alpd checks the sign-in, the file and that it is
//!   a video, as for every other file the screen shows), so a video of
//!   gigabytes never sits in memory;
//! - it stops when the preview drops it ([`Relay`]'s `Drop`).
//!
//! The address is never logged.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use crate::api::Client;

/// Bytes asked of alpd at a time (its own largest part).
pub const PART: usize = 4 << 20;
/// A request's head is never longer.
const HEAD_MAX: usize = 8 * 1024;
/// Answers at the same time (GStreamer uses one or two).
const OPEN_MAX: usize = 8;
/// The whole head must arrive within this time.
const HEAD_WAIT: Duration = Duration::from_secs(10);

/// The relay of one video; dropped, it stops.
pub struct Relay {
    addr: SocketAddr,
    word: String,
    stop: Arc<AtomicBool>,
}

/// A random word for the path, from the system's random source.
fn random_word() -> std::io::Result<String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

impl Relay {
    /// Starts relaying `query` (from [`Client::play_query`]).
    pub fn start(client: Arc<Client>, query: String) -> std::io::Result<Relay> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        let addr = listener.local_addr()?;
        let word = random_word()?;
        let stop = Arc::new(AtomicBool::new(false));
        let (w, s) = (word.clone(), stop.clone());
        std::thread::Builder::new()
            .name("video-relay".into())
            .spawn(move || {
                // At most OPEN_MAX answers at a time (review 2026-12-24): a
                // flood of slow connections must not use up the screen.
                let open = Arc::new(AtomicUsize::new(0));
                for conn in listener.incoming() {
                    if s.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(conn) = conn else { continue };
                    if open.fetch_add(1, Ordering::SeqCst) >= OPEN_MAX {
                        open.fetch_sub(1, Ordering::SeqCst);
                        drop(conn);
                        continue;
                    }
                    let (c, q, w, s, o) = (
                        client.clone(),
                        query.clone(),
                        w.clone(),
                        s.clone(),
                        open.clone(),
                    );
                    let spawned = std::thread::Builder::new()
                        .name("video-relay-conn".into())
                        .spawn(move || {
                            answer(conn, &c, &q, &w, &s);
                            o.fetch_sub(1, Ordering::SeqCst);
                        });
                    if spawned.is_err() {
                        open.fetch_sub(1, Ordering::SeqCst);
                    }
                }
            })?;
        Ok(Relay { addr, word, stop })
    }

    /// The address GStreamer opens.
    pub fn uri(&self) -> String {
        format!("http://{}/{}", self.addr, self.word)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the waiting `accept` so the thread sees the stop.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
    }
}

/// What a request asks for: `HEAD` or not, and the range (`None`: all).
#[derive(Debug, PartialEq, Eq)]
struct Wish {
    head_only: bool,
    range: Option<(u64, Option<u64>)>,
}

/// Reads a request for `/<word>`; `None` for anything else.
fn read_wish(head: &str, word: &str) -> Option<Wish> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let head_only = match first.next()? {
        "GET" => false,
        "HEAD" => true,
        _ => return None,
    };
    // The same time whatever the guess (review 2026-12-24).
    let path = first.next()?.as_bytes();
    let want = format!("/{word}");
    let want = want.as_bytes();
    if path.len() != want.len() || path.iter().zip(want).fold(0u8, |acc, (a, b)| acc | (a ^ b)) != 0
    {
        return None;
    }
    let range = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("range"))
        .and_then(|(_, v)| {
            let (a, z) = v.trim().strip_prefix("bytes=")?.split_once('-')?;
            let a: u64 = a.trim().parse().ok()?;
            let z = z.trim();
            Some((a, if z.is_empty() { None } else { z.parse().ok() }))
        });
    Some(Wish { head_only, range })
}

fn answer(mut s: TcpStream, c: &Client, q: &str, word: &str, stop: &AtomicBool) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(30)));
    let mut raw = Vec::new();
    let mut buf = [0u8; 1024];
    let started = std::time::Instant::now();
    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
        if started.elapsed() > HEAD_WAIT {
            return;
        }
        match s.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
        }
        if raw.len() > HEAD_MAX {
            return;
        }
    }
    let head = String::from_utf8_lossy(&raw);
    let Some(wish) = read_wish(&head, word) else {
        let _ = s
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    };
    let from = wish.range.map_or(0, |(a, _)| a);
    let first = match c.get_part(q, from, PART) {
        Ok(p) if from < p.total => p,
        Ok(p) => {
            let _ = s.write_all(
                format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    p.total
                )
                .as_bytes(),
            );
            return;
        }
        Err(_) => {
            let _ = s.write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        }
    };
    let total = first.total;
    let end = wish
        .range
        .and_then(|(_, z)| z)
        .map_or(total - 1, |z| z.min(total - 1));
    if end < from {
        return;
    }
    let status = if wish.range.is_some() {
        format!("206 Partial Content\r\nContent-Range: bytes {from}-{end}/{total}")
    } else {
        "200 OK".to_string()
    };
    let kind = if first.kind.starts_with("video/") {
        first.kind.as_str()
    } else {
        "application/octet-stream"
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
        end - from + 1
    );
    if s.write_all(head.as_bytes()).is_err() || wish.head_only {
        return;
    }
    let mut at = from;
    let mut part = first.body;
    loop {
        let want = usize::try_from(end - at + 1).unwrap_or(usize::MAX);
        part.truncate(want);
        if part.is_empty() || s.write_all(&part).is_err() {
            return;
        }
        at += part.len() as u64;
        if at > end || stop.load(Ordering::SeqCst) {
            return;
        }
        part = match c.get_part(q, at, PART.min(want - part.len())) {
            Ok(p) => p.body,
            Err(_) => return,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small alpd that serves `data` in parts of at most 7 bytes.
    fn fake_alpd(data: Vec<u8>) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let data = data.clone();
                std::thread::spawn(move || {
                    let mut c = c;
                    let mut raw = Vec::new();
                    let mut b = [0u8; 512];
                    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        let n = c.read(&mut b).unwrap();
                        raw.extend_from_slice(&b[..n]);
                    }
                    let h = String::from_utf8_lossy(&raw).to_string();
                    assert!(h.starts_with("GET /api/v1/live/files/play?gallery=x "));
                    let r = h.split("Range: bytes=").nth(1).unwrap();
                    let (a, z) = r.split("\r\n").next().unwrap().split_once('-').unwrap();
                    let a: usize = a.parse().unwrap();
                    let z: usize = z.parse::<usize>().unwrap().min(a + 6).min(data.len() - 1);
                    let body = &data[a..=z];
                    let head = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nContent-Range: bytes {a}-{z}/{}\r\nContent-Length: {}\r\n\r\n",
                        data.len(),
                        body.len()
                    );
                    c.write_all(head.as_bytes()).unwrap();
                    c.write_all(body).unwrap();
                });
            }
        });
        port
    }

    fn get(uri: &str, range: Option<&str>) -> (String, Vec<u8>) {
        let rest = uri.strip_prefix("http://").unwrap();
        let (addr, path) = rest.split_once('/').unwrap();
        let mut s = TcpStream::connect(addr).unwrap();
        let r = range.map_or(String::new(), |r| format!("Range: {r}\r\n"));
        write!(s, "GET /{path} HTTP/1.1\r\nHost: x\r\n{r}\r\n").unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (
            String::from_utf8_lossy(&raw[..split]).to_string(),
            raw[split + 4..].to_vec(),
        )
    }

    #[test]
    fn a_video_is_relayed_in_parts() {
        let data: Vec<u8> = (0..100u8).collect();
        let c = Arc::new(Client::new(fake_alpd(data.clone())));
        let q = Client::play_query(&serde_json::json!({"gallery": "x"})).unwrap();
        let r = Relay::start(c, q).unwrap();
        let (head, body) = get(&r.uri(), None);
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(head.contains("Content-Length: 100"));
        assert_eq!(body, data);
        let (head, body) = get(&r.uri(), Some("bytes=10-29"));
        assert!(head.contains("Content-Range: bytes 10-29/100"), "{head}");
        assert_eq!(body, &data[10..30]);
        let (head, body) = get(&r.uri(), Some("bytes=95-"));
        assert!(head.contains("bytes 95-99/100"));
        assert_eq!(body, &data[95..]);
        let (head, _) = get(&r.uri(), Some("bytes=100-"));
        assert!(head.starts_with("HTTP/1.1 416"), "{head}");
        // Only its own word.
        let other = format!("{}x", r.uri());
        assert!(get(&other, None).0.starts_with("HTTP/1.1 404"));
        let uri = r.uri();
        drop(r);
        std::thread::sleep(Duration::from_millis(100));
        let rest = uri.strip_prefix("http://").unwrap();
        assert!(TcpStream::connect(rest.split_once('/').unwrap().0).is_err());
    }

    #[test]
    fn requests_are_read_strictly() {
        let w = |h: &str| read_wish(h, "abc");
        assert_eq!(
            w("GET /abc HTTP/1.1\r\nrange: bytes=5-\r\n"),
            Some(Wish {
                head_only: false,
                range: Some((5, None))
            })
        );
        assert_eq!(
            w("HEAD /abc HTTP/1.1\r\nRange: bytes=1-2\r\n").map(|x| (x.head_only, x.range)),
            Some((true, Some((1, Some(2)))))
        );
        assert_eq!(
            w("GET /abc HTTP/1.1\r\nRange: bytes=-5\r\n").unwrap().range,
            None
        );
        for bad in [
            "POST /abc HTTP/1.1",
            "GET /abd HTTP/1.1",
            "GET /abc/../x HTTP/1.1",
            "",
        ] {
            assert_eq!(w(bad), None, "{bad}");
        }
    }
}
