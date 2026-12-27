// SPDX-License-Identifier: AGPL-3.0-or-later
//! The console listener (`docs/contracts/api-access.md`): plain HTTP/1.1 on
//! Unix sockets whose file permissions are the access control: the console
//! socket for the computer's own screen (full API and the static UI), the
//! phone socket for nginx (a few routes, [`phone_allows`]). Loopback TCP
//! is an opt-in for development (`ALP_CONSOLE_TCP`, see `sockets.rs`).
//! Hands `/api/` requests to a handler.
//!
//! std only: one thread per connection, one request per connection
//! (`Connection: close`). Rules enforced here for every request: the Host
//! header (DNS rebinding), `Sec-Fetch-Site` for the API, and for
//! state-changing requests the Origin and JSON Content-Type (CSRF).

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use zeroize::{Zeroize, Zeroizing};

pub const ORIGIN: &str = "http://127.0.0.1:8411";
const HOSTS: [&str; 2] = ["127.0.0.1:8411", "localhost:8411"];
const MAX_HEAD: usize = 16 << 10;
/// Bytes read at once.
const CHUNK: usize = 4096;
/// Room for a selection of files with 3000 left out (`alp_live::pick`), at
/// up to 40 bytes each: at 64 KiB such a one was refused.
pub const MAX_BODY: usize = 160 << 10;
/// `frame-src`: only the gallery proxy (nginx on 8412, `immich.gallery_url`)
/// and the Terminal (ttyd, feature `terminal`) on loopback, shown under
/// the console's own top bar in the kiosk. Never the photo service's own
/// port: that would pass by the delete guard.
const CSP: &str = "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; frame-src http://127.0.0.1:8412 http://127.0.0.1:8413";

#[derive(Default)]
pub struct Request {
    pub method: String,
    /// Path without the query string.
    pub path: String,
    pub query: String,
    /// Lower-case names.
    pub headers: Vec<(String, String)>,
    /// Can hold a typed password: wiped when the request ends.
    pub body: Zeroizing<Vec<u8>>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// The body as a JSON object.
    pub fn json(&self) -> Option<Body> {
        serde_json::from_slice(&self.body)
            .ok()
            .map(Body)
            .filter(|b| b.is_object())
    }
}

/// A request's JSON. It can hold a typed password, so every text in it is
/// wiped when it goes, and it is never printed.
pub struct Body(Value);

impl std::fmt::Debug for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Body(<not shown>)")
    }
}

impl std::ops::Deref for Body {
    type Target = Value;
    fn deref(&self) -> &Value {
        &self.0
    }
}

impl std::ops::DerefMut for Body {
    fn deref_mut(&mut self) -> &mut Value {
        &mut self.0
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

fn wipe(v: &mut Value) {
    match v {
        Value::String(s) => s.zeroize(),
        Value::Array(a) => a.iter_mut().for_each(wipe),
        Value::Object(o) => o.values_mut().for_each(wipe),
        _ => {}
    }
}

pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json(status: u16, v: &serde_json::Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            headers: vec![],
            body: v.to_string().into_bytes(),
        }
    }

    /// Error body of docs/plans/live-alpha-api.md.
    pub fn error(status: u16, key: &str, message: &str) -> Self {
        Self::json(
            status,
            &serde_json::json!({"error": {"key": key, "message": message, "code": null}}),
        )
    }
}

/// Never what it says: passwords come in the body, the session in a header
/// (ADR 0062). Neither the query, which may hold what a person searched.
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Request({} {}, {} bytes)",
            self.method,
            self.path,
            self.body.len()
        )
    }
}

/// Never what it says: recovery words, a phone's password and the session
/// go out in one (ADR 0062).
impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Response({}, {} bytes)", self.status, self.body.len())
    }
}

/// Which listener a request came in on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// The screen's socket: the whole API.
    Console,
    /// The development TCP port: the same, but for the Secret folder. Any
    /// program on this computer can connect to it ([`on_tcp`]).
    Tcp,
    /// nginx's socket: only [`phone_allows`] routes.
    Phone,
}

const PREFIX: &str = "/api/v1/live/";

