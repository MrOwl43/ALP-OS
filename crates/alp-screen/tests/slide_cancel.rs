// SPDX-License-Identifier: AGPL-3.0-or-later
//! Static check (owner 2026-12-12): every page with a slide to confirm also
//! shows a large Cancel, so the action can always be cancelled.
//!
//! Screen: a source file that builds a slide (`hold_to_confirm(` or
//! `Slide::new(`) must give a button the `cancel-big` class or use
//! `style::cancel_role`. Console: each `slideConfirm(` call in app.js must
//! have a `btn-cancel` button within a few lines of it.

use std::fs;
use std::path::Path;

#[test]
fn every_screen_slide_has_a_big_cancel() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut checked = 0;
    // The modules' own folders too (setup/, install/, disks/).
    let mut files: Vec<_> = Vec::new();
    for e in fs::read_dir(&src).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            files.extend(fs::read_dir(&p).unwrap().flatten().map(|e| e.path()));
        } else {
            files.push(p);
        }
    }
    for p in files {
        // keytests.rs builds slides to test them; it is not a screen.
        if p.extension().and_then(|x| x.to_str()) != Some("rs") || p.ends_with("keytests.rs") {
            continue;
        }
        let s = fs::read_to_string(&p).unwrap();
        let builds_slide = s.contains("hold_to_confirm(&")
            || s.contains("Slide::new(ctx")
            || s.contains("Slide::with_texts(");
        if !builds_slide {
            continue;
        }
        checked += 1;
        assert!(
            s.contains("\"cancel-big\"")
                || s.contains("cancel_role(")
                // LAST CHANCE! (demo 0.70): its Cancel is the page's main button.
                || s.contains("fn cancel("),
            "{} has a slide to confirm but no large Cancel",
            p.display()
        );
    }
    assert!(checked >= 3, "expected the slide pages, found {checked}");
}

#[test]
fn every_console_slide_has_a_big_cancel() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/live/app.js");
    let s = fs::read_to_string(app).unwrap();
    let lines: Vec<&str> = s.lines().collect();
    let mut checked = 0;
    for (i, l) in lines.iter().enumerate() {
        // Calls only, not the function itself.
        if !l.contains("slideConfirm(") || l.contains("function slideConfirm") {
            continue;
        }
        checked += 1;
        let near = lines[i.saturating_sub(5)..(i + 16).min(lines.len())].join("\n");
        assert!(
            near.contains("btn-cancel"),
            "app.js line {}: slide to confirm without a large Cancel",
            i + 1
        );
    }
    assert!(
        checked >= 4,
        "expected the console's slides, found {checked}"
    );
}
