// SPDX-License-Identifier: AGPL-3.0-or-later
//! Files: the large preview (demo 0.29, like Quick Look on a Mac). Space
//! opens it on the chosen file; the arrows, the round buttons or a swipe
//! move to the file before or after; Space or Esc closes it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::files_view::{FileItem, FileType};
use alp_screen::import_view::size;
use gtk4::prelude::*;
use gtk4::{gdk, glib};
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::dialogs::Ctx;
use crate::style;

/// The largest picture asked for (as the single file page did).
const PICTURE_MAX: usize = 32 * 1024 * 1024;

/// Where the files are: inside the Secret folder or not, and the text of
/// the button for the file shown (none: no button).
pub struct Place<'a> {
    pub inside: bool,
    pub act: Option<&'a str>,
}

pub struct QuickLook {
    ctx: Ctx,
    dialog: adw::Dialog,
    files: Vec<FileItem>,
    at: Cell<usize>,
    /// Inside the Secret folder: its own view, and no Move button.
    inside: bool,
    title: gtk4::Label,
    count: gtk4::Label,
    stage: gtk4::Box,
    info: gtk4::Label,
    prev: gtk4::Button,
    next: gtk4::Button,
    act: gtk4::Button,
    /// Bumped for each file: a late picture of another one is dropped.
    seq: Cell<u32>,
    /// The page follows: the file now shown (its place in `files`).
    on_at: Box<dyn Fn(usize)>,
    /// Move to (or out of) the Secret folder, for the file shown.
    on_act: Box<dyn Fn(&FileItem)>,
}

/// Opens the preview on `files[at]` over `parent`.
pub fn show(
    ctx: &Ctx,
    parent: &impl IsA<gtk4::Widget>,
    files: Vec<FileItem>,
    at: usize,
    place: Place<'_>,
    on_at: impl Fn(usize) + 'static,
    on_act: impl Fn(&FileItem) + 'static,
) -> Option<Rc<QuickLook>> {
    if at >= files.len() {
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
    let bar = gtk4::Box::builder()
        .spacing(style::px(12))
        .css_classes(["ql-bar"])
        .build();
    bar.append(&close);
    bar.append(&title);
    bar.append(&count);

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
        .build();
    over.add_overlay(&prev);
    over.add_overlay(&next);

    let info = gtk4::Label::builder()
        .css_classes(["ql-info"])
        .wrap(true)
        .justify(gtk4::Justification::Center)
        .build();
    let act = gtk4::Button::builder()
        .css_classes(["ql-act"])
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
    foot.append(&info);
    foot.append(&act);
    foot.append(&hint);

    let body = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .css_classes(["ql"])
        .build();
    body.append(&bar);
    body.append(&over);
    body.append(&foot);
    let dialog = adw::Dialog::builder()
        .child(&body)
        .content_width(style::px(880))
        .content_height(style::px(590))
        .build();

    let me = Rc::new(QuickLook {
        ctx: ctx.clone(),
        dialog: dialog.clone(),
        files,
        at: Cell::new(at),
        inside: place.inside,
        title,
        count,
        stage,
        info,
        prev: prev.clone(),
        next: next.clone(),
        act: act.clone(),
        seq: Cell::new(0),
        on_at: Box::new(on_at),
        on_act: Box::new(on_act),
    });
    {
        let d = dialog.clone();
        close.connect_clicked(move |_| {
            d.close();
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
                let f = m.files[m.at.get()].clone();
                m.dialog.close();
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
            match key {
                gdk::Key::Right | gdk::Key::Down => m.step(1),
                gdk::Key::Left | gdk::Key::Up => m.step(-1),
                gdk::Key::space | gdk::Key::Escape | gdk::Key::Return | gdk::Key::KP_Enter => {
                    m.dialog.close();
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        dialog.add_controller(keys);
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
        // The dialog holds the only strong link once it is open.
        let keep = RefCell::new(Some(me.clone()));
        dialog.connect_closed(move |_| {
            keep.borrow_mut().take();
        });
    }
    me.draw();
    dialog.present(Some(parent));
    dialog.grab_focus();
    Some(me)
}

impl QuickLook {
    fn step(self: &Rc<Self>, by: isize) {
        let Some(n) = self.at.get().checked_add_signed(by) else {
            return;
        };
        if n >= self.files.len() {
            return;
        }
        self.at.set(n);
        (self.on_at)(n);
        self.draw();
    }

    fn draw(self: &Rc<Self>) {
        let n = self.at.get();
        let f = &self.files[n];
        let ctx = &self.ctx;
        let my = self.seq.get() + 1;
        self.seq.set(my);
        self.title.set_label(&f.name);
        self.dialog.set_title(&f.name);
        self.count.set_label(&ctx.fill(
            "files3.ql.count",
            &[
                ("n", &(n + 1).to_string()),
                ("all", &self.files.len().to_string()),
            ],
        ));
        self.prev.set_sensitive(n > 0);
        self.next.set_sensitive(n + 1 < self.files.len());
        self.act.set_sensitive(!f.key.is_null());
        let facts: Vec<String> = [
            ctx.t(f.kind.one_key()),
            if f.size_bytes > 0 {
                size(f.size_bytes)
            } else {
                String::new()
            },
            f.day.clone(),
            f.device.clone(),
        ]
        .into_iter()
        .filter(|w| !w.is_empty())
        .collect();
        self.info.set_label(&facts.join(" · "));
        while let Some(c) = self.stage.first_child() {
            self.stage.remove(&c);
        }
        let wait = gtk4::Spinner::builder()
            .spinning(true)
            .hexpand(true)
            .vexpand(true)
            .build();
        self.stage.append(&wait);
        let (key, inside, video, kind) = (
            f.key.clone(),
            self.inside,
            f.kind == FileType::Video,
            f.kind,
        );
        let spoken = f.name.clone();
        let me = Rc::downgrade(self);
        ctx.run(
            move |c| {
                if key.is_null() {
                    return None;
                }
                c.view_file(&key, PICTURE_MAX, inside).ok()
            },
            move |r| {
                let Some(me) = me.upgrade() else { return };
                if me.seq.get() != my {
                    return;
                }
                me.stage.remove(&wait);
                let shown: gtk4::Widget = match r {
                    Some((mime, bytes)) if mime.starts_with("text/") => {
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
                    Some((_, bytes)) => {
                        match gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)) {
                            Ok(t) => {
                                let p = gtk4::Picture::for_paintable(&t);
                                p.set_content_fit(gtk4::ContentFit::Contain);
                                p.set_hexpand(true);
                                p.set_vexpand(true);
                                p.add_css_class("ql-picture");
                                p.update_property(&[gtk4::accessible::Property::Label(&spoken)]);
                                if video {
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
                            Err(_) => me.no_picture(kind, "files.unreadable"),
                        }
                    }
                    None if me.inside => me.no_picture(kind, "secret.noview"),
                    None => me.no_picture(kind, "files3.noview"),
                };
                me.stage.append(&shown);
            },
        );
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
        let (id, tone) = crate::files3::icon_of(kind);
        let sign = crate::files3::drawn(id, 96, tone);
        sign.set_halign(gtk4::Align::Center);
        b.append(&sign);
        let l = style::text(&self.ctx.t(key), &["ql-hint"], false);
        l.set_halign(gtk4::Align::Center);
        b.append(&l);
        b.upcast()
    }
}
