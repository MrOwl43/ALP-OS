// SPDX-License-Identifier: AGPL-3.0-or-later
//! Files: the large preview (demo 0.29, like Quick Look on a Mac; demo 0.35
//! adds the information panel and video; demo 0.37 makes it a floating
//! window with a Full screen button, the information hidden at first; full screen gives the picture the whole screen). Space opens it on the chosen
//! file; the arrows, the round buttons or a swipe move to the file before
//! or after; Space or Esc closes it. Info or I shows or hides the
//! information; Enter plays or pauses a video.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use alp_screen::api::Client;
use alp_screen::files_view::{Facts, FileType, Info};
use alp_screen::finder_view::File;
use alp_screen::videorelay::Relay;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::Value;

use crate::dialogs::Ctx;
use crate::style;

/// The largest picture asked for (as the single file page did).
const PICTURE_MAX: usize = 32 * 1024 * 1024;
/// What alpd said of files, kept while the page is used.
const FACTS_KEPT: usize = 400;
/// The demo's pin for a place.
const PIN: &str = r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M12 2a7 7 0 0 0-7 7c0 5 7 13 7 13s7-8 7-13a7 7 0 0 0-7-7zm0 9.5A2.5 2.5 0 1 1 12 6.5a2.5 2.5 0 0 1 0 5z"/></svg>"#;

thread_local! {
    /// The information is hidden (Info or I); kept between previews, and
    /// hidden at first (demo 0.37).
    static INFO_OFF: Cell<bool> = const { Cell::new(true) };
    /// What the photo service read of each file, by its key.
    static FACTS: RefCell<HashMap<String, Facts>> = RefCell::default();
    /// The preview that is open now.
    static OPEN: RefCell<Weak<QuickLook>> = const { RefCell::new(Weak::new()) };
}

/// The waiting sign (owner, 2026-12-24: 85 % smaller; it filled the stage).
const WAIT: i32 = 64;
/// In full screen the bar and the arrows go after this long without the mouse.
const QUIET: std::time::Duration = std::time::Duration::from_secs(3);

/// The files to go through: how many, and each by its place. `None`: that
/// one is still on its way; [`more`] says when others came.
pub struct Files {
    pub count: usize,
    pub get: Box<dyn Fn(usize) -> Option<File>>,
}

/// Where the files are, and how the preview begins.
#[derive(Default)]
pub struct Place<'a> {
    /// Inside the Secret folder.
    pub inside: bool,
    /// On this disk, not in the archive.
    pub disk: Option<String>,
    /// The text of the button for the file shown (none: no button).
    pub act: Option<&'a str>,
    /// A video starts at once.
    pub play: bool,
    /// On the whole screen.
    pub full: bool,
    /// With its information.
    pub info: bool,
    /// The kind of each device.
    pub kinds: Vec<(String, String)>,
}

/// A video on the stage: the stream, and the relay it reads from.
struct Playing {
    media: gtk4::MediaFile,
    _relay: Relay,
}

pub struct QuickLook {
    ctx: Ctx,
    dialog: adw::Dialog,
    files: Files,
    at: Cell<usize>,
    /// The file shown waits for its page of the list.
    waits: Cell<bool>,
    /// Inside the Secret folder: its own view, and no Move button.
    inside: bool,
    disk: Option<String>,
    kinds: Vec<(String, String)>,
    title: gtk4::Label,
    count: gtk4::Label,
    stage: gtk4::Box,
    side: gtk4::ScrolledWindow,
    facts: gtk4::Box,
    info_btn: gtk4::Button,
    full_btn: gtk4::Button,
    /// The whole preview: in the dialog, or over the whole screen.
    body: gtk4::Box,
    /// The bar and, in full screen, the hint under it.
    top: gtk4::Box,
    main: gtk4::Box,
    over: gtk4::Overlay,
    foot: gtk4::Box,
    more: gtk4::MenuButton,
    /// Over the whole screen (Full screen).
    full: Cell<bool>,
    /// The dialog closes only because the preview goes to full screen.
    moving: Cell<bool>,
    /// The timer that hides the bar and the arrows in full screen.
    quiet: RefCell<Option<glib::SourceId>>,
    parent: gtk4::Widget,
    hint: gtk4::Label,
    prev: gtk4::Button,
    next: gtk4::Button,
    act: gtk4::Button,
    /// The only strong link to itself, while it is open.
    keep: RefCell<Option<Rc<QuickLook>>>,
    /// Told once the preview is gone.
    gone: RefCell<Option<Box<dyn Fn()>>>,
    /// The next video starts at once (Play video); then off.
    play: Cell<bool>,
    playing: RefCell<Option<Playing>>,
    /// Bumped for each file: a late picture of another one is dropped.
    seq: Cell<u32>,
    /// The page follows: the file now shown (its place in `files`).
    on_at: Box<dyn Fn(usize)>,
    /// Move to (or out of) the Secret folder, for the file shown.
    on_act: Box<dyn Fn(&File)>,
}

