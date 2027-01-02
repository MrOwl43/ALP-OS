// SPDX-License-Identifier: AGPL-3.0-or-later
//! The finder in a real window, against an alpd of this test: pages of a long
//! folder, the way back to where it was left, and nothing that stays when the
//! Secret folder closes.

use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use libadwaita::prelude::*;

use alp_screen::finder_view::{ALL, BIN};

use super::*;

fn spin(done: impl Fn() -> bool) {
    let c = glib::MainContext::default();
    let start = Instant::now();
    while !done() && start.elapsed().as_secs() < 5 {
        c.iteration(false);
    }
}

/// Times alpd was told to put files into the recycle bin.
static TRASHED: AtomicU32 = AtomicU32::new(0);

/// Files in the long folder.
const LONG: usize = 2500;

fn file(n: usize) -> Value {
    json!({"id": format!("{n:016x}"), "name": format!("{n}.jpg"), "kind": "photo",
        "size_bytes": 5, "day": "2026-12-12", "key": {"gallery": n.to_string()}})
}

/// What alpd says to one request.
fn answer(text: &str, photo: &[u8]) -> (&'static str, &'static str, Vec<u8>) {
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text, ""));
    if head.contains("small=1") {
        return ("200 X", "image/png", photo.to_vec());
    }
    let b: Value = serde_json::from_str(body).unwrap_or_default();
    let v = if head.contains("secret/list") {
        json!({"list": 1, "folders": [{"name": "Hidden trip", "files": 3}], "all_folders": 1,
            "files": [file(1)], "shown": 1, "total": {"files": 4}})
    } else if b["path"] == json!(["Broken"]) {
        return ("500 X", "application/json", error());
    } else if head.contains("files/chosen") {
        // Slower than a hand.
        std::thread::sleep(Duration::from_millis(300));
        json!({"files": 3, "bytes": 15, "kinds": {"photo": 3}, "favourites": 3})
    } else if head.contains("files/trash") {
        TRASHED.fetch_add(1, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(600));
        json!({"files": 1})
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
    ("200 X", "application/json", v.to_string().into_bytes())
}

fn error() -> Vec<u8> {
    br#"{"error": {"key": "x.broken", "message": "The disk does not answer."}}"#.to_vec()
}

fn alpd(path: &std::path::Path) {
    use gtk4::gdk_pixbuf::{Colorspace, Pixbuf};
    let _ = std::fs::remove_file(path);
    let l = std::os::unix::net::UnixListener::bind(path).unwrap();
    let photo = Pixbuf::new(Colorspace::Rgb, false, 8, 1440, 1920).unwrap();
    photo.fill(0x336699ff);
    let photo = photo.save_to_bufferv("png", &[]).unwrap();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let photo = photo.clone();
            std::thread::spawn(move || one(s, &photo));
        }
    });
}

