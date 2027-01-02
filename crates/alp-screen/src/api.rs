// SPDX-License-Identifier: AGPL-3.0-or-later
//! A small client for alpd's console API, over its Unix socket
//! (`/run/alp/api/console.sock`; `ALP_CONSOLE_TCP` selects loopback TCP for
//! development).
//!
//! alpd answers one request per connection (`Connection: close`) with a
//! `Content-Length`, so a plain blocking HTTP/1.1 exchange over a local TCP
//! socket is enough: no HTTP library, nothing that can reach another host.
//! The screen sends what the web console's browser sends: the console's
//! `Origin`, a JSON body and the console session cookie (the same CSRF rules
//! apply, `crates/alp-core/src/console.rs`).

use serde_json::Value;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::order::Order;

/// The console's own origin; alpd refuses a POST without exactly this.
pub const ORIGIN: &str = "http://127.0.0.1:8411";
const COOKIE: &str = "alp_console";
/// alpd's full API: reachable only by the screen's user and root.
pub const CONSOLE_SOCKET: &str = "/run/alp/api/console.sock";
/// The console's Host header port (alpd checks it on both transports).
const PORT: u16 = 8411;
/// Larger answers are refused (the state is a few tens of KB).
const MAX_ANSWER: usize = 8 * 1024 * 1024;
/// Never wait forever for alpd (same limit as the web console).
const TIMEOUT: Duration = Duration::from_secs(20);
/// For the few calls that do slow work before answering.
pub const SLOW_TIMEOUT: Duration = Duration::from_secs(180);

/// An error from alpd (its `error` object) or from the connection.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    /// alpd's error key, or `api.unreachable` when alpd did not answer.
    pub key: String,
    pub message: String,
    pub status: u16,
    pub retry_after: u64,
    /// Which recovery word is wrong (1-based), for a typo in a code.
    pub index: Option<usize>,
}

impl ApiError {
    pub fn unreachable() -> Self {
        ApiError {
            key: "api.unreachable".into(),
            message: String::new(),
            status: 0,
            retry_after: 0,
            index: None,
        }
    }
}

/// One console session: the cookie alpd set at sign-in, kept in memory only.
pub struct Client {
    target: Target,
    session: Mutex<Option<zeroize::Zeroizing<String>>>,
    /// How often the session was forgotten; read and changed under its lock.
    forgotten: AtomicU64,
    order: Order,
}

/// An answer to "what is the state", and when it was asked for.
pub struct StateRead {
    begun: Instant,
    pub answer: Result<Value, ApiError>,
}

impl StateRead {
    /// Both answered, and `newer` was asked for later: this one need not
    /// be shown.
    pub fn replaced_by(&self, newer: &StateRead) -> bool {
        self.answer.is_ok() && newer.answer.is_ok() && newer.begun >= self.begun
    }
}

/// Where alpd listens.
enum Target {
    Unix(PathBuf),
    Tcp(SocketAddr),
}

