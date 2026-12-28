// SPDX-License-Identifier: AGPL-3.0-or-later
//! The listening loop: one thread per connection, a cap on connections,
//! and one model run at a time.
//!
//! The photo service keeps its connection open between calls, so
//! connections are kept alive; a connection that sends nothing for
//! [`IDLE`] is closed.

use crate::health::Health;
use crate::http::{self, HttpError, Limits};
use crate::protocol::{self, Engine};
use std::io::{BufReader, BufWriter};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A connection that sends nothing for this long is closed.
pub const IDLE: Duration = Duration::from_secs(90);

/// Most connections at once; more are answered 503 and closed.
pub const MAX_CONNECTIONS: usize = 8;

pub type Shared = Arc<Mutex<dyn Engine + Send>>;

fn one(stream: TcpStream, engine: &Shared, health: &Health, limits: Limits) {
    if stream.set_read_timeout(Some(IDLE)).is_err() || stream.set_write_timeout(Some(IDLE)).is_err()
    {
        return;
    }
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let mut r = BufReader::new(read_half);
    let mut w = BufWriter::new(stream);
    loop {
        let req = match http::read_request(&mut r, limits) {
            Ok(Some(req)) => req,
            Ok(None) | Err(HttpError::Io(_)) => return,
            Err(HttpError::Bad(m)) => {
                let body = serde_json::json!({ "detail": m }).to_string();
                let _ =
                    http::write_response(&mut w, 400, "application/json", body.as_bytes(), false);
                return;
            }
            Err(HttpError::TooLarge) => {
                let _ = http::write_response(
                    &mut w,
                    413,
                    "application/json",
                    b"{\"detail\":\"too large\"}",
                    false,
                );
                return;
            }
        };
        // "Are you there?" never waits for a picture: with a slow processor
        // that is longer than the photo service and alpd wait for the answer.
        let answer =
            if let Some(a) = protocol::ping(&req).or_else(|| protocol::status(&req, health)) {
                a
            } else {
                // A panic in a model run poisons the lock; the next request
                // still gets an answer instead of the server hanging.
                let mut e = match engine.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                let a = protocol::handle(&req, &mut *e);
                health.answered(a.status, &a.body);
                a
            };
        let body = if req.method == "HEAD" {
            &[][..]
        } else {
            &answer.body[..]
        };
        if http::write_response(
            &mut w,
            answer.status,
            answer.content_type,
            body,
            req.keep_alive,
        )
        .is_err()
            || !req.keep_alive
        {
            return;
        }
    }
}

/// One of the places for a connection.
struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// So many failures of the listener in a row (half a minute) end it; systemd
/// starts the program again.
const MOST_FAILED: u32 = 60;

/// Serves until the listener fails.
pub fn serve(
    listener: &TcpListener,
    engine: &Shared,
    health: &Arc<Health>,
    limits: Limits,
    max: usize,
) -> std::io::Result<()> {
    let open = Arc::new(AtomicUsize::new(0));
    let mut failed = 0;
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::Interrupted | std::io::ErrorKind::ConnectionAborted
                ) =>
            {
                continue;
            }
            // Too many files open, or no memory: others end soon.
            Err(e) => {
                eprintln!("alp-ml: a connection was not taken: {e}");
                failed += 1;
                if failed >= MOST_FAILED {
                    return Err(e);
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
                continue;
            }
        };
        failed = 0;
        if open.fetch_add(1, Ordering::SeqCst) >= max {
            open.fetch_sub(1, Ordering::SeqCst);
            let mut w = stream;
            let _ = http::write_response(
                &mut w,
                503,
                "application/json",
                b"{\"detail\":\"busy\"}",
                false,
            );
            continue;
        }
        let (engine, health, open) = (engine.clone(), health.clone(), open.clone());
        // Given back also when the answer falls (a panic) or no thread is to
        // be had: a place that stays taken would end in "busy" for ever.
        let place = Place(open);
        let begun = std::thread::Builder::new().spawn(move || {
            let _place = place;
            one(stream, &engine, &health, limits);
        });
        if let Err(e) = begun {
            eprintln!("alp-ml: a connection was not answered: {e}");
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::EngineError;
    use std::io::{Read, Write};

    struct Echo;
    impl Engine for Echo {
        fn image(&mut self, _: &str, b: &[u8]) -> Result<(Vec<f32>, usize, usize), EngineError> {
            Ok((vec![b.len() as f32], 1, 1))
        }
        fn text(&mut self, _: &str, t: &str) -> Result<Vec<f32>, EngineError> {
            Ok(vec![t.len() as f32])
        }
    }

    fn start(max: usize) -> std::net::SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let e: Shared = Arc::new(Mutex::new(Echo));
        std::thread::spawn(move || serve(&l, &e, &Arc::default(), http::LIMITS, max));
        addr
    }

    fn get_all(s: &mut TcpStream) -> String {
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn answers_over_a_kept_connection() {
        let addr = start(4);
        let mut s = TcpStream::connect(addr).unwrap();
        let form = "--B\r\nContent-Disposition: form-data; name=\"entries\"\r\n\r\n{\"clip\":{\"textual\":{\"modelName\":\"m\"}}}\r\n--B\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\ndog\r\n--B--\r\n";
        write!(
            s,
            "GET /ping HTTP/1.1\r\n\r\nPOST /predict HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=B\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{form}",
            form.len()
        )
        .unwrap();
        let out = get_all(&mut s);
        assert!(out.starts_with("HTTP/1.1 200 OK"), "{out}");
        assert!(out.contains("pong"));
        assert!(out.contains("{\"clip\":\"[3]\"}"), "{out}");
    }

    #[test]
    fn bad_and_huge_requests_close_with_an_error() {
        let addr = start(4);
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GARBAGE\r\n\r\n").unwrap();
        assert!(get_all(&mut s).starts_with("HTTP/1.1 400"));
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"POST /predict HTTP/1.1\r\nContent-Length: 999999999999\r\n\r\n")
            .unwrap();
        assert!(get_all(&mut s).starts_with("HTTP/1.1 413"));
    }

    #[test]
    fn a_ping_does_not_wait_for_a_picture() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let e: Shared = Arc::new(Mutex::new(Echo));
        let working = e.clone();
        let _busy = working.lock().unwrap();
        std::thread::spawn(move || serve(&l, &e, &Arc::default(), http::LIMITS, 4));
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(b"GET /status HTTP/1.1\r\n\r\nGET /ping HTTP/1.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let out = get_all(&mut s);
        assert!(out.contains("\"files\":\"checking\""), "{out}");
        assert!(out.ends_with("pong"));
    }

    #[test]
    fn too_many_connections_get_busy() {
        let addr = start(1);
        let _held = TcpStream::connect(addr).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let mut s = TcpStream::connect(addr).unwrap();
        assert!(get_all(&mut s).starts_with("HTTP/1.1 503"));
    }
}
