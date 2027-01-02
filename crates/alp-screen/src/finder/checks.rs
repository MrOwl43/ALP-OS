// SPDX-License-Identifier: AGPL-3.0-or-later
//! The finder in a real window, against an alpd of this test: pages of a long
//! folder, the way back to where it was left, and nothing that stays when the
//! Secret folder closes.

use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Instant;

use libadwaita::prelude::*;

use super::*;

fn spin(done: impl Fn() -> bool) {
    let c = glib::MainContext::default();
    let start = Instant::now();
    while !done() && start.elapsed().as_secs() < 5 {
        c.iteration(false);
    }
}

/// Files in the long folder.
const LONG: usize = 2500;

fn file(n: usize) -> Value {
    json!({"id": format!("{n:016x}"), "name": format!("{n}.jpg"), "kind": "photo",
        "size_bytes": 5, "day": "2026-12-12", "key": {"gallery": n.to_string()}})
}

/// What alpd says to one request.
fn answer(text: &str, photo: &[u8]) -> (&'static str, Vec<u8>) {
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text, ""));
    if head.contains("small=1") {
        return ("image/png", photo.to_vec());
    }
    let b: Value = serde_json::from_str(body).unwrap_or_default();
    let v = if head.contains("secret/list") {
        json!({"list": 1, "folders": [{"name": "Hidden trip", "files": 3}], "all_folders": 1,
            "files": [file(1)], "shown": 1, "total": {"files": 4}})
    } else if head.contains("files/list") && b["path"] == json!(["Short"]) {
        json!({"list": 2, "folders": [], "files": [file(1)], "shown": 1, "total": {"files": 1}})
    } else if head.contains("files/list") {
        let from = b["from"].as_u64().unwrap_or(0) as usize;
        json!({"list": 3, "from": from, "folders": [{"name": "Short", "files": 1}],
            "all_folders": 1, "shown": LONG, "total": {"files": LONG + 1},
            "files": (from..(from + 200).min(LONG)).map(file).collect::<Vec<_>>()})
    } else {
        json!({})
    };
    ("application/json", v.to_string().into_bytes())
}

fn alpd(path: &std::path::Path) {
    use gtk4::gdk_pixbuf::{Colorspace, Pixbuf};
    let _ = std::fs::remove_file(path);
    let l = std::os::unix::net::UnixListener::bind(path).unwrap();
    let photo = Pixbuf::new(Colorspace::Rgb, false, 8, 1440, 1920).unwrap();
    photo.fill(0x336699ff);
    let photo = photo.save_to_bufferv("png", &[]).unwrap();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let mut buf = vec![0u8; 1 << 16];
            let mut n = 0;
            // The head, and as much of a body as it says.
            let text = loop {
                n += match s.read(&mut buf[n..]) {
                    Ok(more) if more > 0 => more,
                    _ => break String::from_utf8_lossy(&buf[..n]).to_string(),
                };
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let long = (head.to_lowercase().split_once("content-length:"))
                    .and_then(|(_, r)| r.lines().next()?.trim().parse().ok())
                    .unwrap_or(0);
                if body.len() >= long {
                    break text;
                }
            };
            let (kind, body) = answer(&text, &photo);
            let _ = write!(
                s,
                "HTTP/1.1 200 X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(&body);
        }
    });
}

/// Any label under `w` that has `words`.
fn says(w: &gtk4::Widget, words: &str) -> bool {
    w.downcast_ref::<gtk4::Label>()
        .is_some_and(|l| l.text().contains(words))
        || w.tooltip_text().is_some_and(|t| t.contains(words))
        || std::iter::successors(w.first_child(), |c| c.next_sibling()).any(|c| says(&c, words))
}

pub fn run(base: &Ctx, win: &libadwaita::ApplicationWindow) {
    let path = std::env::temp_dir().join(format!("alp-finder-{}.sock", std::process::id()));
    alpd(&path);
    let mut ctx = base.clone();
    ctx.texts = Rc::new(
        alp_screen::i18n::Texts::from_json(include_str!("../../../../ui/live/i18n/en.json"))
            .unwrap(),
    );
    ctx.client = Arc::new(alp_screen::api::Client::unix(&path));
    let me = Finder::new(&ctx, Source::Files, |_| {});
    win.set_default_size(1366, 768);
    win.set_content(Some(&me.root));
    win.present();
    let root: gtk4::Widget = me.root.clone().upcast();

    // A folder of some thousand files, in icons and as a list: pages come as
    // they are needed, and the way back leads to where it was left.
    for look in [Look::Icons, Look::List] {
        me.look_as(look);
        me.open_path(Vec::new());
        spin(|| says(&root, "0.jpg"));
        let at = || me.leaf_at(0).unwrap().sheet.scroll.vadjustment();
        spin(|| at().upper() > 2.0 * at().page_size());
        let want = (at().upper() / 2.0).floor();
        at().set_value(want);
        let far = || me.top_item().filter(|i| *i > LONG / 3);
        spin(|| far().is_some_and(|i| says(&root, &format!("{i}.jpg"))));
        let left = far().unwrap_or_else(|| panic!("{look:?} is not long enough"));
        assert!(
            says(&root, &format!("{left}.jpg")),
            "{look:?}: no page {left}"
        );

        me.open_path(vec!["Short".into()]);
        spin(|| me.front().is_some_and(|l| l.items() == 1));
        spin(|| at().value() < 1.0);
        assert!(at().value() < 1.0, "a folder opens at its start");
        me.go_back(true);
        let row = me.columns_of_icons().max(1);
        let near = || me.top_item().is_some_and(|i| i.abs_diff(left) <= 2 * row);
        spin(near);
        assert!(near(), "{look:?}: {left}, back at {:?}", me.top_item());
        me.unmark();
    }

    // A small picture is kept at the size it shows, not at the photo's.
    let side: Rc<Cell<i32>> = Rc::default();
    let s = side.clone();
    let to = me.main.clone();
    small::show(&ctx, None, &json!({"gallery": "a"}), 168, &to, move |t| {
        s.set(t.width().max(t.height()));
    });
    spin(|| side.get() > 0);
    assert_eq!(side.get(), 168);

    // The Secret folder closes, also while alpd is still being asked:
    // no name stays on the page.
    me.turn(Source::Secret);
    me.look_as(Look::Columns);
    me.load();
    spin(|| says(&root, "Hidden trip"));
    assert!(says(&root, "Hidden trip"), "the folder is not shown");
    me.open_column(0, "Hidden trip");
    me.load();
    me.turn(Source::Files);
    let gone = Instant::now();
    spin(|| gone.elapsed().as_millis() > 500);
    assert!(!says(&root, "Hidden trip"), "a name stayed on the page");
    assert!(me.tops.borrow().is_empty() && me.marked.borrow().is_none());

    win.set_content(None::<&gtk4::Widget>);
    let _ = std::fs::remove_file(&path);
}
