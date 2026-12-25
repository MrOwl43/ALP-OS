// SPDX-License-Identifier: AGPL-3.0-or-later

//! `alp-screen-power` with a stand-in for wlr-randr (review 2026-12-25, R1):
//! a screen that refuses to turn on once must not stay black for good.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const HELPER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../image/mkosi.profiles/installed/extra/usr/lib/alp/alp-screen-power"
);

/// Each screen is a file with "yes" or "no" in `outputs`; a number in
/// `refuse/<name>` is how many more times it refuses to turn on.
const RANDR: &str = r#"#!/bin/sh
d=$(dirname "$0")
if [ $# -eq 0 ]; then
    for f in "$d"/outputs/*; do
        [ -e "$f" ] || continue
        echo "$(basename "$f") \"A screen\""
        echo "  Enabled: $(cat "$f")"
        echo "  Modes:"
        echo "    1280x720 px, 60.000000 Hz"
        if [ "$(cat "$f")" = yes ]; then
            echo "    1920x1080 px, 60.000000 Hz (preferred, current)"
        else
            echo "    1920x1080 px, 60.000000 Hz (preferred)"
        fi
    done
    exit 0
fi
name=$2
echo "$*" >>"$d/calls"
[ -e "$d/outputs/$name" ] || exit 1
case $3 in
    --off) echo no >"$d/outputs/$name" ;;
    --on)
        left=$(cat "$d/refuse/$name" 2>/dev/null || echo 0)
        if [ "$left" -gt 0 ]; then
            echo $((left - 1)) >"$d/refuse/$name"
            exit 1
        fi
        echo yes >"$d/outputs/$name"
        ;;
esac
"#;

struct Rig(PathBuf);

impl Rig {
    fn new(name: &str, screens: &[&str]) -> Self {
        let d = std::env::temp_dir().join(format!("alp-power-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for sub in ["outputs", "refuse", "run"] {
            fs::create_dir_all(d.join(sub)).unwrap();
        }
        let randr = d.join("wlr-randr");
        fs::write(&randr, RANDR).unwrap();
        fs::set_permissions(&randr, fs::Permissions::from_mode(0o755)).unwrap();
        // The waits between two tries are not waited for here.
        let sleep = d.join("sleep");
        fs::write(&sleep, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&sleep, fs::Permissions::from_mode(0o755)).unwrap();
        for s in screens {
            fs::write(d.join("outputs").join(s), "yes\n").unwrap();
        }
        Rig(d)
    }

    fn run(&self, what: &str) {
        let path = format!("{}:{}", self.0.display(), std::env::var("PATH").unwrap());
        let out = Command::new("sh")
            .args([HELPER, what])
            .env("PATH", path)
            .env("XDG_RUNTIME_DIR", self.0.join("run"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{what}: {out:?}");
    }

    fn refuse(&self, name: &str, times: u32) {
        fs::write(self.0.join("refuse").join(name), times.to_string()).unwrap();
    }

    fn on(&self, name: &str) -> bool {
        fs::read_to_string(self.0.join("outputs").join(name)).unwrap() == "yes\n"
    }

    fn listed(&self) -> bool {
        self.0.join("run/screen-off").exists()
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.0.join("calls")).unwrap_or_default()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(Path::new(&self.0));
    }
}

#[test]
fn off_and_on_bring_back_the_mode_in_use() {
    let r = Rig::new("plain", &["eDP-1"]);
    r.run("off");
    assert!(!r.on("eDP-1") && r.listed());
    r.run("on");
    assert!(r.on("eDP-1") && !r.listed());
    assert!(r.calls().contains("--on --mode 1920x1080@60.000000Hz"));
}

/// wlr-randr leaves the refresh rate out where there is none.
#[test]
fn a_screen_without_a_refresh_rate_turns_off_and_on_too() {
    let r = Rig::new("norate", &["VGA-1"]);
    let plain = RANDR.replace(" px, 60.000000 Hz (preferred, current)", " px (current)");
    fs::write(r.0.join("wlr-randr"), plain).unwrap();
    r.run("off");
    assert!(!r.on("VGA-1") && r.listed());
    r.run("on");
    assert!(r.on("VGA-1") && !r.listed());
}

#[test]
fn a_screen_that_refuses_is_tried_again() {
    let r = Rig::new("again", &["DP-1"]);
    r.run("off");
    // Both the mode in use and its own best one are refused, once each.
    r.refuse("DP-1", 2);
    r.run("on");
    assert!(r.on("DP-1") && !r.listed());
}

#[test]
fn a_screen_that_refuses_for_long_wakes_at_a_later_key() {
    let r = Rig::new("later", &["DP-1"]);
    r.run("off");
    r.refuse("DP-1", 1000);
    r.run("on");
    assert!(!r.on("DP-1"));
    assert!(r.listed(), "still off, so still in the list");
    r.refuse("DP-1", 0);
    r.run("on");
    assert!(r.on("DP-1") && !r.listed());
}

#[test]
fn a_dark_screen_without_a_list_still_wakes() {
    let r = Rig::new("nolist", &["eDP-1"]);
    r.run("off");
    fs::remove_file(r.0.join("run/screen-off")).unwrap();
    r.run("on");
    assert!(r.on("eDP-1"));
}

#[test]
fn a_screen_somebody_turned_off_stays_off_beside_one_that_is_on() {
    let r = Rig::new("mixed", &["DP-1", "DP-2"]);
    fs::write(r.0.join("outputs/DP-2"), "no\n").unwrap();
    r.run("on");
    assert!(!r.on("DP-2"));
}

#[test]
fn one_screen_that_wakes_ends_the_waiting_and_the_other_follows_next_time() {
    let r = Rig::new("pair", &["DP-1", "DP-2"]);
    r.run("off");
    r.refuse("DP-2", 1000);
    r.run("on");
    // Keys work again: the person sees the first screen.
    assert!(r.on("DP-1") && !r.on("DP-2") && !r.listed());
    r.refuse("DP-2", 0);
    r.run("off");
    r.run("on");
    assert!(r.on("DP-1") && r.on("DP-2") && !r.listed());
}

#[test]
fn a_screen_plugged_in_while_the_others_are_off_turns_off_and_on_too() {
    let r = Rig::new("plugged", &["DP-1"]);
    r.run("off");
    fs::write(r.0.join("outputs/HDMI-A-1"), "yes\n").unwrap();
    r.run("off");
    assert!(!r.on("HDMI-A-1"));
    r.run("on");
    assert!(r.on("DP-1") && r.on("HDMI-A-1") && !r.listed());
}

#[test]
fn a_screen_that_was_pulled_out_is_forgotten() {
    let r = Rig::new("pulled", &["DP-1", "DP-2"]);
    r.run("off");
    fs::remove_file(r.0.join("outputs/DP-2")).unwrap();
    r.run("on");
    assert!(r.on("DP-1") && !r.listed());
}