/// One connection to alpd, either kind.
enum Conn {
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Conn {
    fn read_within(&self, d: Duration) -> std::io::Result<()> {
        match self {
            Conn::Unix(s) => s.set_read_timeout(Some(d)),
            Conn::Tcp(s) => s.set_read_timeout(Some(d)),
        }
    }

    fn write_within(&self, d: Duration) -> std::io::Result<()> {
        match self {
            Conn::Unix(s) => s.set_write_timeout(Some(d)),
            Conn::Tcp(s) => s.set_write_timeout(Some(d)),
        }
    }

    /// Sends `req` and reads the answer: until the body has the length it
    /// said, alpd closes, or `limit` bytes are there; all of it by `within`
    /// from now.
    fn ask(&mut self, req: &str, limit: usize, within: Duration) -> std::io::Result<Vec<u8>> {
        let end = Instant::now() + within;
        self.write_within(within.min(TIMEOUT))?;
        self.write_all(req.as_bytes())?;
        let mut raw = Vec::new();
        let mut part = [0u8; 16 * 1024];
        // Where the answer ends, once its head was read.
        let mut whole: Option<usize> = None;
        while raw.len() < limit.min(whole.unwrap_or(usize::MAX)) {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            self.read_within(left)?;
            let n = match self.read(&mut part) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            raw.extend_from_slice(&part[..n]);
            if whole.is_none()
                && let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n")
            {
                let len = std::str::from_utf8(&raw[..at]).ok().and_then(body_length);
                whole = Some(len.map_or(usize::MAX, |n| n.saturating_add(at + 4)));
            }
        }
        raw.truncate(limit);
        Ok(raw)
    }
}

/// The body's length as an answer's head gives it.
fn body_length(head: &str) -> Option<usize> {
    head.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
}

impl Read for Conn {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Unix(s) => s.read(b),
            Conn::Tcp(s) => s.read(b),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        match self {
            Conn::Unix(s) => s.write(b),
            Conn::Tcp(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Conn::Unix(s) => s.flush(),
            Conn::Tcp(s) => s.flush(),
        }
    }
}

/// `ALP_CONSOLE_TCP=127.0.0.1:PORT` (development and the mock only): a
/// loopback address, anything else is ignored.
fn tcp_override(v: Option<&str>) -> Option<SocketAddr> {
    let a: SocketAddr = v?.parse().ok()?;
    a.ip().is_loopback().then_some(a)
}

impl Default for Client {
    fn default() -> Self {
        let env = std::env::var("ALP_CONSOLE_TCP").ok();
        match tcp_override(env.as_deref()) {
            Some(a) => Client::with_target(Target::Tcp(a)),
            None => Client::unix(CONSOLE_SOCKET),
        }
    }
}

impl Client {
    /// A client for alpd over loopback TCP (port given for tests).
    pub fn new(port: u16) -> Self {
        Self::with_target(Target::Tcp(SocketAddr::from((Ipv4Addr::LOCALHOST, port))))
    }

    /// A client for alpd's Unix socket at `path`.
    pub fn unix(path: impl Into<PathBuf>) -> Self {
        Self::with_target(Target::Unix(path.into()))
    }

    fn with_target(target: Target) -> Self {
        Client {
            target,
            session: Mutex::new(None),
            forgotten: AtomicU64::new(0),
            order: Order::default(),
        }
    }

    fn connect(&self) -> Result<Conn, ApiError> {
        match &self.target {
            Target::Unix(p) => UnixStream::connect(p).map(Conn::Unix),
            Target::Tcp(a) => TcpStream::connect_timeout(a, TIMEOUT).map(Conn::Tcp),
        }
        .map_err(|_| ApiError::unreachable())
    }

    pub fn get(&self, path: &str) -> Result<Value, ApiError> {
        self.call("GET", path, None)
    }

    /// The whole state, for [`Client::still_true`].
    pub fn state(&self) -> StateRead {
        StateRead {
            begun: Instant::now(),
            answer: self.get("live/state"),
        }
    }

    /// Whether `r` may be shown: nothing was changed, and no newer answer
    /// shown, since it was asked for. Asked when it is shown, not before.
    pub fn still_true(&self, r: &StateRead) -> bool {
        let stale = r
            .answer
            .as_ref()
            .ok()
            .and_then(|w| w["stale_seconds"].as_u64())
            .map_or(Duration::ZERO, |s| Duration::from_secs(s + 1));
        self.order.accept(r.begun, stale, Instant::now())
    }

