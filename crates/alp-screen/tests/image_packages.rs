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