fn heading(words: &str) -> gtk4::Label {
    gtk4::Label::builder()
        .label(words.to_uppercase())
        .xalign(0.0)
        .css_classes(["files-sec"])
        .build()
}

/// The information about `f` (demo 0.35 `details`) into `holder`: at once
/// with what is known, again when alpd has said more.
pub(crate) fn info_into(
    ctx: &Ctx,
    holder: &gtk4::Box,
    f: &File,
    kind: Option<String>,
    inside: bool,
) {
    let id = f.key.to_string();
    let known = FACTS.with_borrow(|m| m.get(&id).cloned());
    draw_info(ctx, holder, f, kind.as_deref(), known.as_ref());
    if known.is_some() || inside || f.key.is_null() {
        return;
    }
    let (c, h, f, key) = (ctx.clone(), holder.clone(), f.clone(), f.key.clone());
    ctx.run(
        move |client: &Client| client.file_facts(&key).ok(),
        move |v: Option<Value>| {
            let Some(v) = v else { return };
            let facts = Facts::read(&v);
            FACTS.with_borrow_mut(|m| {
                if m.len() >= FACTS_KEPT {
                    m.clear();
                }
                m.insert(id, facts.clone());
            });
            if h.root().is_some() {
                draw_info(&c, &h, &f, kind.as_deref(), Some(&facts));
            }
        },
    );
}

fn draw_info(ctx: &Ctx, holder: &gtk4::Box, f: &File, kind: Option<&str>, facts: Option<&Facts>) {
    while let Some(c) = holder.first_child() {
        holder.remove(&c);
    }
    let info = Info::of(&ctx.texts, f, facts.unwrap_or(&Facts::default()), kind);
    let pairs = |rows: &[(String, String)]| {
        let g = gtk4::Grid::builder()
            .column_spacing(style::px(10))
            .row_spacing(style::px(3))
            .build();
        for (n, (k, v)) in rows.iter().enumerate() {
            let name = gtk4::Label::builder()
                .label(k)
                .xalign(0.0)
                .valign(gtk4::Align::Start)
                .css_classes(["files-key"])
                .build();
            let words = gtk4::Label::builder()
                .label(v)
                .xalign(1.0)
                .justify(gtk4::Justification::Right)
                .wrap(true)
                .wrap_mode(gtk4::pango::WrapMode::WordChar)
                .hexpand(true)
                .halign(gtk4::Align::End)
                .build();
            g.attach(&name, 0, n as i32, 1, 1);
            g.attach(&words, 1, n as i32, 1, 1);
        }
        g
    };
    holder.append(&heading(&ctx.t("files3.info.details")));
    holder.append(&pairs(&info.details));
    if !info.device.is_empty() {
        holder.append(&heading(&ctx.t("files3.info.device")));
        holder.append(&pairs(&info.device));
    }
    holder.append(&heading(&ctx.t("files3.info.location")));
    match &info.place {
        Some(p) => {
            let row = gtk4::Box::builder().spacing(style::px(6)).build();
            let pin = gtk4::Image::new();
            style::paint_drawing(&pin, PIN, 16, "#e5484d");
            row.append(&pin);
            row.append(&style::text(p, &[], false));
            holder.append(&row);
        }
        None => holder.append(&style::text(
            &ctx.t("files3.info.noplace"),
            &["files-none"],
            false,
        )),
    }
    holder.append(&heading(&ctx.t("files3.info.archive")));
    let path = style::text(&info.path, &[], false);
    path.set_max_width_chars(-1);
    holder.append(&path);
}

