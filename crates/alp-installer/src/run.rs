// SPDX-License-Identifier: AGPL-3.0-or-later
//! The one way the installer runs a program. Programs and arguments are
//! fixed lists built from the plan (`exec`); nothing goes through a shell
//! and no text the user typed becomes an argument.

use std::io::Write;
use std::process::{Command, Stdio};

/// What a program left behind.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    /// Exit status; `None` when it was killed by a signal.
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status == Some(0)
    }
}

/// Runs `program` with `args` and, if given, `stdin` as its input.
/// `Err` only when the program could not be started at all.
pub trait Runner {
    fn run(
        &mut self,
        program: &str,
        args: &[String],
        stdin: Option<&[u8]>,
    ) -> std::io::Result<Output>;
}

/// The real machine. Used only by the installer binary on the installer
/// image (and in the VM tests); unit tests use a recording mock.
#[derive(Debug, Default)]
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(
        &mut self,
        program: &str,
        args: &[String],
        stdin: Option<&[u8]>,
    ) -> std::io::Result<Output> {
        let mut child = Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
            pipe.write_all(input)?;
        }
        let out = child.wait_with_output()?;
        Ok(Output {
            status: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

/// Lists the signatures on one whole disk (`wipefs --no-act --json`), for
/// [`alp_hw::inspect::blockdev::discover_probed`]: its JSON on exit 0,
/// `None` on any failure (could not start, could not open or probe).
pub fn probe_signatures(r: &mut dyn Runner, disk: &str) -> Option<String> {
    use alp_hw::inspect::blockdev::{SIGNATURE_PROBE, signature_probe_args};
    match r.run(SIGNATURE_PROBE, &signature_probe_args(disk), None) {
        Ok(o) if o.ok() => Some(o.stdout),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers every run with one fixed result.
    struct One(Option<Output>);
    impl Runner for One {
        fn run(&mut self, _: &str, _: &[String], _: Option<&[u8]>) -> std::io::Result<Output> {
            self.0
                .clone()
                .ok_or_else(|| std::io::Error::other("cannot start"))
        }
    }

    #[test]
    fn only_a_clean_exit_counts_as_a_signature_list() {
        let out = |status, stdout: &str| {
            One(Some(Output {
                status,
                stdout: stdout.into(),
                stderr: String::new(),
            }))
        };
        let list = r#"{"signatures": []}"#;
        assert_eq!(
            probe_signatures(&mut out(Some(0), list), "sda").as_deref(),
            Some(list)
        );
        // Could not open or probe the disk, killed, or could not start.
        assert_eq!(probe_signatures(&mut out(Some(1), ""), "sda"), None);
        assert_eq!(probe_signatures(&mut out(Some(2), ""), "sda"), None);
        assert_eq!(probe_signatures(&mut out(None, list), "sda"), None);
        assert_eq!(probe_signatures(&mut One(None), "sda"), None);
    }
}
