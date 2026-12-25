// SPDX-License-Identifier: AGPL-3.0-or-later
//! Runs a program for a limited time (review 2026-12-25, R3). `timeout`
//! alone is not enough for one that talks to a disk: while the kernel waits
//! for the disk the program cannot even be killed, and `timeout` waits for
//! it. Here the caller goes on; the program ends when the disk lets it.

use std::io::{Error, ErrorKind, Read, Result};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Like [`Command::output`]; [`ErrorKind::TimedOut`] after `limit`.
pub fn output(cmd: &mut Command, limit: Duration) -> Result<Output> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let end = Instant::now() + limit;
    let out = reader(child.stdout.take());
    let err = reader(child.stderr.take());
    let mut nap = Duration::from_millis(1);
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            reap(child);
            return Err(Error::new(
                ErrorKind::TimedOut,
                format!("no answer within {} s", limit.as_secs()),
            ));
        }
        std::thread::sleep(nap);
        nap = (nap * 2).min(Duration::from_millis(50));
    };
    // A program it left behind can hold the pipes: not waited for either.
    let rest = |r: mpsc::Receiver<Vec<u8>>| {
        r.recv_timeout(
            end.saturating_duration_since(Instant::now())
                .max(Duration::from_secs(1)),
        )
        .unwrap_or_default()
    };
    Ok(Output {
        status,
        stdout: rest(out),
        stderr: rest(err),
    })
}

fn reader(from: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut v = Vec::new();
        if let Some(mut f) = from {
            let _ = f.read_to_end(&mut v);
        }
        let _ = tx.send(v);
    });
    rx
}

/// Waits for a killed program elsewhere, so that no dead one is left over.
fn reap(mut child: Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn what_a_program_says_and_how_it_ends() {
        let o = output(
            Command::new("sh").args(["-c", "echo yes; echo no >&2; exit 3"]),
            LONG,
        )
        .unwrap();
        assert_eq!(o.status.code(), Some(3));
        assert_eq!(
            (&o.stdout[..], &o.stderr[..]),
            (&b"yes\n"[..], &b"no\n"[..])
        );
        // More than a pipe holds.
        let o = output(
            Command::new("sh").args(["-c", "head -c 300000 /dev/zero"]),
            LONG,
        )
        .unwrap();
        assert_eq!(o.stdout.len(), 300_000);
    }

    #[test]
    fn one_that_does_not_end_is_left() {
        let t = Instant::now();
        let e = output(Command::new("sleep").arg("60"), Duration::from_millis(100)).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(10));
    }
}
