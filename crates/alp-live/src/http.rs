// SPDX-License-Identifier: AGPL-3.0-or-later
//! Minimal HTTP/1.1 client for loopback services (Immich on 127.0.0.1).
//! One request per connection (`Connection: close`); never used for the
//! network outside this computer.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub struct Response {
    pub status: u16,
    /// Header lines as sent: lower-case name, trimmed value.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Never what it says: keys and sign-in tokens come in one (ADR 0062).
impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Response({}, {} bytes)", self.status, self.body.len())
    }
}

impl Response {
    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.body).ok()
    }

    /// The value of the cookie `name` among the `Set-Cookie` headers.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k == "set-cookie")
            .filter_map(|(_, v)| v.split(';').next()?.split_once('='))
            .find(|(k, _)| k.trim() == name)
            .map(|(_, v)| v.trim())
    }
}

/// Send one request to `addr` (`127.0.0.1:port`). `headers` are extra
/// header lines without CRLF.
pub fn request(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[String],
    body: Option<&[u8]>,
) -> std::io::Result<Response> {
    request_within(30, addr, method, path, headers, body)
}

/// [`request`] that waits at most `secs` for each read and write.
pub fn request_within(
    secs: u64,
    addr: &str,
    method: &str,
    path: &str,
    headers: &[String],
    body: Option<&[u8]>,
) -> std::io::Result<Response> {
    let mut s = TcpStream::connect_timeout(
        &addr
            .parse()
            .map_err(|e| std::io::Error::other(format!("{addr}: {e}")))?,
        Duration::from_secs(3),
    )?;
    s.set_read_timeout(Some(Duration::from_secs(secs)))?;
    s.set_write_timeout(Some(Duration::from_secs(secs)))?;
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nAccept: application/json\r\n"
    );
    for h in headers {
        req.push_str(h);
        req.push_str("\r\n");
    }
    if let Some(b) = body {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            b.len()
        ));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes())?;
    if let Some(b) = body {
        s.write_all(b)?;
    }
    read_answer(&mut s, LARGEST)
}

/// The most an answer may be, with its head.
const LARGEST: usize = 16 << 20;

/// Reads until the answer is whole, not until the other side closes: one
/// that closes late would hold the caller up.
fn read_answer(s: &mut impl Read, most: usize) -> std::io::Result<Response> {
    let bad = || std::io::Error::other("malformed HTTP response");
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 << 10];
    // Where the final answer begins, and how long it will be, once known.
    let mut needs: Option<usize> = None;
    let mut head_read = false;
    let mut chunked = false;
    loop {
        let n = match s.read(&mut buf) {
            Ok(0) => return parse(&raw).ok_or_else(bad),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        raw.extend_from_slice(&buf[..n]);
        if raw.len() > most {
            return Err(std::io::Error::other("the HTTP response is too large"));
        }
        if !head_read && let Some(at) = body_start(&raw) {
            head_read = true;
            let h = Head::parse(&raw[at.0..at.1 - 4]).ok_or_else(bad)?;
            chunked = h.chunked;
            needs = h.len.map(|n| at.1.saturating_add(n));
        }
        let whole = if chunked {
            // The last chunk ends with an empty line; that a chunk may end
            // so too is told by the parsing.
            raw.ends_with(b"\r\n\r\n")
        } else {
            needs.is_some_and(|n| raw.len() >= n)
        };
        if whole && let Some(r) = parse(&raw) {
            return Ok(r);
        }
    }
}

/// Start and end of the head of the final answer; those before it (100
/// "go on", 103) only say that it comes.
fn body_start(raw: &[u8]) -> Option<(usize, usize)> {
    let mut from = 0;
    loop {
        let end = from + raw.get(from..)?.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
        let status = raw[from..end]
            .split(|b| *b == b' ')
            .nth(1)
            .unwrap_or_default();
        if status.len() == 3 && status[0] == b'1' && status != b"101" {
            from = end;
        } else {
            return Some((from, end));
        }
    }
}

struct Head {
    status: u16,
    chunked: bool,
    len: Option<usize>,
    headers: Vec<(String, String)>,
}

impl Head {
    fn parse(head: &[u8]) -> Option<Self> {
        let mut lines = std::str::from_utf8(head).ok()?.split("\r\n");
        let mut h = Self {
            status: lines.next()?.split_whitespace().nth(1)?.parse().ok()?,
            chunked: false,
            len: None,
            headers: Vec::new(),
        };
        for l in lines {
            let (k, v) = l.split_once(':')?;
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            if k == "transfer-encoding" && v.eq_ignore_ascii_case("chunked") {
                h.chunked = true;
            } else if k == "content-length" {
                // Digits only, and one length: with two nobody knows where
                // the answer ends.
                if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let n = v.parse::<usize>().ok()?;
                if h.len.is_some_and(|l| l != n) {
                    return None;
                }
                h.len = Some(n);
            }
            h.headers.push((k, v.to_string()));
        }
        Some(h)
    }
}

/// Parse a complete HTTP/1.1 response (Content-Length, chunked or EOF).
pub fn parse(raw: &[u8]) -> Option<Response> {
    let (from, end) = body_start(raw)?;
    let h = Head::parse(&raw[from..end - 4])?;
    let rest = &raw[end..];
    let body = if h.chunked {
        dechunk(rest)?
    } else if let Some(n) = h.len {
        rest.get(..n)?.to_vec()
    } else {
        rest.to_vec()
    };
    Some(Response {
        status: h.status,
        headers: h.headers,
        body,
    })
}