    /// A GET that may take long (the system log asks many programs).
    pub fn get_slow(&self, path: &str) -> Result<Value, ApiError> {
        self.call_within("GET", path, None, SLOW_TIMEOUT)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, ApiError> {
        self.call("POST", path, Some(body))
    }

    /// A POST that may take long (choosing the password locks the index:
    /// up to about 30 s; a recovery code: one key slot per disk).
    pub fn post_slow(&self, path: &str, body: &Value) -> Result<Value, ApiError> {
        self.call_within("POST", path, Some(body), SLOW_TIMEOUT)
    }

    /// The first `max` bytes of a file alpd serves (`live/media/file`):
    /// its content type and the bytes. Only for the read-only Files view.
    pub fn get_file(
        &self,
        media: &str,
        path: &[String],
        max: usize,
    ) -> Result<(String, Vec<u8>), ApiError> {
        self.get_raw(&Self::file_query(media, path), max, "media.unreadable")
    }

    /// The query of a file on the disk `media`, also for a video's parts
    /// ([`Client::get_part`]).
    pub fn file_query(media: &str, path: &[String]) -> String {
        format!(
            "live/media/file?media={}&path={}",
            percent_encode(media),
            percent_encode(&serde_json::to_string(path).unwrap_or_default())
        )
    }

    /// A picture or the beginning of a text of the archive itself
    /// (`live/files/view`); `key` as `live/files/list` gave it.
    /// `secret`: a file in the open Secret folder.
    pub fn view_file(
        &self,
        key: &Value,
        max: usize,
        secret: bool,
    ) -> Result<(String, Vec<u8>), ApiError> {
        let at = if secret { "secret" } else { "files" };
        let (k, v) = match (key["gallery"].as_str(), &key["at"]) {
            (Some(id), _) => ("gallery", id.to_string()),
            (None, at) => ("at", at.to_string()),
        };
        self.get_raw(
            &format!("live/{at}/view?{k}={}", percent_encode(&v)),
            max,
            "media.unreadable",
        )
    }

    /// A small picture of a file for a grid: of the archive (`key` as for
    /// [`Client::view_file`]) or of the disk `media` (`{path: [names]}`).
    pub fn view_small(
        &self,
        media: Option<&str>,
        key: &Value,
        max: usize,
    ) -> Result<(String, Vec<u8>), ApiError> {
        let q = match (media, key["gallery"].as_str(), &key["at"], &key["path"]) {
            (Some(m), _, _, p) if p.is_array() => format!(
                "live/media/file?media={}&path={}",
                percent_encode(m),
                percent_encode(&p.to_string())
            ),
            (None, Some(id), _, _) => {
                format!("live/files/view?gallery={}", percent_encode(id))
            }
            (None, None, at, _) if at.is_array() => {
                format!("live/files/view?at={}", percent_encode(&at.to_string()))
            }
            _ => return Err(ApiError::unreachable()),
        };
        self.get_raw(&format!("{q}&small=1"), max, "media.unreadable")
    }

    /// The person's own photo behind Home, or the `n`th of their folder.
    pub fn home_photo(&self, n: u64, max: usize) -> Result<(String, Vec<u8>), ApiError> {
        self.get_raw(
            &format!("live/home/background/photo?n={n}"),
            max,
            "media.unreadable",
        )
    }

    /// One face picture for Settings > People (`faces/face`): the photo
    /// service's preview of `asset`, a JPEG. alpd serves only photos named
    /// in the last review.
    pub fn get_face_picture(&self, asset: &str, max: usize) -> Result<Vec<u8>, ApiError> {
        let q = format!("live/faces/face?asset={}", percent_encode(asset));
        self.get_raw(&q, max, "faces.unreadable").map(|(_, b)| b)
    }

    /// The query of `live/files/play` for a video of the archive (`key` as
    /// `live/files/list` gave it), for [`Client::get_part`].
    pub fn play_query(key: &Value) -> Option<String> {
        match (key["gallery"].as_str(), &key["at"]) {
            (Some(id), _) => Some(format!("live/files/play?gallery={}", percent_encode(id))),
            (None, at) if at.is_array() => Some(format!(
                "live/files/play?at={}",
                percent_encode(&at.to_string())
            )),
            _ => None,
        }
    }

    /// What alpd knows of a file of the archive for the information panel
    /// (`live/files/info`).
    pub fn file_facts(&self, key: &Value) -> Result<Value, ApiError> {
        let q = match (key["gallery"].as_str(), &key["at"]) {
            (Some(id), _) => format!("live/files/info?gallery={}", percent_encode(id)),
            (None, at) if at.is_array() => {
                format!("live/files/info?at={}", percent_encode(&at.to_string()))
            }
            _ => return Ok(Value::Null),
        };
        self.get(&q)
    }

    /// Bytes `from` to `from + max - 1` of a file alpd serves in parts
    /// (`q` from [`Client::play_query`]): its content type, the file's
    /// whole size (from `Content-Range`) and the bytes.
    pub fn get_part(&self, q: &str, from: u64, max: usize) -> Result<Part, ApiError> {
        let (kind, total, body) = self.fetch(q, from, max, "media.unreadable")?;
        Ok(Part {
            total: total.unwrap_or(from + body.len() as u64),
            kind,
            body,
        })
    }

    /// A GET whose answer is bytes, not JSON: its content type and the first
    /// `max` bytes. An error answer is read as alpd's JSON error.
    fn get_raw(
        &self,
        q: &str,
        max: usize,
        fallback_key: &str,
    ) -> Result<(String, Vec<u8>), ApiError> {
        self.fetch(q, 0, max, fallback_key).map(|(k, _, b)| (k, b))
    }

    /// [`Client::get_raw`] from byte `from` on; also the whole size of the
    /// file when alpd says it.
    fn fetch(
        &self,
        q: &str,
        from: u64,
        max: usize,
        fallback_key: &str,
    ) -> Result<(String, Option<u64>, Vec<u8>), ApiError> {
        let cookie = self
            .session
            .lock()
            .ok()
            .and_then(|s| s.as_ref().map(|c| c.to_string()));
        let mut req = request("GET", q, None, cookie.as_deref());
        req.truncate(req.len() - 2);
        req += &format!(
            "Range: bytes={from}-{}\r\n\r\n",
            from.saturating_add(max as u64).saturating_sub(1)
        );
        let raw = self
            .connect()?
            .ask(&req, max.saturating_add(16 * 1024), SLOW_TIMEOUT)
            .map_err(|_| ApiError::unreachable())?;
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(ApiError::unreachable)?;
        let head = std::str::from_utf8(&raw[..split]).map_err(|_| ApiError::unreachable())?;
        let status: u16 = head
            .lines()
            .next()
            .and_then(|l| l.split(' ').nth(1))
            .and_then(|c| c.parse().ok())
            .ok_or_else(ApiError::unreachable)?;
        let field = |name: &str| {
            head.lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.trim().to_string())
        };
        let kind = field("content-type").unwrap_or_default();
        // "bytes 0-99/1000"
        let total = field("content-range")
            .and_then(|r| r.rsplit_once('/').and_then(|(_, n)| n.parse().ok()));
        let mut body = raw[split + 4..].to_vec();
        body.truncate(max);
        if (200..300).contains(&status) {
            // Cut off on the way: half a picture is no picture.
            if body_length(head).is_some_and(|n| body.len() < n.min(max)) {
                return Err(ApiError::unreachable());
            }
            return Ok((kind, total, body));
        }
        let e: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        Err(ApiError {
            key: e["error"]["key"]
                .as_str()
                .unwrap_or(fallback_key)
                .to_string(),
            message: e["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            status,
            retry_after: 0,
            index: None,
        })
    }

    /// The session cookie's value, for the gallery view (alpd's gallery
    /// gate checks the same cookie; nginx never passes it to the photo
    /// service).
    pub fn session(&self) -> Option<zeroize::Zeroizing<String>> {
        self.session.lock().ok().and_then(|s| s.clone())
    }

    /// Forgets the session (after locking, or when alpd says it is locked).
    pub fn forget(&self) {
        if let Ok(mut s) = self.session.lock() {
            self.forgotten.fetch_add(1, Ordering::Relaxed);
            *s = None;
        }
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, ApiError> {
        self.call_within(method, path, body, TIMEOUT)
    }

    fn call_within(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
    ) -> Result<Value, ApiError> {
        let (cookie, forgotten) = match self.session.lock() {
            Ok(s) => (
                s.as_ref().map(|c| c.to_string()),
                self.forgotten.load(Ordering::Relaxed),
            ),
            Err(_) => return Err(ApiError::unreachable()),
        };
        let req = request(method, path, body, cookie.as_deref());
        let raw = self
            .connect()?
            .ask(&req, MAX_ANSWER + 1, timeout)
            .map_err(|_| ApiError::unreachable())?;
        if raw.len() > MAX_ANSWER {
            return Err(ApiError::unreachable());
        }
        let answer = parse(&raw).ok_or_else(ApiError::unreachable)?;
        if let Some(c) = answer.session
            && let Ok(mut s) = self.session.lock()
            // Locked while the answer was on its way: it stays locked.
            && self.forgotten.load(Ordering::Relaxed) == forgotten
        {
            *s = Some(zeroize::Zeroizing::new(c));
        }
        // Also after a refusal: a state from before it would draw the page
        // anew, and the line that says why would be gone.
        if method != "GET" {
            self.order.changed(Instant::now());
        }
        if (200..300).contains(&answer.status) {
            return Ok(answer.body);
        }
        let e = &answer.body["error"];
        let err = ApiError {
            key: e["key"].as_str().unwrap_or("internal").to_string(),
            message: e["message"].as_str().unwrap_or_default().to_string(),
            status: answer.status,
            retry_after: e["retry_after_seconds"].as_u64().unwrap_or(0),
            index: e["index"].as_u64().map(|i| i as usize),
        };
        // Only the session this call was made with: a late answer must not
        // end a newer sign-in.
        if err.key == "console.locked"
            && let Ok(mut s) = self.session.lock()
            && s.as_ref().map(|c| c.as_str()) == cookie.as_deref()
        {
            *s = None;
        }
        Err(err)
    }
}

/// One part of a file (`get_part`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub kind: String,
    /// The whole file's size.
    pub total: u64,
    pub body: Vec<u8>,
}

/// Escapes everything except letters, digits and `-._~` (a query value).
pub fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

/// The request text. `path` is below `/api/v1/` and comes from this crate's
/// own code, never from typed input.
fn request(method: &str, path: &str, body: Option<&Value>, cookie: Option<&str>) -> String {
    let mut r = format!(
        "{method} /api/v1/{path} HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nConnection: close\r\n"
    );
    if let Some(c) = cookie {
        r += &format!("Cookie: {COOKIE}={c}\r\n");
    }
    match body {
        Some(b) => {
            let text = b.to_string();
            r += &format!(
                "Origin: {ORIGIN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}",
                text.len()
            );
        }
        None => r += "\r\n",
    }
    r
}

struct Answer {
    status: u16,
    session: Option<String>,
    body: Value,
}

fn parse(raw: &[u8]) -> Option<Answer> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let rest = &raw[split + 4..];
    let mut lines = head.split("\r\n");
    let status = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let mut len = None;
    let mut session = None;
    for l in lines {
        let (k, v) = l.split_once(':')?;
        let v = v.trim();
        if k.eq_ignore_ascii_case("content-length") {
            len = v.parse::<usize>().ok();
        } else if k.eq_ignore_ascii_case("set-cookie") {
            let first = v.split(';').next().unwrap_or_default();
            if let Some(c) = first.strip_prefix(&format!("{COOKIE}=")) {
                session = Some(c.to_string());
            }
        }
    }
    // Fewer bytes than it said: cut off on the way.
    let body = rest.get(..len.unwrap_or(rest.len()))?;
    let body = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body).ok()?
    };
    Some(Answer {
        status,
        session,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::net::TcpListener;

    #[test]
    fn escapes_a_query_value() {
        assert_eq!(percent_encode("a b"), "a%20b");
        assert_eq!(percent_encode("[\"x\"]"), "%5B%22x%22%5D");
        assert_eq!(percent_encode("AZ-az_09.~"), "AZ-az_09.~");
    }

    #[test]
    fn post_carries_origin_json_and_cookie() {
        let r = request("POST", "live/console/lock", Some(&json!({})), Some("abc"));
        assert!(r.starts_with("POST /api/v1/live/console/lock HTTP/1.1\r\n"));
        assert!(r.contains("\r\nOrigin: http://127.0.0.1:8411\r\n"));
        assert!(r.contains("\r\nContent-Type: application/json\r\n"));
        assert!(r.contains("\r\nCookie: alp_console=abc\r\n"));
        assert!(r.ends_with("\r\n\r\n{}"));
    }

    #[test]
    fn get_has_no_body_and_no_origin() {
        let r = request("GET", "live/state", None, None);
        assert!(!r.contains("Origin"));
        assert!(r.ends_with("Connection: close\r\n\r\n"));
    }

    #[test]
    fn parses_status_cookie_and_error() {
        let a = parse(b"HTTP/1.1 200 OK\r\nSet-Cookie: alp_console=xyz; Path=/api/; HttpOnly\r\nContent-Length: 2\r\n\r\n{}").unwrap();
        assert_eq!(a.status, 200);
        assert_eq!(a.session.as_deref(), Some("xyz"));
        let b = parse(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 47\r\n\r\n{\"error\":{\"key\":\"console.locked\",\"message\":\"\"}}").unwrap();
        assert_eq!(b.status, 403);
        assert_eq!(b.body["error"]["key"], "console.locked");
        assert!(parse(b"garbage").is_none());
    }

    #[test]
    fn keeps_the_session_and_forgets_it_when_locked() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let answers = [
                "HTTP/1.1 200 OK\r\nSet-Cookie: alp_console=s1; Path=/api/\r\nContent-Length: 2\r\n\r\n{}",
                "HTTP/1.1 403 Forbidden\r\nContent-Length: 47\r\n\r\n{\"error\":{\"key\":\"console.locked\",\"message\":\"\"}}",
            ];
            let mut seen = Vec::new();
            for a in answers {
                let (mut s, _) = l.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                seen.push(String::from_utf8_lossy(&buf[..n]).to_string());
                s.write_all(a.as_bytes()).unwrap();
            }
            seen
        });
        let c = Client::new(port);
        c.post("live/console/signin", &json!({"password": "x"}))
            .unwrap();
        let e = c.get("live/wifi/networks").unwrap_err();
        assert_eq!(e.key, "console.locked");
        assert!(c.session.lock().unwrap().is_none());
        let seen = server.join().unwrap();
        assert!(seen[1].contains("Cookie: alp_console=s1"));
    }

    #[test]
    fn an_answer_from_before_the_lock_does_not_sign_in_again() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let c = std::sync::Arc::new(Client::new(l.local_addr().unwrap().port()));
        let asking = {
            let c = c.clone();
            std::thread::spawn(move || c.get("live/state"))
        };
        let (mut s, _) = l.accept().unwrap();
        let _ = s.read(&mut [0u8; 4096]).unwrap();
        c.forget();
        s.write_all(b"HTTP/1.1 200 OK\r\nSet-Cookie: alp_console=old; Path=/api/\r\nContent-Length: 2\r\n\r\n{}")
            .unwrap();
        drop(s);
        asking.join().unwrap().unwrap();
        assert!(c.session().is_none());
    }

    /// Asked for before a POST and answered after it: not shown.
    #[test]
    fn a_state_from_before_a_change_is_not_true_any_more() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let ok = |s: &mut TcpStream| {
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                    .unwrap();
            };
            let mut buf = [0u8; 4096];
            // The first question waits; the change is answered meanwhile.
            let (mut slow, _) = l.accept().unwrap();
            let _ = slow.read(&mut buf).unwrap();
            let (mut post, _) = l.accept().unwrap();
            let _ = post.read(&mut buf).unwrap();
            ok(&mut post);
            drop(post);
            std::thread::sleep(Duration::from_millis(50));
            ok(&mut slow);
            drop(slow);
            let (mut next, _) = l.accept().unwrap();
            let _ = next.read(&mut buf).unwrap();
            ok(&mut next);
        });
        let c = std::sync::Arc::new(Client::new(port));
        let old = {
            let c = c.clone();
            std::thread::spawn(move || c.state())
        };
        std::thread::sleep(Duration::from_millis(100));
        c.post("live/disks/format", &json!({})).unwrap();
        let old = old.join().unwrap();
        assert!(old.answer.is_ok());
        assert!(!c.still_true(&old));
        let new = c.state();
        assert!(c.still_true(&new));
        assert!(!c.still_true(&old));
        server.join().unwrap();
    }

    #[test]
    fn talks_over_a_unix_socket() {
        let dir = std::env::temp_dir().join(format!("alp-screen-sock-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("console.sock");
        let _ = std::fs::remove_file(&path);
        let l = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok\":true}")
                .unwrap();
            String::from_utf8_lossy(&buf[..n]).to_string()
        });
        let v = Client::unix(&path).get("live/state").unwrap();
        assert_eq!(v["ok"], true);
        assert!(server.join().unwrap().contains("Host: 127.0.0.1:8411"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            Client::unix(&path).get("live/state").unwrap_err().key,
            "api.unreachable"
        );
    }

    #[test]
    fn tcp_override_is_loopback_only() {
        assert!(tcp_override(Some("127.0.0.1:9000")).is_some());
        assert!(tcp_override(Some("[::1]:9000")).is_some());
        assert!(tcp_override(Some("10.0.0.5:8411")).is_none());
        assert!(tcp_override(Some("0.0.0.0:8411")).is_none());
        assert!(tcp_override(Some("junk")).is_none());
        assert!(tcp_override(None).is_none());
    }

    #[test]
    fn no_alpd_is_unreachable() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        assert_eq!(
            Client::new(port).get("live/state").unwrap_err().key,
            "api.unreachable"
        );
    }

    #[test]
    fn sweep_api_untested() {
        // percent_encode: empty string
        let empty = percent_encode("");
        assert_eq!(empty, "", "percent_encode on empty string");

        // percent_encode: non‑ASCII character
        let non_ascii = percent_encode("é");
        assert_eq!(non_ascii, "%C3%A9", "percent_encode on non‑ASCII");

        // request: POST with body but no cookie
        let body_val = serde_json::json!({"a": 1});
        let body_text = body_val.to_string(); // {"a":1}
        let body_len = body_text.len(); // 7
        let post_no_cookie = request("POST", "test", Some(&body_val), None);
        let expected_post_no_cookie = format!(
            "POST /api/v1/test HTTP/1.1\r\nHost: 127.0.0.1:8411\r\nConnection: close\r\nOrigin: http://127.0.0.1:8411\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body_len, body_text
        );
        assert_eq!(
            post_no_cookie, expected_post_no_cookie,
            "POST request without cookie"
        );

        // request: GET with cookie
        let get_with_cookie = request("GET", "foo", None, Some("xyz"));
        let expected_get_with_cookie = "GET /api/v1/foo HTTP/1.1\r\nHost: 127.0.0.1:8411\r\nConnection: close\r\nCookie: alp_console=xyz\r\n\r\n";
        assert_eq!(
            get_with_cookie, expected_get_with_cookie,
            "GET request with cookie"
        );

        // request: GET without cookie
        let get_no_cookie = request("GET", "bar", None, None);
        let expected_get_no_cookie =
            "GET /api/v1/bar HTTP/1.1\r\nHost: 127.0.0.1:8411\r\nConnection: close\r\n\r\n";
        assert_eq!(
            get_no_cookie, expected_get_no_cookie,
            "GET request without cookie"
        );

        // parse: empty input
        assert!(parse(b"").is_none(), "parse empty input");

        // parse: header with no body and Content-Length: 0
        let raw_no_body = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        let Answer {
            status,
            session,
            body,
        } = parse(raw_no_body).expect("parse non‑empty");
        assert_eq!(status, 200, "parse status");
        assert!(session.is_none(), "parse session none");
        assert!(body.is_null(), "parse body null");

        // parse: header with body but no Content-Length
        let raw_body = b"HTTP/1.1 200 OK\r\n\r\n{\"ok\":true}";
        let Answer {
            status,
            session,
            body,
        } = parse(raw_body).expect("parse body");
        assert_eq!(status, 200, "parse body status");
        assert!(session.is_none(), "parse body session");
        assert_eq!(body["ok"].as_bool(), Some(true), "parse body content");

        // parse: header with Set-Cookie
        let raw_session =
            b"HTTP/1.1 200 OK\r\nSet-Cookie: alp_console=abc123; Path=/; HttpOnly\r\n\r\n{}";
        let Answer {
            status,
            session,
            body,
        } = parse(raw_session).expect("parse session");
        assert_eq!(status, 200, "parse session status");
        assert_eq!(session, Some("abc123".to_string()), "parse session cookie");
        assert!(
            body.as_object().map(|o| o.is_empty()).unwrap_or(false),
            "parse session body empty"
        );

        // parse: a body shorter than its length, also an empty one
        for cut in ["", "{\"a\""] {
            let raw = format!("HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\n{cut}");
            assert!(parse(raw.as_bytes()).is_none(), "parse cut-off body");
        }

        // parse: more bytes than the length: what is inside it counts
        let raw_clen = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{\"a\":1}";
        assert!(parse(raw_clen).is_none(), "parse content‑length truncation");

        // parse: header with Content-Length 0 but body present
        let raw_clen_zero = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n{\"a\":1}";
        let Answer {
            status,
            session,
            body,
        } = parse(raw_clen_zero).expect("parse clen zero");
        assert_eq!(status, 200, "parse clen zero status");
        assert!(session.is_none(), "parse clen zero session");
        assert!(body.is_null(), "parse clen zero body");

        // parse: malformed header (no double CRLF)
        assert!(
            parse(b"HTTP/1.1 200 OK\r\nContent-Type: application/json").is_none(),
            "parse malformed header"
        );

        // parse: status line missing code
        assert!(
            parse(b"HTTP/1.1 OK\r\n\r\n").is_none(),
            "parse missing status code"
        );
    }
}