/// The names of a file's folders and its own, on a disk.
fn names(key: &Value) -> Vec<String> {
    (key["at"].as_array().into_iter().flatten())
        .filter_map(|n| n.as_str().map(str::to_string))
        .collect()
}

/// The screen locks, or something opens over the pages: a preview in full
/// screen is no dialog, so it is taken away here.
pub fn forget_full() {
    if let Some(m) = OPEN.with_borrow(Weak::upgrade)
        && m.full.get()
    {
        m.close();
    }
}

/// Takes the preview away at once, in its window or in full screen (the
/// Secret folder locks).
pub fn forget() {
    forget_full();
    if let Some(m) = OPEN.with_borrow(Weak::upgrade) {
        m.dialog.force_close();
    }
}

/// Opens the preview on `files[at]` over `parent`.
pub fn show(
    ctx: &Ctx,
    parent: &impl IsA<gtk4::Widget>,
    files: Files,
    at: usize,
    place: Place<'_>,
    on_at: impl Fn(usize) + 'static,
    on_act: impl Fn(&File) + 'static,
) -> Option<Rc<QuickLook>> {
    if at >= files.count {
        return None;
    }
    let close = gtk4::Button::builder()
        .label("×")
        .css_classes(["ql-close"])
        .valign(gtk4::Align::Center)
        .build();
    style::name(&close, &ctx.t("files3.ql.close"));
    let title = gtk4::Label::builder()
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::Middle)
        .css_classes(["ql-title"])
        .build();
    let count = gtk4::Label::builder()
        .css_classes(["ql-count"])
        .xalign(1.0)
        .width_chars(9)
        .build();
    let full_btn = gtk4::Button::builder()
        .label(ctx.t("files3.full"))
        .tooltip_text(ctx.t("files3.full"))
        .css_classes(["ql-info-btn"])
        .valign(gtk4::Align::Center)
        .build();
    let info_btn = gtk4::Button::builder()
        .label(ctx.t("files3.info"))
        .tooltip_text(ctx.t("files3.info.tip"))
        .css_classes(["ql-info-btn"])
        .valign(gtk4::Align::Center)
        .build();
    let bar = gtk4::Box::builder()
        .spacing(style::px(12))
        .css_classes(["ql-bar"])
        .build();
    bar.append(&close);
    bar.append(&title);
    bar.append(&count);
    bar.append(&full_btn);
    bar.append(&info_btn);
    // "Move to the Secret folder" is in a menu beside Info (owner,
    // 2026-12-24); inside the folder, its own button stays below.
    let more = gtk4::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(ctx.t("files3.ql.more"))
        .css_classes(["ql-more"])
        .valign(gtk4::Align::Center)
        .visible(place.act.is_some() && !place.inside)
        .build();
    more.update_property(&[gtk4::accessible::Property::Label(&ctx.t("files3.ql.more"))]);
    bar.append(&more);

    let stage = gtk4::Box::builder()
        .hexpand(true)
        .vexpand(true)
        .halign(gtk4::Align::Fill)
        .valign(gtk4::Align::Fill)
        .build();
    let nav = |label: &str, key: &str, at: gtk4::Align| {
        let b = gtk4::Button::builder()
            .label(label)
            .css_classes(["ql-nav"])
            .halign(at)
            .valign(gtk4::Align::Center)
            .build();
        style::name(&b, &ctx.t(key));
        b
    };
    let prev = nav("‹", "files3.ql.prev", gtk4::Align::Start);
    let next = nav("›", "files3.ql.next", gtk4::Align::End);
    let over = gtk4::Overlay::builder()
        .child(&stage)
        .css_classes(["ql-stage"])
        .hexpand(true)
        .build();
    over.add_overlay(&prev);
    over.add_overlay(&next);

    // The information panel at the right (demo 0.35 `qlside`).
    let facts = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(2))
        .build();
    // "Information" with its own × (demo 0.37).
    let side_head = gtk4::Box::builder().build();
    let head = heading(&ctx.t("files3.info.title"));
    head.set_margin_top(0);
    head.set_hexpand(true);
    head.set_valign(gtk4::Align::Center);
    side_head.append(&head);
    let side_close = gtk4::Button::builder()
        .label("×")
        .tooltip_text(ctx.t("files3.info.close"))
        .css_classes(["ql-side-close"])
        .valign(gtk4::Align::Center)
        .build();
    style::name(&side_close, &ctx.t("files3.info.close"));
    side_head.append(&side_close);
    let side_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    side_box.append(&side_head);
    side_box.append(&facts);
    let side = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .width_request(style::px(270))
        .child(&side_box)
        .css_classes(["ql-side"])
        .visible(!INFO_OFF.get())
        .build();
    let main = gtk4::Box::builder().vexpand(true).build();
    main.append(&over);
    main.append(&side);

    let act = gtk4::Button::builder()
        .css_classes([if place.inside { "ql-act" } else { "ql-item" }])
        .halign(gtk4::Align::Center)
        .visible(place.act.is_some())
        .build();
    if let Some(k) = place.act {
        act.set_label(&ctx.t(k));
    }
    let hint = gtk4::Label::builder()
        .label(ctx.t("files3.ql.hint"))
        .css_classes(["ql-hint"])
        .wrap(true)
        .justify(gtk4::Justification::Center)
        .build();
    let foot = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(4))
        .css_classes(["ql-foot"])
        .build();
    if place.inside {
        foot.append(&act);
    } else {
        let menu = gtk4::Popover::builder().child(&act).build();
        more.set_popover(Some(&menu));
    }
    foot.set_visible(place.inside && place.act.is_some());
    let top = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    top.append(&bar);
    top.append(&hint);

    let body = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .css_classes(["ql"])
        .build();
    body.append(&top);
    body.append(&main);
    body.append(&foot);
    let dialog = adw::Dialog::builder()
        .child(&body)
        .content_width(style::px(800))
        .content_height(style::px(560))
        .build();

    let me = Rc::new(QuickLook {
        ctx: ctx.clone(),
        dialog: dialog.clone(),
        files,
        at: Cell::new(at),
        waits: Cell::new(false),
        inside: place.inside,
        disk: place.disk,
        kinds: place.kinds,
        title,
        count,
        stage,
        side,
        facts,
        info_btn: info_btn.clone(),
        full_btn: full_btn.clone(),
        body: body.clone(),
        top,
        main,
        over: over.clone(),
        foot,
        more: more.clone(),
        full: Cell::new(false),
        moving: Cell::new(false),
        quiet: RefCell::new(None),
        parent: parent.clone().upcast(),
        hint,
        prev: prev.clone(),
        next: next.clone(),
        act: act.clone(),
        keep: RefCell::new(None),
        gone: RefCell::new(None),
        play: Cell::new(place.play),
        playing: RefCell::new(None),
        seq: Cell::new(0),
        on_at: Box::new(on_at),
        on_act: Box::new(on_act),
    });
    {
        let m = Rc::downgrade(&me);
        close.connect_clicked(move |_| {
            if let Some(m) = m.upgrade() {
                m.close();
            }
        });
        let m = Rc::downgrade(&me);
        side_close.connect_clicked(move |_| {
            if let Some(m) = m.upgrade() {
                m.toggle_info();
            }
        });
        let m = Rc::downgrade(&me);
        full_btn.connect_clicked(move |_| {
            if let Some(m) = m.upgrade() {
                m.toggle_full();
            }
        });
        let m = Rc::downgrade(&me);
        info_btn.connect_clicked(move |_| {
            if let Some(m) = m.upgrade() {
                m.toggle_info();
            }
        });
        let m = Rc::downgrade(&me);
        prev.connect_clicked(move |_| {
            if let Some(m) = m.upgrade() {
                m.step(-1);
            }
        });
        let m = Rc::downgrade(&me);
        next.connect_clicked(move |_| {
            if let Some(m) = m.upgrade() {
                m.step(1);
            }
        });
        let m = Rc::downgrade(&me);
        act.connect_clicked(move |_| {
            if let Some(m) = m.upgrade() {
                let Some(f) = (m.files.get)(m.at.get()) else {
                    return;
                };
                m.more.popdown();
                m.close();
                (m.on_act)(&f);
            }
        });
        // The keys: before the buttons in the dialog see them.
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let m = Rc::downgrade(&me);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(m) = m.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
                return glib::Propagation::Proceed;
            }
            m.wake();
            // The menu, and the button that opens it, have their own keys.
            let on_more = m
                .body
                .root()
                .and_then(|r| r.focus())
                .is_some_and(|f| f.is_ancestor(&m.more));
            let press = matches!(key, gdk::Key::space | gdk::Key::Return | gdk::Key::KP_Enter);
            if m.more.is_active() || (on_more && press) {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::Right | gdk::Key::Down => m.step(1),
                gdk::Key::Left | gdk::Key::Up => m.step(-1),
                gdk::Key::i | gdk::Key::I => m.toggle_info(),
                gdk::Key::Return | gdk::Key::KP_Enter if m.toggle_video() => {}
                gdk::Key::space | gdk::Key::Escape | gdk::Key::Return | gdk::Key::KP_Enter => {
                    m.close();
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        body.add_controller(keys);
        // The mouse moves: the bar and the arrows are back in full screen.
        let mouse = gtk4::EventControllerMotion::new();
        let m = Rc::downgrade(&me);
        let last = Cell::new((0.0, 0.0));
        mouse.connect_motion(move |_, x, y| {
            // GTK says "motion" also when only the page under it changed.
            if last.replace((x, y)) != (x, y)
                && let Some(m) = m.upgrade()
            {
                m.wake();
            }
        });
        body.add_controller(mouse);
        let tap = gtk4::GestureClick::new();
        tap.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let m = Rc::downgrade(&me);
        tap.connect_pressed(move |_, _, _, _| {
            if let Some(m) = m.upgrade() {
                m.wake();
            }
        });
        body.add_controller(tap);
        // A swipe on a touch screen.
        let swipe = gtk4::GestureSwipe::new();
        swipe.set_touch_only(true);
        let m = Rc::downgrade(&me);
        swipe.connect_swipe(move |_, vx, vy| {
            if let Some(m) = m.upgrade()
                && vx.abs() > 400.0
                && vx.abs() > vy.abs()
            {
                m.step(if vx < 0.0 { 1 } else { -1 });
            }
        });
        over.add_controller(swipe);
        // The dialog holds the only strong link once it is open; closed,
        // the video stops and its relay with it.
        // In full screen it holds that link too, until the preview closes.
        *me.keep.borrow_mut() = Some(me.clone());
        let m = Rc::downgrade(&me);
        dialog.connect_closed(move |_| {
            if let Some(m) = m.upgrade()
                && !m.moving.replace(false)
            {
                m.end();
            }
        });
    }
    OPEN.set(Rc::downgrade(&me));
    if place.info {
        INFO_OFF.set(false);
    }
    me.size();
    me.draw();
    dialog.present(Some(parent));
    dialog.grab_focus();
    if place.full {
        me.toggle_full();
    }
    Some(me)
}