thread_local! {
    static ON_TCP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Did the request that this thread answers come over TCP? A connection has
/// a thread of its own. The Secret folder is for the screen's socket only
/// (ADR 0057).
pub fn on_tcp() -> bool {
    ON_TCP.get()
}

/// `f` as if its request came over TCP.
#[cfg(test)]
pub(crate) fn as_tcp<T>(f: impl FnOnce() -> T) -> T {
    ON_TCP.set(true);
    let r = f();
    ON_TCP.set(false);
    r
}

/// The only routes the phone socket serves: the two pairing calls, a phone's
/// sign-in (ADR 0073), word of an upload (ADR 0077), the gallery gate and the gallery's Delete (to the
/// trash, never for good). Exact paths; anything else (a query string is
/// already cut off, a trailing slash or a different case is a different path)
/// is `false`.
pub fn phone_allows(path: &str) -> bool {
    path.strip_prefix(PREFIX).is_some_and(|r| {
        matches!(
            r,
            "pair/v1/request"
                | "pair/v1/status"
                | "phone/login"
                | "phone/sent"
                | "gallery/gate"
                | "gallery/search"
                | "gallery/trash"
        )
    })
}

/// Questions answered at the same time on one socket. The screen asks a few,
/// the gallery's page asks for many small pictures at once.
const MOST_OPEN: usize = 200;
const ACCEPT_PAUSE: Duration = Duration::from_millis(200);
const READ_WITHIN: Duration = Duration::from_secs(10);
const WRITE_WITHIN: Duration = Duration::from_secs(30);
/// The whole question must be here by then: one that comes a byte at a time
/// passes [`READ_WITHIN`] for ever and keeps a place (audit K001-04).
const ASKED_WITHIN: Duration = Duration::from_secs(30);

/// Reads until a moment, whatever still comes.
struct Until<R>(R, Instant);

impl<R: Read> Read for Until<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if Instant::now() >= self.1 {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.0.read(buf)
    }
}

pub type Handler = dyn Fn(&Request) -> Response + Send + Sync;

pub struct Server {
    pub ui_dir: PathBuf,
    pub api: Box<Handler>,
}

impl Server {
    /// Accept connections forever on the development TCP port.
    pub fn run(self: Arc<Self>, listener: TcpListener) -> ! {
        self.accept(
            || listener.accept().map(|(s, _)| s),
            |s: &TcpStream| {
                let _ = s.set_read_timeout(Some(READ_WITHIN));
                let _ = s.set_write_timeout(Some(WRITE_WITHIN));
            },
            Surface::Tcp,
        )
    }

    /// Accept connections forever on a Unix socket.
    pub fn run_unix(self: Arc<Self>, listener: UnixListener, surface: Surface) -> ! {
        self.accept(
            || listener.accept().map(|(s, _)| s),
            |s: &UnixStream| {
                let _ = s.set_read_timeout(Some(READ_WITHIN));
                let _ = s.set_write_timeout(Some(WRITE_WITHIN));
            },
            surface,
        )
    }