fn dechunk(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = b.windows(2).position(|w| w == b"\r\n")?;
        let size_txt = std::str::from_utf8(&b[..eol]).ok()?;
        let size = usize::from_str_radix(size_txt.split(';').next()?.trim(), 16).ok()?;
        b = &b[eol + 2..];
        if size == 0 {
            // Lines after it, if any, up to an empty one.
            return (b.starts_with(b"\r\n") || b.windows(4).any(|w| w == b"\r\n\r\n"))
                .then_some(out);
        }
        out.extend_from_slice(b.get(..size)?);
        b = b.get(size..)?.strip_prefix(b"\r\n")?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_length_and_chunked() {
        let r = parse(b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\n{}junk").unwrap();
        assert_eq!((r.status, r.body.as_slice()), (201, &b"{}"[..]));
        let r = parse(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n4\r\n\":1}\r\n0\r\n\r\n").unwrap();
        assert_eq!(r.json().unwrap()["a"], 1);
        assert!(parse(b"garbage").is_none());
    }

    /// Gives its parts one by one, then never ends: like a service that does
    /// not close.
    struct Open(Vec<&'static [u8]>);
    impl Read for Open {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            assert!(!self.0.is_empty(), "read after the answer was whole");
            let p = self.0.remove(0);
            b[..p.len()].copy_from_slice(p);
            Ok(p.len())
        }
    }

    #[test]
    fn an_answer_is_read_to_its_own_end() {
        let get = |p: &[&'static [u8]]| read_answer(&mut Open(p.to_vec()), 200);
        let r = get(&[
            b"HTTP/1.1 200 OK\r\nContent-Le",
            b"ngth: 4\r\n\r\nab",
            b"cd",
        ])
        .unwrap();
        assert_eq!(r.body, b"abcd");
        // A chunk that ends like the last one does.
        let r = get(&[
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
            b"4\r\nab\r\n\r\n",
            b"0\r\n",
            b"\r\n",
        ])
        .unwrap();
        assert_eq!(r.body, b"ab\r\n");
        // Told first that it comes.
        let r = get(&[
            b"HTTP/1.1 100 Continue\r\n\r\n",
            b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n",
        ])
        .unwrap();
        assert_eq!(r.status, 204);
        assert!(
            get(&[
                b"HTTP/1.1 200 OK\r\nContent-Length: 400\r\n\r\n",
                &[b'x'; 180]
            ])
            .is_err()
        );
        // Cut off in the last lines.
        assert!(
            parse(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n0\r\n")
                .is_none()
        );
        assert!(
            parse(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nabc0\r\n\r\n")
                .is_none()
        );
    }

    #[test]
    fn http_request_parsing_edges() {
        let to_raw = |s: &str| s.as_bytes().to_vec();

        // 1. Empty request.
        assert!(!super::parse(&[]).is_some(), "empty request");

        // 2. Header without a colon.
        let raw = to_raw("HTTP/1.1 200 OK\r\nFoo\r\n\r\n");
        assert!(!super::parse(&raw).is_some(), "header without colon");

        // 3. Body shorter than Content-Length.
        let raw = to_raw("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n123");
        assert!(
            !super::parse(&raw).is_some(),
            "body shorter than Content-Length"
        );

        // 4. Body longer than Content-Length (current code accepts it).
        let raw = to_raw("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n1234567");
        assert!(
            super::parse(&raw).is_some(),
            "body longer than Content-Length"
        );

        // 5. Content-Length twice: the same one is fine, another is not.
        let raw = to_raw("HTTP/1.1 200 OK\r\nContent-Length: 3\r\nContent-Length: 3\r\n\r\n123");
        assert_eq!(super::parse(&raw).unwrap().body, b"123");
        let raw = to_raw("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 3\r\n\r\n123");
        assert!(super::parse(&raw).is_none(), "two lengths");

        // 6. and 7. A Content-Length that is no length.
        for n in ["-1", "+1", "", "999999999999999999999999999"] {
            let raw = to_raw(&format!("HTTP/1.1 200 OK\r\nContent-Length: {n}\r\n\r\n"));
            assert!(super::parse(&raw).is_none(), "Content-Length {n}");
        }

        // 8. No Content-Length but body present; body is all rest.
        let raw = to_raw("HTTP/1.1 200 OK\r\n\r\nhello");
        let resp = super::parse(&raw).expect("no Content-Length");
        assert!(
            resp.body == b"hello",
            "no Content-Length: body should be all rest"
        );

        // 9. No Content-Length and no body.
        let raw = to_raw("HTTP/1.1 200 OK\r\n\r\n");
        let resp = super::parse(&raw).expect("no body");
        assert!(resp.body.is_empty(), "no body: body should be empty");

        // 10. Content-Length zero.
        let raw = to_raw("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        let resp = super::parse(&raw).expect("Content-Length zero");
        assert!(
            resp.body.is_empty(),
            "Content-Length zero: body should be empty"
        );

        // 11. Header with leading/trailing spaces.
        let raw = to_raw("HTTP/1.1 200 OK\r\n  Foo  :   bar  \r\n\r\n");
        let resp = super::parse(&raw).expect("header spacing");
        assert!(
            resp.headers
                .contains(&(String::from("foo"), String::from("bar"))),
            "header spacing: key and value should be trimmed and lowercased"
        );
    }
}
