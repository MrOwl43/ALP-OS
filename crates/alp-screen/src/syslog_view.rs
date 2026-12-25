// SPDX-License-Identifier: AGPL-3.0-or-later
//! The system log on the screen (owner, 2026-12-25: to photograph what goes
//! wrong while it happens): the text of alpd's `GET live/log/system`, line by
//! line, all of it or only the problems, of every program or of one. Pure
//! model, no GTK.

/// What a line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The name of a part (`== Failed units ==`).
    Title,
    Problem,
    Plain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    pub text: String,
    /// The program that wrote it, in a line of the journal.
    pub program: Option<String>,
}

/// Words that make a line a problem.
const BAD: &[&str] = &[
    "error",
    "fail",
    "fatal",
    "panic",
    "emerg",
    "crit",
    "segfault",
    "timed out",
    "timeout",
    "refused",
    "killed",
    "out of memory",
    "dumped core",
    "not answer",
    "could not",
    "i/o",
];

/// `2026-12-25T02:14:07+0000 alp-os alpd[812]: words`: the program.
fn program(line: &str) -> Option<&str> {
    let mut parts = line.splitn(4, ' ');
    let time = parts.next()?;
    if time.len() < 19 || time.as_bytes().get(10) != Some(&b'T') {
        return None;
    }
    let _host = parts.next()?;
    let name = parts.next()?.strip_suffix(':')?;
    let name = name.split('[').next().unwrap_or(name);
    (!name.is_empty()).then_some(name)
}

/// A journal line without its day and this computer's name: the words that
/// matter fit on one line of the screen.
fn short(line: &str) -> String {
    match (program(line), line.splitn(3, ' ').nth(2)) {
        (Some(_), Some(rest)) => format!("{}  {rest}", line.get(11..19).unwrap_or_default()),
        _ => line.to_string(),
    }
}

fn bad(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    // "Failed units" with none below says "0 failures".
    BAD.iter().any(|w| l.contains(w)) && !l.contains("no error") && !l.contains("0 failed")
}

/// The lines of a log. Everything in its part of warnings is a problem.
pub fn lines(text: &str) -> Vec<Line> {
    let mut warnings = false;
    let mut out = Vec::new();
    for l in text.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
        let title = l
            .strip_prefix("== ")
            .and_then(|t| t.strip_suffix(" =="))
            .map(str::to_string);
        if let Some(t) = title {
            warnings = t.starts_with("Warnings") || t.starts_with("Failed");
            out.push(Line {
                kind: Kind::Title,
                text: t,
                program: None,
            });
            continue;
        }
        out.push(Line {
            kind: if (warnings && !l.starts_with("-- ")) || bad(l) {
                Kind::Problem
            } else {
                Kind::Plain
            },
            program: program(l).map(str::to_string),
            text: short(l),
        });
    }
    out
}

/// The programs that wrote in it, by name.
pub fn programs(lines: &[Line]) -> Vec<String> {
    let mut v: Vec<String> = lines.iter().filter_map(|l| l.program.clone()).collect();
    v.sort_by_key(|p| p.to_lowercase());
    v.dedup();
    v
}

/// What shows: `problems` only, or of one `program`. A part with nothing
/// left in it goes too.
pub fn shown<'a>(lines: &'a [Line], problems: bool, program: Option<&str>) -> Vec<&'a Line> {
    let mut out: Vec<&Line> = Vec::new();
    for l in lines {
        let keep = match l.kind {
            Kind::Title => true,
            k => {
                (!problems || k == Kind::Problem)
                    && program.is_none_or(|p| l.program.as_deref() == Some(p))
            }
        };
        if !keep {
            continue;
        }
        if l.kind == Kind::Title && out.last().is_some_and(|x| x.kind == Kind::Title) {
            out.pop();
        }
        out.push(l);
    }
    if out.last().is_some_and(|x| x.kind == Kind::Title) {
        out.pop();
    }
    out
}

/// The buttons of the starts, newest first: this one and the four before.
pub const STARTS: [&str; 5] = [
    "syslog.start.0",
    "syslog.start.1",
    "syslog.start.2",
    "syslog.start.3",
    "syslog.start.4",
];

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "ALPArchive boot log, now\n\n== Version ==\n0.3.6\n\n== Failed units ==\n\n\
        == Messages of ALPArchive units ==\n\
        2026-12-25T02:14:07+0000 alp-os alpd[812]: ready\n\
        2026-12-25T02:14:09+0000 alp-os nginx[9]: connect() failed (111)\n\
        == Warnings and errors (whole system) ==\n\
        2026-12-25T02:14:01+0000 alp-os kernel: usb 1-1: slow\n";

    #[test]
    fn problems_and_programs() {
        let l = lines(LOG);
        assert_eq!(programs(&l), ["alpd", "kernel", "nginx"]);
        let words =
            |p, n| -> Vec<String> { shown(&l, p, n).iter().map(|l| l.text.clone()).collect() };
        // Parts without a line do not show.
        assert!(!words(false, None).contains(&"Failed units".to_string()));
        assert!(words(false, None).contains(&"0.3.6".to_string()));
        let bad = words(true, None);
        assert_eq!(bad.len(), 4, "{bad:?}");
        assert!(bad[1].contains("nginx") && bad[3].contains("kernel"));
        let one = words(false, Some("alpd"));
        assert_eq!(one.len(), 2);
        assert_eq!(one[1], "02:14:07  alpd[812]: ready");
        assert!(shown(&lines(""), true, None).is_empty());
    }

    #[test]
    fn only_lines_of_the_journal_have_a_program() {
        assert_eq!(
            program("2026-12-25T02:14:07+0000 h systemd[1]: x"),
            Some("systemd")
        );
        assert_eq!(program("alpd.service - the console: x"), None);
        assert_eq!(program("a b c: d"), None);
        assert_eq!(program(""), None);
    }

    #[test]
    fn a_button_for_every_start_alpd_keeps() {
        let en: serde_json::Value =
            serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in STARTS {
            assert!(en[k].is_string(), "{k}");
        }
    }
}
