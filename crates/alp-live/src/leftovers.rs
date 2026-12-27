// SPDX-License-Identifier: AGPL-3.0-or-later
//! Processes of a user (and its containers) that outlive the user's service
//! manager: ended before the archive's disks close, or they keep them open.
//! Wherever such a process runs, its user ids tell whose it is.

use std::fs;

/// Any of the real, effective, saved and file-system uids of a process
/// (`Uid:` in /proc/PID/status) is one of `whose`.
fn status_is(status: &str, whose: &dyn Fn(u32) -> bool) -> bool {
    status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))
        .is_some_and(|ids| {
            ids.split_whitespace()
                .filter_map(|u| u.parse().ok())
                .any(whose)
        })
}

/// Kills (SIGKILL) every process with a uid of `whose`; returns how many
/// there were.
pub fn kill(whose: &dyn Fn(u32) -> bool) -> usize {
    let dir = match fs::read_dir("/proc") {
        Ok(d) => d,
        Err(e) => {
            eprintln!("alp-live: leftover processes: /proc: {e}");
            return 0;
        }
    };
    let pids: Vec<String> = dir
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        .filter(|p| {
            fs::read_to_string(format!("/proc/{p}/status")).is_ok_and(|s| status_is(&s, whose))
        })
        .collect();
    if !pids.is_empty() {
        let o = std::process::Command::new("kill")
            .args(["-KILL", "--"])
            .args(&pids)
            .output();
        // One that ended by itself meanwhile is an error of `kill` too: the
        // callers look again, and the unmount after them decides.
        match o {
            Ok(o) if !o.status.success() => eprintln!(
                "alp-live: leftover processes: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ),
            Err(e) => eprintln!("alp-live: leftover processes: kill: {e}"),
            Ok(_) => {}
        }
    }
    pids.len()
}

#[cfg(test)]
pub(crate) fn uid_line_is(ids: &str, whose: &dyn Fn(u32) -> bool) -> bool {
    status_is(
        &format!("Name:\tbash\nUmask:\t0077\nUid:\t{ids}\nGid:\t0\t0\t0\t0\n"),
        whose,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_of_the_four_ids_counts() {
        let me = |u: u32| u == 7;
        assert!(uid_line_is("7\t7\t7\t7", &me));
        // A set-uid program started by the user still counts.
        assert!(uid_line_is("7\t0\t0\t0", &me));
        assert!(!uid_line_is("0\t0\t0\t0", &me));
        assert!(!uid_line_is("77\t77\t77\t77", &me));
        assert!(!status_is("Name:\tx\n", &me));
    }
}
