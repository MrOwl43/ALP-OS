// SPDX-License-Identifier: AGPL-3.0-or-later
//! Every real setup page, keyboard only (owner, 0.2.95 laptop test). Tab and
//! the arrows are sent as the window's own "move-focus", which is what GTK
//! binds those keys to. Called from the one test that has a display.

use crate::dialogs::Ctx;
use crate::{keynav, style};
use alp_screen::model::setup::{PwPage, Step};
use gtk4::DirectionType as Dir;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use std::rc::Rc;

fn spin(ms: u64) {
    let c = gtk4::glib::MainContext::default();
    let start = std::time::Instant::now();
    while start.elapsed().as_millis() < u128::from(ms) {
        c.iteration(false);
    }
}

fn focus(win: &adw::ApplicationWindow) -> Option<gtk4::Widget> {
    gtk4::prelude::GtkWindowExt::focus(win)
}

fn press(win: &adw::ApplicationWindow, d: Dir) {
    win.emit_by_name::<()>("move-focus", &[&d]);
}

/// What a person calls it: its type and the first words inside.
fn name(w: &gtk4::Widget) -> String {
    fn words(w: &gtk4::Widget) -> Option<String> {
        if let Some(l) = w.downcast_ref::<gtk4::Label>().filter(|l| l.is_visible()) {
            return Some(l.label().chars().take(30).collect()).filter(|s: &String| !s.is_empty());
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            if let Some(s) = words(&x) {
                return Some(s);
            }
            c = x.next_sibling();
        }
        None
    }
    format!("{} '{}'", w.type_().name(), words(w).unwrap_or_default())
}

fn picture(win: &adw::ApplicationWindow) -> Vec<u8> {
    spin(40);
    let (w, h) = (win.width(), win.height());
    let snap = gtk4::Snapshot::new();
    gtk4::WidgetPaintable::new(Some(win)).snapshot(&snap, f64::from(w), f64::from(h));
    let node = snap.to_node().expect("nothing drawn");
    let tex = win
        .native()
        .unwrap()
        .renderer()
        .unwrap()
        .render_texture(&node, None);
    let stride = tex.width() as usize * 4;
    let mut out = vec![0; stride * tex.height() as usize];
    tex.download(&mut out, stride);
    out
}

/// Focus on `w` draws something that the same focus without the ring does
/// not. A field's ring shows with any focus, so it is compared with the
/// focus on `other`, unringed.
fn ringed(win: &adw::ApplicationWindow, w: &gtk4::Widget, other: &gtk4::Widget) -> bool {
    w.grab_focus();
    win.set_focus_visible(true);
    // Scrolled into view and drawn.
    spin(100);
    let with = picture(win);
    if w.is::<gtk4::Text>() {
        other.grab_focus();
    }
    win.set_focus_visible(false);
    let without = picture(win);
    win.set_focus_visible(true);
    with != without
}

fn row_of(w: &gtk4::Widget) -> Option<gtk4::ListBoxRow> {
    w.clone().downcast().ok()
}

/// Walks what `scope` shows now; what is wrong goes to `bad`.
/// The main buttons on view: what Enter is meant to press.
fn mains(w: &gtk4::Widget, out: &mut Vec<gtk4::Widget>) {
    if !w.is_mapped() || !w.is_sensitive() {
        return;
    }
    if w.is::<gtk4::Button>()
        && (w.has_css_class("suggested-action") || w.has_css_class("destructive-action"))
    {
        out.push(w.clone());
    }
    let mut c = w.first_child();
    while let Some(x) = c {
        mains(&x, out);
        c = x.next_sibling();
    }
}

