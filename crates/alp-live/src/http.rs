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
    let mut raw = Vec::new();
    s.take(16 << 20).read_to_end(&mut raw)?;
    parse(&raw).ok_or_else(|| std::io::Error::other("malformed HTTP response"))
}

/// Parse a complete HTTP/1.1 response (Content-Length, chunked or EOF).
pub fn parse(raw: &[u8]) -> Option<Response> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let status = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let mut chunked = false;
    let mut len = None;
    let mut headers = Vec::new();
    for l in lines {
        let (k, v) = l.split_once(':')?;
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        headers.push((k.clone(), v.to_string()));
        if k == "transfer-encoding" && v.eq_ignore_ascii_case("chunked") {
            chunked = true;
        } else if k == "content-length" {
            len = v.parse::<usize>().ok();
        }
    }
    let rest = &raw[end + 4..];
    let body = if chunked {
        dechunk(rest)?
    } else if let Some(n) = len {
        rest.get(..n)?.to_vec()
    } else {
        rest.to_vec()
    };
    Some(Response {
        status,
        headers,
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
            return Some(out);
        }
        out.extend_from_slice(b.get(..size)?);
        b = b.get(size + 2..)?;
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

        // 5. Duplicate Content-Length; last one wins.
        let raw = to_raw("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 3\r\n\r\n123");
        let resp = super::parse(&raw).expect("duplicate Content-Length");
        assert!(
            resp.body == b"123",
            "duplicate Content-Length: expected body length 3"
        );

        // 6. Negative Content-Length (currently accepted, body empty).
        let raw = to_raw("HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n");
        assert!(
            super::parse(&raw).is_some(),
            "negative Content-Length: should be accepted"
        );

        // 7. Huge Content-Length that cannot parse to usize (currently accepted).
        let raw = to_raw("HTTP/1.1 200 OK\r\nContent-Length: 999999999999999999999999999\r\n\r\n");
        assert!(
            super::parse(&raw).is_some(),
            "huge Content-Length: should be accepted"
        );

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