/// One question, and its answer.
fn one(mut s: std::os::unix::net::UnixStream, photo: &[u8]) {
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
    let (code, kind, body) = answer(&text, photo);
    let _ = write!(
        s,
        "HTTP/1.1 {code}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(&body);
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
    let out: Rc<RefCell<Vec<Out>>> = Rc::default();
    let o = out.clone();
    let me = Finder::new(&ctx, Source::Files, move |x| o.borrow_mut().push(x));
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

    // A dialog of the checks before these would keep the keyboard.
    while let Some(d) = win.visible_dialog() {
        d.force_close();
    }
    spin(|| win.visible_dialog().is_none());
    // The side menu is drawn anew for each place; the keyboard stays on it.
    for place in [BIN, ALL] {
        me.side.hold(place);
        me.press_place(place);
        assert_eq!(me.side.held().as_deref(), Some(place));
    }

    the_hands(&me, &root);

    // Export in the tools takes along what is marked.
    me.open_path(Vec::new());
    spin(|| me.front().is_some_and(|l| l.items() > 1));
    out.take();
    me.export();
    me.mark_one(0, 1);
    me.export();
    let one = json!([["+", format!("{:016x}", 0)]]);
    assert_eq!(out.take(), [Out::Export, Out::ExportThese(one)]);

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

    the_chooser(&ctx, win);
    win.set_content(None::<&gtk4::Widget>);
    let _ = std::fs::remove_file(&path);
}

/// What the hands do while alpd is slow or answers with an error.
fn the_hands(me: &Rc<Finder>, root: &gtk4::Widget) {
    use alp_screen::finder_view::menus::Act;
    let main = || me.main.visible_child_name().unwrap_or_default();
    me.look_as(Look::List);
    me.open_path(Vec::new());
    spin(|| me.front().is_some_and(|l| l.items() > 1));

    // The right arrow opens the marked folder.
    me.mark_one(0, 0);
    me.arrow(alp_screen::finder_view::rows::Go::Right, false);
    spin(|| me.front().is_some_and(|l| l.items() == 1));
    assert_eq!(me.state.borrow().path, ["Short"]);

    // An error is no empty archive, and no file of the place before stays.
    me.open_path(vec!["Broken".into()]);
    spin(|| says(root, "The disk does not answer."));
    assert!(says(root, "The disk does not answer."));
    assert!(!says(root, "Nothing here yet"));
    assert_eq!(main(), "empty");
    assert!(me.front().is_none());
    me.go_back(true);
    spin(|| main() == "files");
    assert_eq!(main(), "files");
    // Of a list that is there only what could not be done is said.
    me.failed(&ApiError {
        key: "x.not_now".into(),
        message: "Not now.".into(),
        ..ApiError::unreachable()
    });
    assert!(main() == "files" && says(root, "Not now."));

    // Letters that are typed stay when a list comes meanwhile.
    me.tools.search.set_text("bea");
    me.load();
    assert_eq!(me.tools.search.text(), "bea");
    me.search_for("");

    // A folder's menu knows what is in it, however slow alpd counts.
    me.open_path(Vec::new());
    spin(|| me.front().is_some_and(|l| l.items() > 1));
    me.mark_one(0, 0);
    let told: Rc<RefCell<Option<u64>>> = Rc::default();
    let t = told.clone();
    me.sure(move |me| {
        t.replace(Some(me.chosen().favourites));
    });
    assert!(told.borrow().is_none(), "before it was counted");
    spin(|| told.borrow().is_some());
    assert_eq!(*told.borrow(), Some(3));
    // Another click calls the menu off.
    me.mark_one(0, 0);
    let t = told.clone();
    me.sure(move |_| {
        t.take();
    });
    me.unmark();
    let now = Instant::now();
    spin(|| now.elapsed().as_millis() > 500);
    assert_eq!(*told.borrow(), Some(3));

    // Delete held down: one change, and the page says what it is at.
    me.mark_one(0, 1);
    for _ in 0..5 {
        me.act(Act::Trash);
    }
    spin(|| says(root, "Moving the files to the Recycle bin"));
    assert!(me.work.root.is_visible());
    spin(|| !me.working.get());
    assert_eq!(TRASHED.load(Ordering::Relaxed), 1);
    assert!(!me.work.root.is_visible());
    me.hush();
}

/// "Choose photos" has the demo's parts and no others.
fn the_chooser(ctx: &Ctx, win: &libadwaita::ApplicationWindow) {
    let out: Rc<RefCell<Vec<Out>>> = Rc::default();
    let o = out.clone();
    let me = Finder::new(ctx, Source::Photo, move |x| o.borrow_mut().push(x));
    win.set_content(Some(&me.root));
    me.open();
    let root: gtk4::Widget = me.root.clone().upcast();
    spin(|| says(&root, "0.jpg"));
    assert!(says(&root, "1 photo") && says(&root, "All photos"));
    for no in ["Gallery", "Columns", "Newest first", "Hide list", "Archive"] {
        assert!(!says(&root, no), "{no}");
    }
    assert!(!me.tools.way.is_visible() && !me.tools.filters.is_visible());
    // Two clicks open a folder and tick nothing; its way back leads up.
    me.tick(0, 0);
    me.untick_last();
    me.open_path(vec!["Short".into()]);
    spin(|| me.front().is_some_and(|l| l.items() == 1));
    assert!(me.none_picked() && says(&root, "Short"));
    me.look_as(Look::List);
    spin(|| says(&root, "2026-12-12"));
    assert!(says(&root, "2026-12-12"));
    me.go_above();
    assert!(me.state.borrow().path.is_empty());
}
