// SPDX-License-Identifier: AGPL-3.0-or-later
//! A small HTTP/1.1 reader and writer, and `multipart/form-data` parsing:
//! just enough for the photo service's calls to `/ping` and `/predict`.
//!
//! The server only listens on the loopback address, but the bodies it reads
//! carry pictures from the archive, which are untrusted: every size is
//! capped, and anything unexpected is refused rather than guessed at.

use std::io::{BufRead, Read, Write};

/// Limits on one request.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Request line plus headers, in bytes.
    pub head: usize,
    /// Body, in bytes (after removing chunked framing).
    pub body: usize,
}

/// Default limits: 16 KiB of headers and a 48 MiB body. The photo
/// service's previews are well under 1 MiB; a 48 MiB cap still lets a
/// very large preview through without letting anyone fill the memory.
pub const LIMITS: Limits = Limits {
    head: 16 * 1024,
    body: 48 * 1024 * 1024,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// Header names lower-cased.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Whether the client wants the connection kept open.
    pub keep_alive: bool,
}

impl Request {
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum HttpError {
    /// Bad framing: answer 400 and close.
    Bad(String),
    /// Too large: answer 413 and close.
    TooLarge,
    /// The connection broke or timed out: close without answering.
    Io(String),
}

fn line(r: &mut impl BufRead, left: &mut usize) -> Result<Option<String>, HttpError> {
    let mut buf = Vec::new();
    let n = r
        .take(*left as u64 + 1)
        .read_until(b'\n', &mut buf)
        .map_err(|e| HttpError::Io(e.to_string()))?;
    if n == 0 {
        return Ok(None);
    }
    if n > *left {
        return Err(HttpError::TooLarge);
    }
    *left -= n;
    if buf.last() != Some(&b'\n') {
        return Err(HttpError::Bad("line without an end".into()));
    }
    buf.pop();
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| HttpError::Bad("header is not UTF-8".into()))
}

fn read_exact(r: &mut impl Read, n: usize, out: &mut Vec<u8>) -> Result<(), HttpError> {
    let start = out.len();
    out.resize(start + n, 0);
    r.read_exact(&mut out[start..])
        .map_err(|e| HttpError::Io(e.to_string()))
}

/// The lengths of all chunks of a body: 100,000 chunks and more.
const MOST_FRAMING: usize = 1 << 20;

/// Reads one request. `Ok(None)` means the client closed the connection
/// cleanly before sending anything.
pub fn read_request(r: &mut impl BufRead, limits: Limits) -> Result<Option<Request>, HttpError> {
    let mut left = limits.head;
    // Skip empty lines between requests, as RFC 9112 allows.
    let first = loop {
        match line(r, &mut left)? {
            None => return Ok(None),
            Some(l) if l.is_empty() => continue,
            Some(l) => break l,
        }
    };
    let mut parts = first.split(' ');
    let (Some(method), Some(path), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(HttpError::Bad("bad request line".into()));
    };
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(HttpError::Bad("unsupported HTTP version".into()));
    }
    let mut headers = Vec::new();
    loop {
        let l = line(r, &mut left)?.ok_or_else(|| HttpError::Io("closed in headers".into()))?;
        if l.is_empty() {
            break;
        }
        let (k, v) = l
            .split_once(':')
            .ok_or_else(|| HttpError::Bad("header without a colon".into()))?;
        if k.is_empty() || k.contains(char::is_whitespace) {
            return Err(HttpError::Bad("bad header name".into()));
        }
        headers.push((k.to_ascii_lowercase(), v.trim().to_string()));
    }
    let get = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    if headers
        .iter()
        .filter(|(k, _)| k == "transfer-encoding")
        .count()
        > 1
    {
        return Err(HttpError::Bad("more than one transfer encoding".into()));
    }
    let chunked = match get("transfer-encoding") {
        None => false,
        Some(v) if v.eq_ignore_ascii_case("chunked") => true,
        Some(_) => return Err(HttpError::Bad("unsupported transfer encoding".into())),
    };
    let lengths: Vec<&str> = headers
        .iter()
        .filter(|(k, _)| k == "content-length")
        .map(|(_, v)| v.as_str())
        .collect();
    if chunked && !lengths.is_empty() {
        return Err(HttpError::Bad("both chunked and a length".into()));
    }
    if lengths.len() > 1 {
        return Err(HttpError::Bad("more than one content-length".into()));
    }
    let mut body = Vec::new();
    if chunked {
        // Of the whole body: many tiny pieces would keep a place for long.
        let mut framing = MOST_FRAMING;
        loop {
            let mut head_left = limits.head.min(framing);
            let had = head_left;
            let size_line =
                line(r, &mut head_left)?.ok_or_else(|| HttpError::Io("closed in body".into()))?;
            framing -= had - head_left;
            let hex = size_line.split(';').next().unwrap_or("").trim();
            let size = usize::from_str_radix(hex, 16)
                .map_err(|_| HttpError::Bad("bad chunk size".into()))?;
            if size == 0 {
                // Trailers, up to the empty line.
                loop {
                    let t = line(r, &mut head_left)?
                        .ok_or_else(|| HttpError::Io("closed in trailers".into()))?;
                    if t.is_empty() {
                        break;
                    }
                }
                break;
            }
            if body.len().saturating_add(size) > limits.body {
                return Err(HttpError::TooLarge);
            }
            read_exact(r, size, &mut body)?;
            let mut crlf = [0u8; 2];
            r.read_exact(&mut crlf)
                .map_err(|e| HttpError::Io(e.to_string()))?;
            if crlf != *b"\r\n" {
                return Err(HttpError::Bad("chunk without its line end".into()));
            }
        }
    } else if let Some(n) = lengths.first() {
        let n: usize = n
            .parse()
            .map_err(|_| HttpError::Bad("bad content-length".into()))?;
        if n > limits.body {
            return Err(HttpError::TooLarge);
        }
        read_exact(r, n, &mut body)?;
    }
    // The header may be there more than once; "close" goes first.
    let says = |word: &str| {
        headers
            .iter()
            .filter(|(k, _)| k == "connection")
            .flat_map(|(_, v)| v.split(','))
            .any(|t| t.trim().eq_ignore_ascii_case(word))
    };
    let keep_alive = !says("close") && (says("keep-alive") || version == "HTTP/1.1");
    Ok(Some(Request {
        method: method.to_string(),
        path: path.to_string(),
        headers,
        body,
        keep_alive,
    }))
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// Writes a whole response.
pub fn write_response(
    w: &mut impl Write,
    status: u16,
    content_type: &str,
    body: &[u8],
    keep_alive: bool,
) -> std::io::Result<()> {
    write!(
        w,
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: {}\r\n\r\n",
        reason(status),
        body.len(),
        if keep_alive { "keep-alive" } else { "close" }
    )?;
    w.write_all(body)?;
    w.flush()
}