/// More files of the list came: the one that is waited for may be there.
pub fn more() {
    if let Some(m) = OPEN.with_borrow(Weak::upgrade)
        && m.waits.get()
    {
        m.draw();
    }
}

/// Locking with a preview open (called by lockdown's one GTK test).
#[cfg(test)]
pub(crate) fn full_screen_goes_when_it_locks(ctx: &Ctx, win: &adw::ApplicationWindow) {
    let under = gtk4::Box::builder().build();
    let list = gtk4::Button::with_label("list");
    under.append(&list);
    let layer = gtk4::Overlay::builder().child(&under).build();
    win.set_content(Some(&layer));
    let wait = |ms: u64| {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < end {
            glib::MainContext::default().iteration(false);
        }
    };
    let open = || {
        let place = Place {
            inside: true,
            ..Place::default()
        };
        let files = Files {
            count: 2,
            get: Box::new(|_| {
                File::read(&serde_json::json!({"id": "1", "name": "a.jpg", "kind": "photo"}))
            }),
        };
        show(ctx, &list, files, 0, place, |_| {}, |_| {}).unwrap()
    };
    let gone = |weak: &Weak<QuickLook>, body: &gtk4::Box, what: &str| {
        assert!(body.parent().is_none_or(|p| p != layer), "{what}: covers");
        assert!(under.can_focus(), "{what}: the page takes no focus");
        wait(800);
        assert_eq!(win.dialogs().n_items(), 0, "{what}: a dialog stays");
        assert!(weak.upgrade().is_none(), "{what}: kept");
    };
    // Locked in full screen; right after Full screen; right after it went
    // back to its window; and in its window.
    for (what, presses, pause) in [
        ("full", 1, 800),
        ("just full", 1, 0),
        ("just back", 2, 0),
        ("window", 0, 800),
    ] {
        let q = open();
        wait(400);
        for _ in 0..presses {
            q.toggle_full();
        }
        wait(pause);
        assert_eq!(q.full.get(), presses == 1);
        let on_top = q.body.parent().is_some_and(|p| p == layer);
        assert_eq!(on_top, presses == 1);
        let (weak, body) = (Rc::downgrade(&q), q.body.clone());
        drop(q);
        crate::lockdown::forget_session(win);
        gone(&weak, &body, what);
    }
    // Only the Secret folder locks.
    for presses in [0, 1] {
        let q = open();
        wait(400);
        for _ in 0..presses {
            q.toggle_full();
        }
        let (weak, body) = (Rc::downgrade(&q), q.body.clone());
        drop(q);
        forget();
        gone(&weak, &body, "secret folder");
    }
}

