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
/// `Err`: the program could not be started, or it ended well without
/// having taken all of its input.
pub trait Runner {
    fn run(
        &mut self,
        program: &str,
        args: &[String],
        stdin: Option<&[u8]>,
    ) -> std::io::Result<Output>;

    /// Can the whole disk `dev` be taken for this program alone? The kernel
    /// says no while a file system, an open encryption or a group uses it or
    /// one of its partitions. Nothing is written, and it is let go again.
    fn free(&mut self, dev: &str) -> std::io::Result<()>;

    /// Is the folder `path` on the file system of the block device `dev`?
    fn is_on(&mut self, path: &str, dev: &str) -> std::io::Result<bool>;
}

/// `open(2)`: on a block device, refused (`EBUSY`) while the kernel uses it.
const O_EXCL: i32 = 0o200;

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
        let pipe = child.stdin.take();
        // Written from beside: a full pipe on both sides would hang. The
        // program is always waited for, also when it did not read it all.
        let (out, written) = std::thread::scope(|s| {
            let w = s.spawn(move || match (stdin, pipe) {
                (Some(input), Some(mut pipe)) => pipe.write_all(input),
                _ => Ok(()),
            });
            (child.wait_with_output(), w.join())
        });
        let out = out?;
        if out.status.success() {
            written.unwrap_or_else(|_| Err(std::io::Error::other("its input was not written")))?;
        }
        Ok(Output {
            status: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    fn free(&mut self, dev: &str) -> std::io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_EXCL)
            .open(dev)
            .map(drop)
    }

    fn is_on(&mut self, path: &str, dev: &str) -> std::io::Result<bool> {
        use std::os::unix::fs::MetadataExt;
        Ok(std::fs::metadata(path)?.dev() == std::fs::metadata(dev)?.rdev())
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

/// Asks the USB disk `name` whether an SSD is inside: at most 5 s, and once
/// more through the ATA translation. `None`: it did not say.
pub fn ask_medium(r: &mut dyn Runner, name: &str) -> Option<bool> {
    use alp_hw::inspect::blockdev::{medium_probe_args, medium_says_ssd};
    [false, true].into_iter().find_map(|sat| {
        let mut a: Vec<String> = ["-k", "1", "5", "smartctl"].map(String::from).into();
        a.extend(medium_probe_args(name, sat));
        // Its exit code is a bit mask about the disk's health: only the
        // answer counts.
        medium_says_ssd(&r.run("timeout", &a, None).ok()?.stdout)
    })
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

        fn free(&mut self, _: &str) -> std::io::Result<()> {
            Ok(())
        }

        fn is_on(&mut self, _: &str, _: &str) -> std::io::Result<bool> {
            Ok(true)
        }
    }

    /// Answers the ATA question only, as an adapter smartctl does not know.
    struct SatOnly(Vec<String>);
    impl Runner for SatOnly {
        fn run(&mut self, p: &str, a: &[String], _: Option<&[u8]>) -> std::io::Result<Output> {
            self.0.push(format!("{p} {}", a.join(" ")));
            let sat = a.iter().any(|x| x == "sat");
            Ok(Output {
                status: Some(if sat { 4 } else { 1 }),
                stdout: if sat {
                    r#"{"device":{"protocol":"ATA"},"rotation_rate":0}"#.into()
                } else {
                    r#"{"smartctl":{"exit_status":1}}"#.into()
                },
                stderr: String::new(),
            })
        }

        fn free(&mut self, _: &str) -> std::io::Result<()> {
            Ok(())
        }

        fn is_on(&mut self, _: &str, _: &str) -> std::io::Result<bool> {
            Ok(true)
        }
    }

    #[test]
    fn a_usb_disk_is_asked_twice_and_never_woken() {
        let mut r = SatOnly(Vec::new());
        assert_eq!(ask_medium(&mut r, "sdb"), Some(true));
        assert_eq!(
            r.0,
            [
                "timeout -k 1 5 smartctl -j -i -n standby /dev/sdb",
                "timeout -k 1 5 smartctl -j -i -n standby -d sat /dev/sdb"
            ]
        );
        assert_eq!(ask_medium(&mut One(None), "sdb"), None);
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