    /// One thread for each connection, at most [`MOST_OPEN`] on one socket:
    /// questions that hang must not take the ones that would be answered
    /// with them (review 2026-12-25, R3).
    fn accept<S: Read + Write + Send + 'static>(
        self: Arc<Self>,
        next: impl Fn() -> std::io::Result<S>,
        limits: impl Fn(&S),
        surface: Surface,
    ) -> ! {
        let open = Arc::new(());
        let mut told: Option<Instant> = None;
        // Said at most once a minute: the log is not to grow by it.
        let mut say = |what: &str| {
            if told.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                eprintln!("alpd: {surface:?}: {what}");
                told = Some(Instant::now());
            }
        };
        loop {
            let mut s = match next() {
                Ok(s) => s,
                Err(e) => {
                    // No file handle left, for one: at once again would
                    // only keep a whole processor core busy.
                    say(&format!("no connection taken: {e}"));
                    std::thread::sleep(ACCEPT_PAUSE);
                    continue;
                }
            };
            limits(&s);
            if Arc::strong_count(&open) > MOST_OPEN {
                say("too many open questions; new ones are refused");
                let _ = write_response(
                    &mut s,
                    &Response::error(503, "request.busy", "Too busy. Please try again."),
                );
                continue;
            }
            let (me, held) = (Arc::clone(&self), Arc::clone(&open));
            let r = std::thread::Builder::new().spawn(move || {
                let _held = held;
                me.connection(s, surface);
            });
            if let Err(e) = r {
                say(&format!("no thread for a question: {e}"));
                std::thread::sleep(ACCEPT_PAUSE);
            }
        }
    }

    fn connection(&self, mut s: impl Read + Write, surface: Surface) {
        let asked = read_request(&mut Until(&mut s, Instant::now() + ASKED_WITHIN));
        let (resp, head) = match asked {
            Ok(req) => (self.handle_on(&req, surface), req.method == "HEAD"),
            Err(r) => (r, false),
        };
        let _ = write_answer(&mut s, &resp, head);
    }

    /// A request on the console surface.
    pub fn handle(&self, req: &Request) -> Response {
        self.handle_on(req, Surface::Console)
    }

    /// Everything after reading: the surface's allowlist, the browser
    /// checks (still enforced for the web console in development, no longer
    /// the security boundary), then the API or a file.
    pub fn handle_on(&self, req: &Request, surface: Surface) -> Response {
        // The phone socket answers 404 before anything else looks at the
        // request, so no handler, file or check is reachable from it.
        ON_TCP.set(surface == Surface::Tcp);
        if surface == Surface::Phone && !phone_allows(&req.path) {
            return Response::error(404, "request.not_found", "Not found.");
        }
        if !req.header("host").is_some_and(|h| HOSTS.contains(&h)) {
            return Response::error(421, "request.forbidden", "Wrong host.");
        }
        let changes = !matches!(req.method.as_str(), "GET" | "HEAD");
        if req.path.starts_with("/api/") {
            // The Immich gallery framed in the console (127.0.0.1:2283) is
            // the same site: the browser would send the console's cookie
            // with its requests, also GETs (archive/candidates mounts disks).
            // A phone pairing through nginx (ADR 0017) uses no cookie: its
            // single-use token is the credential, so CSRF does not apply.
            let phone = matches!(
                req.path.as_str(),
                "/api/v1/live/pair/v1/request" | "/api/v1/live/pair/v1/status"
            );
            if !phone && (!fetch_site_ok(req) || changes && !csrf_ok(req)) {
                return Response::error(
                    403,
                    "request.forbidden",
                    "This request is only allowed from the ALPArchive screen.",
                );
            }
            return (self.api)(req);
        }
        if changes {
            return Response::error(405, "request.method", "Not allowed here.");
        }
        self.file(&req.path)
    }

    fn file(&self, path: &str) -> Response {
        if path == "/" {
            let mut r = Response::error(302, "request.redirect", "/live/");
            r.headers.push(("Location", "/live/".into()));
            return r;
        }
        let not_found = || Response::error(404, "request.not_found", "Not found.");
        let Some(rel) = safe_relative(path) else {
            return not_found();
        };
        let mut p = self.ui_dir.join(rel);
        if path.ends_with('/') {
            p = p.join("index.html");
        }
        // Symlinks out of the UI folder are refused.
        let (Ok(root), Ok(real)) = (self.ui_dir.canonicalize(), p.canonicalize()) else {
            return not_found();
        };
        if !real.starts_with(&root) || !real.is_file() {
            return not_found();
        }
        match fs::read(&real) {
            Ok(body) => Response {
                status: 200,
                content_type: content_type(&real),
                headers: vec![("Content-Security-Policy", CSP.into())],
                body,
            },
            Err(_) => not_found(),
        }
    }
}

/// `Origin` exactly the console's, and a JSON body.
fn csrf_ok(req: &Request) -> bool {
    let json = req
        .header("content-type")
        .and_then(|c| c.split(';').next())
        .is_some_and(|c| c.trim().eq_ignore_ascii_case("application/json"));
    req.header("origin") == Some(ORIGIN) && json
}

/// `Sec-Fetch-Site`, when the browser sends it: only the console's own
/// pages (or the address typed in the kiosk) may call the API.
fn fetch_site_ok(req: &Request) -> bool {
    req.header("sec-fetch-site")
        .is_none_or(|v| v == "same-origin" || v == "none")
}