impl QuickLook {
    fn step(self: &Rc<Self>, by: isize) {
        let Some(n) = self.at.get().checked_add_signed(by) else {
            return;
        };
        if n >= self.files.count {
            return;
        }
        self.at.set(n);
        (self.on_at)(n);
        self.draw();
    }

    fn toggle_info(&self) {
        INFO_OFF.set(!INFO_OFF.get());
        self.size();
    }

    /// Closes the preview, in its window or in full screen.
    fn close(&self) {
        if self.full.get() {
            self.uncover();
            // Back to the list, as after a dialog.
            self.parent.child_focus(gtk4::DirectionType::TabForward);
            self.end();
        } else {
            self.dialog.close();
        }
    }

    fn end(&self) {
        self.stop_video();
        let me = self.keep.borrow_mut().take();
        let gone = self.gone.borrow_mut().take();
        if let Some(f) = gone {
            f();
        }
        drop(me);
    }

    /// `f` runs once, when the preview is closed.
    pub fn when_gone(&self, f: impl Fn() + 'static) {
        self.gone.replace(Some(Box::new(f)));
    }

    /// The layer over the whole screen, and what is under it.
    fn layer(&self) -> Option<gtk4::Overlay> {
        self.parent
            .root()
            .and_downcast::<adw::ApplicationWindow>()?
            .content()
            .and_downcast()
    }

