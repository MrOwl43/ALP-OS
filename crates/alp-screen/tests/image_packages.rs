// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the screen needs from the image while it runs, but no linker
//! misses: without the SVG loader every icon of the demo stays empty, and
//! without the icon theme the arrows and padlocks do. Nothing fails to
//! build or start then, so the list itself is checked.

const INSTALLED: &str = include_str!("../../../image/mkosi.profiles/installed/mkosi.conf");

#[test]
fn the_image_carries_what_draws_the_icons() {
    let packages: Vec<&str> = INSTALLED
        .lines()
        .map(|l| l.trim().trim_start_matches("Packages=").trim())
        .collect();
    for want in ["librsvg2-common", "adwaita-icon-theme"] {
        assert!(packages.contains(&want), "{want} is not in the image");
    }
}

/// Without them alpd does not offer "Turn the screen off after" and
/// Resolution, and the rows just stay away (ADR 0059).
#[test]
fn the_image_carries_what_turns_the_screen_off() {
    for want in ["swayidle", "wlr-randr"] {
        assert!(
            INSTALLED
                .lines()
                .any(|l| l.trim().trim_start_matches("Packages=").trim() == want),
            "{want} is not in the image"
        );
    }
    let helper =
        include_str!("../../../image/mkosi.profiles/installed/extra/usr/lib/alp/alp-screen-power");
    // What the screen looks for while it is off is what the helper writes.
    assert!(helper.contains(&format!("/{}\n", alp_screen::screenoff::OFF_LIST)));
}

/// Sound (ADR 0059): the packages, and that the screen looks for the socket
/// the service really makes.
#[test]
fn the_image_carries_the_sound_system() {
    for want in ["pipewire", "pipewire-bin", "pipewire-pulse", "wireplumber"] {
        assert!(
            INSTALLED
                .lines()
                .any(|l| l.trim().trim_start_matches("Packages=").trim() == want),
            "{want} is not in the image"
        );
    }
    let screen = include_str!(
        "../../../image/mkosi.profiles/installed/extra/usr/lib/systemd/system/alp-screen.service"
    );
    let pulse = include_str!(
        "../../../image/mkosi.profiles/installed/extra/usr/share/pipewire/pipewire-pulse.conf.d/50-alp.conf"
    );
    assert!(screen.contains("PULSE_SERVER=unix:/run/alp-sound/native\n"));
    assert!(pulse.contains("\"unix:/run/alp-sound/native\""));
    assert!(pulse.contains("pulse.allow-module-loading = false"));
    let policy = include_str!(
        "../../../image/mkosi.profiles/installed/extra/usr/share/wireplumber/wireplumber.conf.d/50-alp.conf"
    );
    assert!(policy.contains("node.disabled = true"));
    assert!(!policy.contains("hardware.bluetooth"));
}

/// Video on the screen (owner, 2026-12-23): WebKit and GTK play through
/// GStreamer; libav decodes phone videos. No systemd watchdog on the unit.
#[test]
fn the_image_plays_video_and_restarts_a_frozen_screen() {
    for want in [
        "gstreamer1.0-plugins-base",
        "gstreamer1.0-plugins-good",
        "gstreamer1.0-libav",
        "libgtk-4-media-gstreamer",
    ] {
        assert!(
            INSTALLED
                .lines()
                .any(|l| l.trim().trim_start_matches("Packages=").trim() == want),
            "{want} is not in the image"
        );
    }
    let unit = include_str!(
        "../../../image/mkosi.profiles/installed/extra/usr/lib/systemd/system/alp-screen.service"
    );
    // Field report 0.3.1: alp-screen runs in the logind session scope, not
    // in the unit, so systemd's watchdog restarted a working screen.
    assert!(!unit.lines().any(|l| l.starts_with("WatchdogSec=")));
}

/// The fonts of the look (ADR 0102): without them the screen starts with
/// other letters, and lines that fit no longer do.
#[test]
fn the_image_carries_the_fonts_of_the_look() {
    let build = include_str!("../../../justfile");
    let sheet = include_str!("../src/style/sheet.css");
    for font in ["Inter", "Fraunces"] {
        assert!(sheet.contains(&format!("\"{font}\"")), "{font} is not used");
        for file in [format!("{font}.ttf"), format!("{font}-OFL.txt")] {
            assert!(
                build.contains(&format!("assets/fonts/{file}")),
                "{file} is not put in the image"
            );
            let here = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/");
            assert!(
                std::path::Path::new(here).join(&file).is_file(),
                "{file} is missing"
            );
        }
    }
}