fn walk(win: &adw::ApplicationWindow, page: &str, scope: &gtk4::Widget, bad: &mut Vec<String>) {
    spin(500);
    let start = focus(win);
    let mut all = Vec::new();
    keynav::reachable(scope, &mut all);
    let first = start.as_ref().map(name).unwrap_or_default();
    eprintln!("== {page}: {} controls, starts on {first}", all.len());
    if all.is_empty() {
        bad.push(format!("{page}: nothing to focus"));
        return;
    }
    match &start {
        None => bad.push(format!("{page}: no first focus")),
        Some(f) if f.has_css_class("destructive-action") || f.has_css_class("guarded") => {
            bad.push(format!("{page}: starts on a deleting button"))
        }
        _ => {}
    }
    for w in &all {
        eprintln!("     {}", name(w));
    }
    // Tab all the way round; arrows inside lists.
    let mut seen: Vec<gtk4::Widget> = Vec::new();
    gtk4::prelude::GtkWindowExt::set_focus(win, None::<&gtk4::Widget>);
    for _ in 0..all.len() * 3 + 10 {
        press(win, Dir::TabForward);
        match focus(win) {
            Some(f) if !seen.contains(&f) => seen.push(f),
            _ => {}
        }
    }
    // Reading order: after the one start of the round, never to something
    // wholly above the one before.
    let drawn: Vec<(f32, f32)> = seen
        .iter()
        .filter(|w| row_of(w).is_none())
        .filter_map(|w| w.compute_bounds(win))
        .map(|b| (b.y(), b.y() + b.height()))
        .collect();
    let ups = drawn.windows(2).filter(|p| p[1].1 <= p[0].0).count();
    if ups > 0 {
        let names: Vec<String> = seen.iter().map(name).collect();
        bad.push(format!("{page}: Tab goes back up: {names:?}"));
    }
    for r in seen.clone().iter().filter(|w| row_of(w).is_some()) {
        for d in [Dir::Down, Dir::Up] {
            r.grab_focus();
            for _ in 0..all.len() {
                press(win, d);
                if let Some(f) = focus(win)
                    && !seen.contains(&f)
                {
                    seen.push(f);
                }
            }
        }
    }
    let mut main = Vec::new();
    mains(scope, &mut main);
    for w in main.iter().filter(|w| !seen.contains(w)) {
        bad.push(format!("{page}: main button {} is not a stop", name(w)));
    }
    let back = keynav::way_back_of(scope);
    let shown = back.as_ref().map(|b| name(b.upcast_ref()));
    eprintln!("     way back: {shown:?}");
    // Pages where there is nothing to go back to, or the button says what
    // else it does (Skip, Cancel inside a dialog that Escape closes).
    let none = [
        "welcome",
        "wifi password",
        "recovery words",
        "phone [",
        "installed",
        "disk cards",
        "one disk",
    ];
    if back.is_none() && !none.iter().any(|n| page.starts_with(n)) {
        bad.push(format!("{page}: no Back for Escape"));
    }
    if back.is_some_and(|b| !seen.contains(b.upcast_ref())) {
        bad.push(format!("{page}: Back is never reached"));
    }
    for w in &all {
        if !seen.contains(w) {
            bad.push(format!("{page}: Tab and arrows never reach {}", name(w)));
        } else if !ringed(
            win,
            w,
            all.iter().find(|o| !o.is::<gtk4::Text>()).unwrap_or(w),
        ) {
            bad.push(format!(
                "{page}: no ring on {} {:?} mapped={} at {:?}",
                name(w),
                w.css_classes(),
                w.is_mapped(),
                w.compute_bounds(win)
                    .map(|b| (b.x(), b.y(), b.width(), b.height()))
            ));
        }
    }
}

/// Every text field of the page gets `text`.
fn type_in(stack: &gtk4::Stack, text: &str) {
    let mut all = Vec::new();
    keynav::reachable(&stack.visible_child().unwrap(), &mut all);
    for w in all {
        if let Some(t) = w.downcast_ref::<gtk4::Text>() {
            t.set_text(text);
        }
    }
}