    /// A dialog always keeps a border around it, so in full screen the
    /// preview leaves it and covers the window itself: the picture has the
    /// whole screen, with the bar and the arrows over it.
    fn toggle_full(self: &Rc<Self>) {
        if self.moving.get() {
            return;
        }
        if self.full.get() {
            self.uncover();
            self.size();
            self.dialog.set_child(Some(&self.body));
            self.dialog.present(Some(&self.parent));
            self.dialog.grab_focus();
            return;
        }
        let Some(layer) = self.layer() else { return };
        self.full.set(true);
        self.moving.set(true);
        self.dialog.set_child(gtk4::Widget::NONE);
        self.dialog.force_close();
        self.body.remove(&self.top);
        self.top.set_valign(gtk4::Align::Start);
        self.over.add_overlay(&self.top);
        self.body.add_css_class("full");
        self.foot.set_visible(false);
        // Tab stays in the preview.
        if let Some(under) = layer.child() {
            under.set_can_focus(false);
        }
        layer.add_overlay(&self.body);
        self.size();
        self.full_btn.grab_focus();
        self.wake();
    }

    /// Off the whole screen, back in the shape for its window.
    fn uncover(&self) {
        self.full.set(false);
        if let Some(t) = self.quiet.take() {
            t.remove();
        }
        self.calm(false);
        if let Some(layer) = self.body.parent().and_downcast::<gtk4::Overlay>() {
            layer.remove_overlay(&self.body);
            if let Some(under) = layer.child() {
                under.set_can_focus(true);
            }
        }
        self.over.remove_overlay(&self.top);
        self.top.set_valign(gtk4::Align::Fill);
        self.body.insert_child_after(&self.top, gtk4::Widget::NONE);
        self.body.remove_css_class("full");
        self.foot.set_visible(self.inside && self.act.is_visible());
    }