/// One field of a `multipart/form-data` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part<'a> {
    pub name: String,
    /// In the request's body: a photo is not copied.
    pub data: &'a [u8],
}

fn boundary(content_type: &str) -> Option<String> {
    let mut it = content_type.split(';');
    if !it
        .next()?
        .trim()
        .eq_ignore_ascii_case("multipart/form-data")
    {
        return None;
    }
    for p in it {
        let (k, v) = p.split_once('=')?;
        if k.trim().eq_ignore_ascii_case("boundary") {
            let v = v.trim().trim_matches('"');
            if v.is_empty() || v.len() > 200 {
                return None;
            }
            return Some(v.to_string());
        }
    }
    None
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from > hay.len() {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

fn field_name(disposition: &str) -> Option<String> {
    let mut it = disposition.split(';');
    if !it.next()?.trim().eq_ignore_ascii_case("form-data") {
        return None;
    }
    for p in it {
        if let Some((k, v)) = p.split_once('=')
            && k.trim().eq_ignore_ascii_case("name")
        {
            return Some(v.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// Splits a `multipart/form-data` body into its fields. At most
/// `max_parts` fields are read.
pub fn multipart<'a>(
    content_type: &str,
    body: &'a [u8],
    max_parts: usize,
) -> Result<Vec<Part<'a>>, String> {
    let b = boundary(content_type).ok_or("not multipart/form-data with a boundary")?;
    let delim = format!("--{b}").into_bytes();
    let next_delim = format!("\r\n--{b}").into_bytes();
    let mut at = find(body, &delim, 0).ok_or("no first boundary")? + delim.len();
    let mut parts = Vec::new();
    loop {
        if body[at..].starts_with(b"--") {
            return Ok(parts);
        }
        if !body[at..].starts_with(b"\r\n") {
            return Err("boundary not followed by a line end".into());
        }
        at += 2;
        let head_end = find(body, b"\r\n\r\n", at).ok_or("part without headers' end")?;
        if head_end - at > 4096 {
            return Err("part headers too long".into());
        }
        let head =
            std::str::from_utf8(&body[at..head_end]).map_err(|_| "part headers not UTF-8")?;
        let mut name = None;
        for h in head.split("\r\n") {
            if let Some((k, v)) = h.split_once(':')
                && k.trim().eq_ignore_ascii_case("content-disposition")
            {
                name = field_name(v);
            }
        }
        let data_start = head_end + 4;
        // A photo may hold the same bytes with something else behind them.
        let mut end = data_start;
        loop {
            end = find(body, &next_delim, end).ok_or("part without a closing boundary")?;
            let rest = &body[end + next_delim.len()..];
            if rest.starts_with(b"\r\n") || rest.starts_with(b"--") {
                break;
            }
            end += 1;
        }
        let name = name.ok_or("part without a field name")?;
        if parts.len() == max_parts {
            return Err("too many parts".into());
        }
        parts.push(Part {
            name,
            data: &body[data_start..end],
        });
        at = end + next_delim.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn read(raw: &[u8]) -> Result<Option<Request>, HttpError> {
        read_request(&mut Cursor::new(raw.to_vec()), LIMITS)
    }

    #[test]
    fn reads_a_request_with_a_length() {
        let r = read(b"POST /predict HTTP/1.1\r\nHost: x\r\nContent-Length: 3\r\n\r\nabc")
            .unwrap()
            .unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/predict"));
        assert_eq!(r.body, b"abc");
        assert!(r.keep_alive);
        assert_eq!(r.header("host"), Some("x"));
    }

    #[test]
    fn reads_chunked_bodies_and_two_requests_in_a_row() {
        let raw = b"POST /p HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x=y\r\nde\r\n0\r\n\r\nGET /ping HTTP/1.0\r\n\r\n";
        let mut c = Cursor::new(raw.to_vec());
        let a = read_request(&mut c, LIMITS).unwrap().unwrap();
        assert_eq!(a.body, b"abcde");
        let b = read_request(&mut c, LIMITS).unwrap().unwrap();
        assert_eq!(b.path, "/ping");
        assert!(!b.keep_alive, "HTTP/1.0 closes unless asked");
        assert_eq!(read_request(&mut c, LIMITS).unwrap(), None);
    }

    #[test]
    fn refuses_what_it_should() {
        let small = Limits { head: 64, body: 4 };
        let big = read_request(
            &mut Cursor::new(b"POST / HTTP/1.1\r\nContent-Length: 5\r\n\r\nabcde".to_vec()),
            small,
        );
        assert_eq!(big, Err(HttpError::TooLarge));
        let long_head = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(100));
        assert_eq!(
            read_request(&mut Cursor::new(long_head.into_bytes()), small),
            Err(HttpError::TooLarge)
        );
        let chunks =
            b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nabcde\r\n0\r\n\r\n";
        assert_eq!(
            read_request(&mut Cursor::new(chunks.to_vec()), small),
            Err(HttpError::TooLarge)
        );
        for bad in [
            &b"GET / HTTP/2\r\n\r\n"[..],
            b"GET /\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\na",
            b"POST / HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
            b"POST / HTTP/1.1\r\nTransfer-Encoding: gzip\r\n\r\n",
            b"POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            b"GET / HTTP/1.1\r\nBad Header: x\r\n\r\n",
        ] {
            assert!(
                matches!(read(bad), Err(HttpError::Bad(_))),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
        assert!(matches!(
            read(b"POST / HTTP/1.1\r\nContent-Length: 9\r\n\r\nab"),
            Err(HttpError::Io(_))
        ));
    }

    #[test]
    fn connection_close_is_honoured() {
        let r = read(b"GET /ping HTTP/1.1\r\nConnection: close\r\n\r\n")
            .unwrap()
            .unwrap();
        assert!(!r.keep_alive);
    }

    #[test]
    fn writes_a_response() {
        let mut out = Vec::new();
        write_response(&mut out, 422, "application/json", b"{}", false).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.starts_with("HTTP/1.1 422 Unprocessable Entity\r\n"));
        assert!(s.contains("Content-Length: 2\r\n"));
        assert!(s.ends_with("Connection: close\r\n\r\n{}"));
    }

    #[test]
    fn splits_a_form() {
        let body = b"--XyZ\r\nContent-Disposition: form-data; name=\"entries\"\r\n\r\n{\"a\":1}\r\n--XyZ\r\nContent-Disposition: form-data; name=\"image\"; filename=\"blob\"\r\nContent-Type: application/octet-stream\r\n\r\n\x00\r\n--X\xff\r\n--XyZ--\r\n";
        let parts = multipart("multipart/form-data; boundary=XyZ", body, 8).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].name, "entries");
        assert_eq!(parts[0].data, b"{\"a\":1}");
        assert_eq!(parts[1].name, "image");
        assert_eq!(parts[1].data, b"\x00\r\n--X\xff");
        assert!(multipart("multipart/form-data; boundary=\"XyZ\"", body, 8).is_ok());
        assert!(multipart("multipart/form-data; boundary=XyZ", body, 1).is_err());
        assert!(multipart("application/json", body, 8).is_err());
        assert!(multipart("multipart/form-data; boundary=XyZ", b"--XyZ\r\n", 8).is_err());
        assert!(multipart("multipart/form-data; boundary=XyZ", b"junk", 8).is_err());
    }
}