/// A URL path as a relative file path, or `None` if it could leave the UI
/// folder or is unusual (encoded characters, backslashes, dot segments).
fn safe_relative(path: &str) -> Option<PathBuf> {
    let rel = path.strip_prefix('/')?;
    if rel.contains(['%', '\\', '\0']) {
        return None;
    }
    let mut out = PathBuf::new();
    for seg in rel.split('/') {
        match seg {
            "" => {}
            "." | ".." => return None,
            s if s.starts_with('.') => return None,
            s => out.push(s),
        }
    }
    Some(out)
}

fn content_type(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn read_request(s: &mut impl Read) -> Result<Request, Response> {
    let bad = |m: &str| Response::error(400, "request.bad", m);
    // A body can hold a typed password. Every buffer it passes through is
    // wiped, and none grows: a buffer that grows leaves a copy behind.
    let mut buf = Zeroizing::new(Vec::with_capacity(MAX_HEAD + 2 * CHUNK));
    let mut chunk = Zeroizing::new([0u8; CHUNK]);
    let mut looked = 0;
    let head_end = loop {
        // From where the last look ended, less a part of the mark.
        let from = usize::saturating_sub(looked, 3);
        let end = buf[from..].windows(4).position(|w| w == b"\r\n\r\n");
        looked = buf.len();
        if let Some(i) = end.map(|i| from + i).filter(|i| *i <= MAX_HEAD) {
            break i;
        }
        if end.is_some() || buf.len() > MAX_HEAD {
            return Err(Response::error(
                431,
                "request.too_large",
                "Request too large.",
            ));
        }
        let n = s
            .read(&mut chunk[..])
            .map_err(|_| bad("Request not complete."))?;
        if n == 0 {
            return Err(bad("Request not complete."));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = std::str::from_utf8(&buf[..head_end]).map_err(|_| bad("Bad request."))?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = match (first.next(), first.next(), first.next()) {
        (Some(m), Some(t), Some(v)) if v.starts_with("HTTP/1.") => (m, t),
        _ => return Err(bad("Bad request line.")),
    };
    let mut headers = Vec::new();
    for l in lines {
        let (k, v) = l.split_once(':').ok_or_else(|| bad("Bad header."))?;
        headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut req = Request {
        method: method.to_string(),
        path: path.to_string(),
        query: query.to_string(),
        headers,
        body: Zeroizing::default(),
    };
    if req.header("transfer-encoding").is_some() {
        return Err(Response::error(
            411,
            "request.bad",
            "Send a Content-Length.",
        ));
    }
    let len = match req.header("content-length") {
        None => 0,
        Some(v) => v.parse::<usize>().map_err(|_| bad("Bad Content-Length."))?,
    };
    if len > MAX_BODY {
        return Err(Response::error(
            413,
            "request.too_large",
            "Request too large.",
        ));
    }
    let first = &buf[head_end + 4..];
    let mut body = Zeroizing::new(Vec::with_capacity(len.max(first.len()) + CHUNK));
    body.extend_from_slice(first);
    while body.len() < len {
        let n = s
            .read(&mut chunk[..])
            .map_err(|_| bad("Request not complete."))?;
        if n == 0 {
            return Err(bad("Request not complete."));
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    req.body = body;
    Ok(req)
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        206 => "Partial Content",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        416 => "Range Not Satisfiable",
        421 => "Misdirected Request",
        422 => "Unprocessable Content",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn write_response(s: &mut impl Write, r: &Response) -> std::io::Result<()> {
    write_answer(s, r, false)
}

/// `head`: the question was HEAD, whose answer has no body.
fn write_answer(s: &mut impl Write, r: &Response, head_only: bool) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n",
        r.status,
        reason(r.status),
        r.content_type,
        r.body.len()
    );
    for (k, v) in &r.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes())?;
    if !head_only {
        s.write_all(&r.body)?;
    }
    s.flush()
}

#[cfg(test)]
mod tests {
    /// Audit K001-04: bytes that trickle in do not keep a place for ever.
    #[test]
    fn a_question_that_trickles_in_ends() {
        let mut late = Until(std::io::repeat(b'a'), Instant::now());
        assert_eq!(
            late.read(&mut [0; 4]).unwrap_err().kind(),
            std::io::ErrorKind::TimedOut
        );
        let mut early = Until(&b"abc"[..], Instant::now() + ASKED_WITHIN);
        assert_eq!(early.read(&mut [0; 4]).unwrap(), 3);
    }

    #[test]
    fn a_requests_json_is_never_printed_and_can_be_wiped() {
        let r = Request {
            body: br#"{"password": "right password", "a": ["x", {"b": "y"}], "n": 1}"#
                .to_vec()
                .into(),
            ..Request::default()
        };
        let mut b = r.json().unwrap();
        assert_eq!(b["password"], "right password");
        assert!(!format!("{b:?}").contains("right"));
        wipe(&mut b);
        assert_eq!(
            *b,
            serde_json::json!({"password": "", "a": ["", {"b": ""}], "n": 1})
        );
        let not = |b: &[u8]| {
            Request {
                body: b.to_vec().into(),
                ..Request::default()
            }
            .json()
            .is_none()
        };
        assert!(not(b"") && not(b"[]") && not(b"{"));
    }

    use super::*;

    /// Review 2026-12-25, R3: questions that hang take only so many
    /// threads; the next one is told so at once, and when they end it goes
    /// on as before.
    #[test]
    fn hanging_questions_are_counted_and_the_rest_refused() {
        let at = std::env::temp_dir().join(format!("alpd-most-{}", std::process::id()));
        let _ = fs::remove_file(&at);
        let listener = UnixListener::bind(&at).unwrap();
        let (go, may_go) = std::sync::mpsc::channel::<()>();
        let may_go = std::sync::Mutex::new(may_go);
        let s = Arc::new(Server {
            ui_dir: PathBuf::new(),
            api: Box::new(move |r: &Request| {
                if r.path.ends_with("/hang") {
                    let _ = may_go.lock().unwrap().recv();
                }
                Response::json(200, &serde_json::json!({}))
            }),
        });
        std::thread::spawn(move || s.run_unix(listener, Surface::Console));
        let ask = |path: &str| {
            let mut c = UnixStream::connect(&at).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let _ = write!(
                c,
                "GET /api/v1/{path} HTTP/1.1\r\nHost: 127.0.0.1:8411\r\n\r\n"
            );
            c
        };
        let status = |mut c: UnixStream| {
            let mut t = String::new();
            let _ = c.read_to_string(&mut t);
            t.split(' ').nth(1).unwrap_or_default().to_string()
        };
        let hanging: Vec<_> = (0..MOST_OPEN).map(|_| ask("hang")).collect();
        assert_eq!(status(ask("ok")), "503");
        drop(go);
        for c in hanging {
            assert_eq!(status(c), "200");
        }
        // The last threads may still be ending.
        let mut last = String::new();
        for _ in 0..50 {
            last = status(ask("ok"));
            if last == "200" {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(last, "200");
        let _ = fs::remove_file(&at);
    }

    /// No file handle left: the same error again at once, for as long as it
    /// lasts (7.7 million times in a second, review 2026-12-25).
    #[test]
    fn an_error_while_taking_connections_is_not_tried_without_a_pause() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let n = Arc::new(AtomicU32::new(0));
        let n2 = Arc::clone(&n);
        let s = Arc::new(server(Path::new("/nonexistent")));
        std::thread::spawn(move || {
            s.accept(
                || -> std::io::Result<UnixStream> {
                    n2.fetch_add(1, Ordering::SeqCst);
                    Err(std::io::Error::from_raw_os_error(24))
                },
                |_| (),
                Surface::Phone,
            )
        });
        std::thread::sleep(ACCEPT_PAUSE * 3);
        let n = n.load(Ordering::SeqCst);
        assert!((1..10).contains(&n), "{n}");
    }

    fn server(dir: &Path) -> Server {
        Server {
            ui_dir: dir.to_path_buf(),
            api: Box::new(|r: &Request| {
                Response::json(
                    200,
                    &serde_json::json!({"path": r.path, "len": r.body.len()}),
                )
            }),
        }
    }

    fn ui() -> PathBuf {
        let d = std::env::temp_dir().join(format!("alpd-ui-{}", std::process::id()));
        let _ = fs::create_dir_all(d.join("live"));
        fs::write(d.join("live/index.html"), "<p>hi</p>").unwrap();
        fs::write(d.join("live/app.js"), "x").unwrap();
        fs::write(d.join("secret.txt"), "no").unwrap();
        d
    }

    #[test]
    fn phone_allowlist_is_exact() {
        for ok in [
            "/api/v1/live/pair/v1/request",
            "/api/v1/live/pair/v1/status",
            "/api/v1/live/phone/login",
            "/api/v1/live/gallery/gate",
            "/api/v1/live/gallery/search",
            "/api/v1/live/gallery/trash",
        ] {
            assert!(phone_allows(ok), "{ok}");
        }
        for no in [
            "",
            "/",
            "/api/v1/live/state",
            "/api/v1/live/pair/v1/request/",
            "/api/v1/live/pair/v1/requests",
            "/api/v1/live/pair/v1/",
            "/api/v1/live/pair/v1/create",
            "/api/v1/live/phone/pair",
            "/api/v1/live/phone/login/",
            "/api/v1/live/gallery/gate/",
            "/api/v1/live/gallery/key",
            "/api/v1/live/gallery/delete",
            "/api/v1/live/gallery/trash/empty",
            "/api/v1/live/gallery/trash/",
            // The Secret folder (ADR 0057) is never on the network.
            "/api/v1/live/secret/list",
            "/api/v1/live/secret/view",
            "/api/v1/live/secret/unlock",
            "/api/v1/live//gallery/gate",
            "/api/v1/live/../live/state",
            "/api/v1/live/gallery/gate/../../state",
            "/api/v1/live/%67allery/gate",
            "/API/V1/LIVE/GALLERY/GATE",
            "api/v1/live/gallery/gate",
            "/live/",
            "/live/index.html",
        ] {
            assert!(!phone_allows(no), "{no}");
        }
    }

    #[test]
    fn phone_surface_refuses_before_the_handler() {
        let d = ui();
        let s = server(&d);
        let h = "Host: 127.0.0.1:8411\r\n";
        for p in ["/api/v1/live/state", "/live/", "/live/app.js", "/"] {
            let r = s.handle_on(
                &req(&format!("GET {p} HTTP/1.1\r\n{h}\r\n")),
                Surface::Phone,
            );
            assert_eq!(r.status, 404, "{p}");
            let r = s.handle_on(
                &req(&format!("POST {p} HTTP/1.1\r\n{h}\r\n")),
                Surface::Phone,
            );
            assert_eq!(r.status, 404, "{p}");
            // The same path on the console surface is not a 404 (it is
            // served, redirected or answered by the handler).
        }
        let ok = s.handle_on(
            &req(&format!(
                "POST /api/v1/live/pair/v1/request HTTP/1.1\r\n{h}Content-Length: 2\r\n\r\n{{}}"
            )),
            Surface::Phone,
        );
        assert_eq!(ok.status, 200);
        let gate = s.handle_on(
            &req(&format!(
                "GET /api/v1/live/gallery/gate HTTP/1.1\r\n{h}\r\n"
            )),
            Surface::Phone,
        );
        assert_eq!(gate.status, 200);
    }

    #[test]
    fn serves_over_unix_sockets_by_surface() {
        use std::os::unix::net::UnixStream;
        let d = std::env::temp_dir().join(format!("alpd-sock-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let s = Arc::new(server(&ui()));
        let ask = |path: &Path, raw: &str| {
            let mut c = UnixStream::connect(path).unwrap();
            c.write_all(raw.as_bytes()).unwrap();
            let mut out = String::new();
            c.read_to_string(&mut out).unwrap();
            out.lines().next().unwrap_or("").to_string()
        };
        let console = d.join("console.sock");
        let phone = d.join("phone.sock");
        for (p, surface) in [(&console, Surface::Console), (&phone, Surface::Phone)] {
            let l = crate::sockets::bind(p, None).unwrap();
            let me = Arc::clone(&s);
            std::thread::spawn(move || me.run_unix(l, surface));
        }
        let state = "GET /api/v1/live/state HTTP/1.1\r\nHost: 127.0.0.1:8411\r\n\r\n";
        let gate = "GET /api/v1/live/gallery/gate HTTP/1.1\r\nHost: 127.0.0.1:8411\r\n\r\n";
        assert!(ask(&console, state).contains(" 200 "));
        assert!(ask(&phone, state).contains(" 404 "));
        assert!(ask(&phone, gate).contains(" 200 "));
        let _ = fs::remove_dir_all(&d);
    }

    fn req(raw: &str) -> Request {
        read_request(&mut raw.as_bytes()).unwrap()
    }

    #[test]
    fn parses_requests() {
        let r = req(
            "POST /api/v1/x?a=1 HTTP/1.1\r\nHost: 127.0.0.1:8411\r\nContent-Length: 2\r\n\r\n{}",
        );
        assert_eq!(
            (r.method.as_str(), r.path.as_str(), r.query.as_str()),
            ("POST", "/api/v1/x", "a=1")
        );
        assert_eq!(**r.body, *b"{}");
        let big = format!(
            "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY + 1
        );
        assert_eq!(read_request(&mut big.as_bytes()).unwrap_err().status, 413);
        let chunked = "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert_eq!(
            read_request(&mut chunked.as_bytes()).unwrap_err().status,
            411
        );
        assert_eq!(
            read_request(&mut "nonsense\r\n\r\n".as_bytes())
                .unwrap_err()
                .status,
            400
        );
    }

    #[test]
    fn enforces_host_origin_and_json() {
        let s = server(&ui());
        let get = req("GET /api/v1/live/state HTTP/1.1\r\nHost: 127.0.0.1:8411\r\n\r\n");
        assert_eq!(s.handle(&get).status, 200);
        let rebind = req("GET /api/v1/live/state HTTP/1.1\r\nHost: evil.example:8411\r\n\r\n");
        assert_eq!(s.handle(&rebind).status, 421);
        let good = "POST /api/v1/live/chain/create HTTP/1.1\r\nHost: 127.0.0.1:8411\r\nOrigin: http://127.0.0.1:8411\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(s.handle(&req(good)).status, 200);
        let no_origin = good.replace("Origin: http://127.0.0.1:8411\r\n", "");
        assert_eq!(s.handle(&req(&no_origin)).status, 403);
        let other_origin = good.replace(
            "http://127.0.0.1:8411\r\nContent",
            "http://localhost:8411\r\nContent",
        );
        assert_eq!(s.handle(&req(&other_origin)).status, 403);
        let form = good.replace("application/json; charset=utf-8", "text/plain");
        assert_eq!(s.handle(&req(&form)).status, 403);
        // The framed gallery (127.0.0.1:2283) is the same site, not the same origin.
        let framed = |site: &str| {
            req(&format!(
                "GET /api/v1/live/state HTTP/1.1\r\nHost: 127.0.0.1:8411\r\nSec-Fetch-Site: {site}\r\n\r\n"
            ))
        };
        assert_eq!(s.handle(&framed("same-site")).status, 403);
        assert_eq!(s.handle(&framed("cross-site")).status, 403);
        assert_eq!(s.handle(&framed("same-origin")).status, 200);
        assert_eq!(s.handle(&framed("none")).status, 200);
    }

    #[test]
    fn serves_only_ui_files() {
        let s = server(&ui());
        let get = |p: &str| {
            s.handle(&req(&format!(
                "GET {p} HTTP/1.1\r\nHost: localhost:8411\r\n\r\n"
            )))
        };
        let r = get("/");
        assert_eq!((r.status, r.headers[0].1.as_str()), (302, "/live/"));
        let r = get("/live/");
        assert_eq!(
            (r.status, r.content_type),
            (200, "text/html; charset=utf-8")
        );
        assert!(
            r.headers
                .iter()
                .any(|(k, _)| *k == "Content-Security-Policy")
        );
        assert_eq!(
            get("/live/app.js").content_type,
            "text/javascript; charset=utf-8"
        );
        assert_eq!(get("/live/../secret.txt").status, 404);
        assert_eq!(get("/live/%2e%2e/secret.txt").status, 404);
        assert_eq!(get("/live/.hidden").status, 404);
        assert_eq!(get("/nothing.html").status, 404);
        let post = req("POST /live/ HTTP/1.1\r\nHost: localhost:8411\r\n\r\n");
        assert_eq!(s.handle(&post).status, 405);
    }
}