    /// Shows the bar and the arrows in full screen, and hides them again
    /// after a while, so that nothing stands on the picture.
    fn wake(self: &Rc<Self>) {
        if !self.full.get() {
            return;
        }
        self.calm(false);
        if let Some(t) = self.quiet.take() {
            t.remove();
        }
        let m = Rc::downgrade(self);
        self.quiet
            .replace(Some(glib::timeout_add_local(QUIET, move || {
                let Some(m) = m.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if m.more.is_active() {
                    return glib::ControlFlow::Continue;
                }
                m.quiet.take();
                m.calm(true);
                glib::ControlFlow::Break
            })));
    }

    fn calm(&self, on: bool) {
        for w in [
            self.top.upcast_ref::<gtk4::Widget>(),
            self.prev.upcast_ref(),
            self.next.upcast_ref(),
        ] {
            // A tap that brings them back must not press one of them.
            w.set_can_target(!on);
            if on {
                w.add_css_class("calm");
            } else {
                w.remove_css_class("calm");
            }
        }
        self.main
            .set_cursor_from_name(if on { Some("none") } else { None });
    }

    /// The window's size: medium, or wider with the information; the hint
    /// only in full screen (demo 0.37).
    fn size(&self) {
        let info = !INFO_OFF.get();
        self.side.set_visible(info);
        if info {
            self.info_btn.add_css_class("on");
        } else {
            self.info_btn.remove_css_class("on");
        }
        let full = self.full.get();
        if full {
            self.full_btn.add_css_class("on");
        } else {
            self.full_btn.remove_css_class("on");
        }
        self.hint.set_visible(full);
        self.dialog
            .set_content_width(style::px(if info { 1080 } else { 800 }));
        self.dialog.set_content_height(style::px(560));
    }

    /// Enter on a video: play or pause. `false`: no video is shown.
    fn toggle_video(&self) -> bool {
        let media = self.playing.borrow().as_ref().map(|p| p.media.clone());
        match media {
            Some(m) => {
                m.set_playing(!m.is_playing());
                true
            }
            None => false,
        }
    }

    fn stop_video(&self) {
        let p = self.playing.borrow_mut().take();
        if let Some(p) = p {
            p.media.set_playing(false);
            p.media.clear();
        }
    }