fn disks() -> Value {
    json!({"disks": [
        {"name": "sda", "model": "Old disk", "size": "1 TB", "size_bytes": 1_000_000_000_000_u64,
         "transport": "sata", "internal": true, "usable": true, "roles": ["system", "data"], "contents": ["Windows"]},
        {"name": "sdb", "model": "USB disk", "size": "2 TB", "size_bytes": 2_000_000_000_000_u64,
         "transport": "usb", "internal": false, "usable": true, "roles": ["system", "data"], "contents": []},
    ]})
}

pub fn the_whole_setup_by_keyboard(old: &Ctx) {
    let _ = old;
    style::install(&style::Theme::DEFAULT);
    // The ring is compared at its end, not half way through its fade.
    let settings = gtk4::Settings::default().unwrap();
    let animated = settings.is_gtk_enable_animations();
    settings.set_gtk_enable_animations(false);
    let texts = Rc::new(
        alp_screen::i18n::Texts::from_json(include_str!("../../../ui/live/i18n/en.json")).unwrap(),
    );
    let client = std::sync::Arc::new(alp_screen::api::Client::unix("/nonexistent"));
    let (tx, _rx) = std::sync::mpsc::channel();
    let stack = gtk4::Stack::new();
    let over = gtk4::Overlay::new();
    over.set_child(Some(&stack));
    let win = adw::ApplicationWindow::builder()
        .content(&over)
        .default_width(1366)
        .default_height(768)
        .css_classes(["alp"])
        .build();
    stack.add_named(&gtk4::Label::new(None), Some("blank"));
    let open = Rc::new(std::cell::Cell::new(true));
    let ctx = Ctx {
        texts: texts.clone(),
        client: client.clone(),
        stack: stack.clone(),
        tx: tx.clone(),
        open_settings: Default::default(),
        local: Default::default(),
        note: Rc::new(style::Note::new("bad", "")),
        errs: Default::default(),
        open: open.clone(),
    };
    let setup = crate::setup::SetupUi::new(
        texts.clone(),
        client.clone(),
        tx.clone(),
        &stack,
        open.clone(),
    );
    let inst = crate::install::InstallUi::new(texts.clone(), client.clone(), tx.clone(), &stack);
    let where_ = crate::where_page::WhereUi::new(
        texts.clone(),
        client.clone(),
        tx.clone(),
        &stack,
        setup.setup_pw.clone(),
    );
    let pair = crate::pairing::PairUi::new(
        texts.clone(),
        client.clone(),
        tx.clone(),
        &stack,
        ctx.open.clone(),
    );
    let start = crate::welcome::StartUi::new(texts.clone(), client.clone(), tx.clone(), &stack);
    start.set_ctx(ctx.clone());
    win.present();
    keynav::watch(&win, &over, &stack);
    let mut bad = Vec::new();
    let page = |label: &str, bad: &mut Vec<String>| {
        spin(400);
        let p = stack.visible_child().unwrap();
        let shown = stack.visible_child_name().unwrap_or_default();
        walk(&win, &format!("{label} [{shown}]"), &p, bad);
    };

    let state = json!({"network": {"online": false, "wifi_present": true}});
    start.update(&state);
    start.show();
    page("welcome", &mut bad);

    start.open_network(false);
    start.handle(crate::welcome::StartMsg::Networks(Ok(json!({"networks": [
        {"ssid": "Home", "security": "psk", "signal": 4},
        {"ssid": "Cafe", "security": "open", "signal": 2},
    ]}))));
    page("network", &mut bad);
    // The Wi-Fi password: Enter on the first network.
    let row = {
        let mut all = Vec::new();
        keynav::reachable(&stack.visible_child().unwrap(), &mut all);
        all.into_iter().find(|w| name(w).contains("Home"))
    };
    match row {
        Some(r) => {
            r.grab_focus();
            r.activate();
            spin(600);
            match win.visible_dialog() {
                Some(d) => {
                    walk(&win, "wifi password", d.upcast_ref(), &mut bad);
                    d.force_close();
                    spin(600);
                }
                None => bad.push("network: Enter on a network opens nothing".into()),
            }
        }
        None => bad.push("network: the network row cannot be focused".into()),
    }

    start.open_zone(false);
    page("time zone", &mut bad);
    start.test_zone_by_keyboard();
    crate::welcome::test_saved_network(&texts);

    inst.open_setup();
    inst.handle(crate::install::InstallMsg::Disks(
        inst.asked_disks(),
        Ok(disks()),
    ));
    page("where ALP-OS lives", &mut bad);

    let plan = json!({
        "erases": [{"name": "sda", "model": "Old disk", "size": "1 TB", "contents": ["Windows"]}],
        "confirm_token": "t", "strong_warning": true,
        "pool": {"usable": "1 TB", "protection": "single"},
    });
    // Two choices, one after the other: the first one's answer comes late
    // and must not ask to erase the first one's disk.
    let (first, last) = (inst.new_plan(), inst.new_plan());
    inst.handle(crate::install::InstallMsg::Plan(first, Ok(plan.clone())));
    assert_eq!(stack.visible_child_name().as_deref(), Some("install"));
    inst.handle(crate::install::InstallMsg::Plan(last, Ok(plan)));
    assert_eq!(
        stack.visible_child_name().as_deref(),
        Some("install-confirm")
    );
    page("erase confirmation", &mut bad);

    where_.show_pre(false);
    where_.handle(crate::where_page::WhereMsg::Disks(
        where_.look_now(),
        Ok(disks()),
    ));
    where_.handle(crate::where_page::WhereMsg::Places(
        where_.look_now(),
        Ok(json!({"candidates": [
            {"partuuid": "p1", "disk": "sdb", "label": "Photos", "disk_model": "USB disk",
             "fs": "ext4", "size_bytes": 2_000_000_000_000_u64, "free_bytes": 1_000_000_000_000_u64,
             "usable": true},
        ]})),
    ));
    page("photo disk", &mut bad);

    for (label, p) in [
        ("name", PwPage::Name),
        ("password", PwPage::Password),
        ("encrypt or keep open", PwPage::Protect),
        ("ready to set up", PwPage::Summary),
    ] {
        setup.test_show(p);
        page(label, &mut bad);
        if p == PwPage::Password {
            type_in(&stack, "correct horse battery");
            page("password, typed", &mut bad);
        }
    }

    setup.show(Some(&Step::Recovery));
    page("recovery words, before", &mut bad);
    let words: Vec<String> = (1..=15).map(|i| format!("word{i}")).collect();
    setup.handle(crate::setup::SetupMsg::RecoveryMade(Ok(
        json!({"words": words, "check": [3, 7, 11]}),
    )));
    page("recovery words", &mut bad);
    // Enter on the focused button ("I saved them") leads to the check.
    if let Some(f) = focus(&win) {
        f.activate();
    }
    page("three-word check", &mut bad);
    type_in(&stack, "word");
    page("three-word check, typed", &mut bad);

    setup.show(Some(&Step::Phone));
    page("phone", &mut bad);
    pair.open();
    page("phone pairing", &mut bad);
    // show() keeps an open pairing page.
    stack.set_visible_child_name("blank");
    setup.show(Some(&Step::Installed));
    page("installed, restart", &mut bad);

    // The delete wizard over the real disk cards: every step, and the
    // cards behind it never take the keyboard.
    let cards =
        crate::disk_page::DiskPage::embedded(texts.clone(), Rc::new(|_: &str, _: &Value| {}));
    // In a page that scrolls, as in `install.rs`.
    let scroll = gtk4::ScrolledWindow::builder()
        .child(&cards.root)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .build();
    stack.add_named(&scroll, Some("cards"));
    cards.set_host(&over);
    let of = alp_screen::disk_cards::Page::FullArchive;
    cards.show_cards(
        alp_screen::disk_cards::cards(&alp_screen::disk_cards::sample(), of),
        of,
    );
    stack.set_visible_child_name("cards");
    page("disk cards", &mut bad);
    let deleting = {
        let mut all = Vec::new();
        keynav::reachable(cards.root.upcast_ref(), &mut all);
        all.into_iter()
            .filter(|w| w.has_css_class("destructive-action"))
            .find_map(|w| w.downcast::<gtk4::Button>().ok())
    };
    match deleting {
        None => bad.push("disk cards: no deleting button to open the wizard".into()),
        Some(b) => {
            b.emit_clicked();
            for step in 1..=5 {
                spin(500);
                let Some(shade) = over.last_child().filter(|s| *s != stack) else {
                    break;
                };
                walk(
                    &win,
                    &format!("delete wizard, step {step}"),
                    &shade,
                    &mut bad,
                );
                // Tab all the way round stays on the wizard.
                for _ in 0..12 {
                    press(&win, Dir::TabForward);
                    if let Some(f) = focus(&win)
                        && !f.is_ancestor(&shade)
                    {
                        bad.push(format!("delete wizard: Tab reaches {} behind it", name(&f)));
                        break;
                    }
                }
                // On: tick every box, press the forward button.
                let mut all = Vec::new();
                keynav::reachable(&shade, &mut all);
                for c in all
                    .iter()
                    .filter_map(|w| w.downcast_ref::<gtk4::CheckButton>())
                {
                    c.set_active(true);
                }
                spin(200);
                let mut all = Vec::new();
                keynav::reachable(&shade, &mut all);
                let on = all
                    .iter()
                    .filter_map(|w| w.downcast_ref::<gtk4::Button>())
                    .find(|b| {
                        b.has_css_class("destructive-action") || b.has_css_class("suggested-action")
                    });
                match on {
                    Some(b) => b.emit_clicked(),
                    None => break,
                }
            }
        }
    }

    // A broken disk: "Go on with one hard disk for now" by keyboard, up to
    // the password.
    let second = crate::disk::add_disk::AddDisk::new(&ctx);
    stack.add_named(&second.offer, Some("broken disk"));
    second.update(
        &json!({"archive": {"state": "open", "add_disk_refused": null, "adding": null,
        "replaces": "Old disk", "replaces_part": "u-1"}}),
    );
    stack.set_visible_child_name("broken disk");
    spin(500);
    if !alp_screen::awaiting::REPLACE_DISK {
        // Not approved yet: neither the row nor its buttons are there.
        assert!(!second.offer.is_visible(), "a screen that waits is shown");
        assert!(!second.refused.is_visible());
        assert!(bad.is_empty(), "keyboard walk:\n{}", bad.join("\n"));
        return;
    }
    let mut all = Vec::new();
    keynav::reachable(second.offer.upcast_ref(), &mut all);
    gtk4::prelude::GtkWindowExt::set_focus(&win, None::<&gtk4::Widget>);
    let on_it = (0..all.len() * 3 + 10).any(|_| {
        press(&win, Dir::TabForward);
        focus(&win).is_some_and(|f| f.is::<gtk4::Button>() && name(&f).contains("Go on with one"))
    });
    if on_it {
        focus(&win).unwrap().activate();
        spin(600);
    }
    match win.visible_dialog() {
        None => bad.push("broken disk: Tab and Enter do not open the question".into()),
        Some(d) => {
            walk(&win, "one disk, question", d.upcast_ref(), &mut bad);
            let mut all = Vec::new();
            keynav::reachable(d.upcast_ref(), &mut all);
            if let Some(b) = all.iter().find(|w| name(w).contains("Go on with one")) {
                b.activate();
            }
            spin(1000);
            match win.visible_dialog().filter(|p| *p != d) {
                Some(p) => walk(&win, "one disk, password", p.upcast_ref(), &mut bad),
                None => bad.push("one disk: Enter does not lead to the password".into()),
            }
        }
    }

    win.close();
    settings.set_gtk_enable_animations(animated);

    assert!(bad.is_empty(), "keyboard walk:\n{}", bad.join("\n"));
}