    fn draw(self: &Rc<Self>) {
        let n = self.at.get();
        let ctx = &self.ctx;
        let my = self.seq.get() + 1;
        self.seq.set(my);
        self.stop_video();
        self.count.set_label(&ctx.fill(
            "files3.ql.count",
            &[
                ("n", &(n + 1).to_string()),
                ("all", &self.files.count.to_string()),
            ],
        ));
        self.prev.set_sensitive(n > 0);
        self.next.set_sensitive(n + 1 < self.files.count);
        while let Some(c) = self.stage.first_child() {
            self.stage.remove(&c);
        }
        let file = (self.files.get)(n);
        self.waits.set(file.is_none());
        let wait = gtk4::Spinner::builder()
            .spinning(true)
            .width_request(style::px(WAIT))
            .height_request(style::px(WAIT))
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .hexpand(true)
            .vexpand(true)
            .build();
        let Some(f) = file else {
            self.title.set_label("");
            self.act.set_sensitive(false);
            self.stage.append(&wait);
            return;
        };
        let f = &f;
        self.title.set_label(&f.name);
        self.dialog.set_title(&f.name);
        self.act.set_sensitive(!f.key.is_null());
        let kind = self
            .kinds
            .iter()
            .find(|(d, _)| *d == f.device)
            .map(|(_, k)| k.clone());
        // Nothing is read from a disk that is only looked at.
        let quiet = self.inside || self.disk.is_some();
        info_into(ctx, &self.facts, f, kind, quiet);
        let video = f.kind == FileType::Video;
        let playable = video && !self.inside;
        self.hint.set_label(&ctx.t(if playable {
            "files3.ql.hint.video"
        } else {
            "files3.ql.hint"
        }));
        let play = self.play.replace(false);
        if playable && let Some(v) = self.video(f, play) {
            self.stage.append(&v);
            return;
        }
        self.stage.append(&wait);
        let disk = self.disk.clone();
        let (key, inside, kind) = (f.key.clone(), self.inside, f.kind);
        let spoken = f.name.clone();
        let me = Rc::downgrade(self);
        ctx.run(
            move |c| {
                if key.is_null() {
                    return None;
                }
                let got = match &disk {
                    Some(d) => c.get_file(d, &names(&key), PICTURE_MAX),
                    None => c.view_file(&key, PICTURE_MAX, inside),
                };
                let (mime, bytes) = got.ok()?;
                // Unpacked here: a large photo takes a while.
                Some(if mime.starts_with("text/") {
                    (bytes, None)
                } else {
                    let t = gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes));
                    (Vec::new(), Some(t.ok()))
                })
            },
            move |r| {
                let Some(me) = me.upgrade() else { return };
                if me.seq.get() != my {
                    return;
                }
                me.stage.remove(&wait);
                let shown: gtk4::Widget = match r {
                    Some((bytes, None)) => {
                        let t = gtk4::Label::builder()
                            .label(String::from_utf8_lossy(&bytes).replace('\0', "\u{fffd}"))
                            .selectable(true)
                            .wrap(true)
                            .wrap_mode(gtk4::pango::WrapMode::WordChar)
                            .xalign(0.0)
                            .yalign(0.0)
                            .css_classes(["monospace", "ql-text"])
                            .build();
                        let s = style::scroll(&t);
                        s.set_hexpand(true);
                        s.set_vexpand(true);
                        s.upcast()
                    }
                    Some((_, Some(picture))) => {
                        match picture {
                            Some(t) => {
                                let p = gtk4::Picture::for_paintable(&t);
                                p.set_content_fit(gtk4::ContentFit::Contain);
                                p.set_hexpand(true);
                                p.set_vexpand(true);
                                p.add_css_class("ql-picture");
                                p.update_property(&[gtk4::accessible::Property::Label(&spoken)]);
                                if video {
                                    // Inside the Secret folder: a picture only.
                                    let b = gtk4::Box::builder()
                                        .orientation(gtk4::Orientation::Vertical)
                                        .spacing(style::px(8))
                                        .hexpand(true)
                                        .vexpand(true)
                                        .build();
                                    b.append(&p);
                                    b.append(&style::text(
                                        &me.ctx.t("files.novideo"),
                                        &["ql-hint"],
                                        false,
                                    ));
                                    b.upcast()
                                } else {
                                    p.upcast()
                                }
                            }
                            None => me.no_picture(kind, "files.unreadable"),
                        }
                    }
                    None if me.inside => me.no_picture(kind, "secret.noview"),
                    None => me.no_picture(kind, "files3.noview"),
                };
                me.stage.append(&shown);
            },
        );
    }

    /// The video `f`, played by GTK from the relay (`videorelay`); `play`:
    /// it starts at once. `None`: it cannot be played here.
    fn video(self: &Rc<Self>, f: &File, play: bool) -> Option<gtk4::Widget> {
        let q = match &self.disk {
            Some(d) => Client::file_query(d, &names(&f.key)),
            None => Client::play_query(&f.key)?,
        };
        let relay = match Relay::start(self.ctx.client.clone(), q) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("alp-screen: video: no relay: {}", e.kind());
                return None;
            }
        };
        let media = gtk4::MediaFile::for_file(&gio::File::for_uri(&relay.uri()));
        let video = gtk4::Video::builder()
            .media_stream(&media)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["ql-video"])
            .build();
        video.update_property(&[gtk4::accessible::Property::Label(&f.name)]);
        let (me, my, kind) = (Rc::downgrade(self), self.seq.get(), f.kind);
        media.connect_error_notify(move |m| {
            let Some(me) = me.upgrade() else { return };
            if me.seq.get() != my || m.error().is_none() {
                return;
            }
            // Never the address: only that it failed.
            eprintln!("alp-screen: video: GTK could not play it");
            me.stop_video();
            while let Some(c) = me.stage.first_child() {
                me.stage.remove(&c);
            }
            me.stage.append(&me.no_picture(kind, "files3.novideo"));
        });
        if play {
            media.play();
        }
        self.playing.replace(Some(Playing {
            media,
            _relay: relay,
        }));
        Some(video.upcast())
    }

    /// The file's sign, large, and why there is no picture.
    fn no_picture(&self, kind: FileType, key: &str) -> gtk4::Widget {
        let b = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(14))
            .hexpand(true)
            .vexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        let sign = crate::finder::kind_sign(kind, 96);
        sign.set_halign(gtk4::Align::Center);
        b.append(&sign);
        let l = style::text(&self.ctx.t(key), &["ql-hint"], false);
        l.set_halign(gtk4::Align::Center);
        b.append(&l);
        b.upcast()
    }
}
