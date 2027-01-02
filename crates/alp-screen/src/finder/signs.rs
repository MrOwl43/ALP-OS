// SPDX-License-Identifier: AGPL-3.0-or-later
//! The finder's own signs (demo 0.70): lines in the colour of the words
//! beside them, in any state of a button, and two pictures in colours of
//! their own, the folder and the recycle bin.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, glib, graphene, gsk};

use crate::style;

/// Each sign as the lines of a 24 x 24 drawing.
#[rustfmt::skip]
const SIGNS: &[(&str, &str)] = &[
    ("all", "M4 7h16M4 7v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7M4 7l2-3h12l2 3"),
    ("archive", "M3 4h18v4H3zM5 8v12h14V8M9.500 12h5"),
    ("bin", "M5 7h14M9 7V4h6v3M7 7l1 13h8l1-13"),
    ("camera", "M3 8a2 2 0 0 1 2-2h2.500L9 4h6l1.500 2H19a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM8.5 12.5a3.5 3.5 0 1 0 7 0a3.5 3.5 0 1 0 -7 0z"),
    ("card", "M7 3h10a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V6zM9 4v4M12 4v4M15 4v4"),
    ("check", "M5 12.500l4.500 4.500L19 7.500"),
    ("close", "M6 6l12 12M18 6L6 18"),
    ("columns", "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2zM9 4v16M15 4v16"),
    ("document", "M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6"),
    ("dots", "M3.7 12a1.3 1.3 0 1 0 2.6 0a1.3 1.3 0 1 0 -2.6 0zM10.7 12a1.3 1.3 0 1 0 2.6 0a1.3 1.3 0 1 0 -2.6 0zM17.7 12a1.3 1.3 0 1 0 2.6 0a1.3 1.3 0 1 0 -2.6 0z"),
    ("down", "M12 5v14M6 13l6 6 6-6"),
    ("edit", "M4 20l1-4L16 5l3 3L8 19z"),
    ("eject", "M5 14l7-8 7 8zM5 18.500h14"),
    ("expand", "M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"),
    ("export", "M12 16V5M7 9l5-5 5 5M4 20h16"),
    ("eye", "M2.500 12S6 5.500 12 5.500 21.500 12 21.500 12 18 18.500 12 18.500 2.500 12 2.500 12zM9.2 12a2.8 2.8 0 1 0 5.6 0a2.8 2.8 0 1 0 -5.6 0z"),
    ("folder", "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"),
    ("gallery", "M4.5 4h5a1.5 1.5 0 0 1 1.5 1.5v4a1.5 1.5 0 0 1 -1.5 1.5h-5a1.5 1.5 0 0 1 -1.5 -1.5v-4a1.5 1.5 0 0 1 1.5 -1.5zM14.5 4h5a1.5 1.5 0 0 1 1.5 1.5v7a1.5 1.5 0 0 1 -1.5 1.5h-5a1.5 1.5 0 0 1 -1.5 -1.5v-7a1.5 1.5 0 0 1 1.5 -1.5zM4.5 13h5a1.5 1.5 0 0 1 1.5 1.5v4a1.5 1.5 0 0 1 -1.5 1.5h-5a1.5 1.5 0 0 1 -1.5 -1.5v-4a1.5 1.5 0 0 1 1.5 -1.5zM14.5 16h5a1.5 1.5 0 0 1 1.5 1.5v1a1.5 1.5 0 0 1 -1.5 1.5h-5a1.5 1.5 0 0 1 -1.5 -1.5v-1a1.5 1.5 0 0 1 1.5 -1.5z"),
    ("icons", "M5 4h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1zM15 4h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1zM5 14h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1zM15 14h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1z"),
    ("import", "M12 4v11M7 11l5 5 5-5M4 20h16"),
    ("info", "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0zM12 11v6M12 7.500v.1"),
    ("laptop", "M6.5 5h11a1.5 1.5 0 0 1 1.5 1.5v7a1.5 1.5 0 0 1 -1.5 1.5h-11a1.5 1.5 0 0 1 -1.5 -1.5v-7a1.5 1.5 0 0 1 1.5 -1.5zM2.500 19h19"),
    ("left", "M15 5l-7 7 7 7"),
    ("list", "M4 6h16M4 12h16M4 18h16"),
    ("lock", "M7 10h10a2 2 0 0 1 2 2v6a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-6a2 2 0 0 1 2 -2zM8 10V7a4 4 0 0 1 8 0v3"),
    ("phone", "M9.2 2.5h5.6a2.2 2.2 0 0 1 2.2 2.2v14.6a2.2 2.2 0 0 1 -2.2 2.2h-5.6a2.2 2.2 0 0 1 -2.2 -2.2v-14.6a2.2 2.2 0 0 1 2.2 -2.2zM11 18.500h2"),
    ("picture", "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2zM7 9.5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0 -3 0zM4 18l5-5 3 3 4-5 5 6"),
    ("plus", "M12 5v14M5 12h14"),
    ("restore", "M9 7H15a5 5 0 0 1 0 10H8M9 7l3.500-3.500M9 7l3.500 3.500"),
    ("right", "M9 5l7 7-7 7"),
    ("search", "M4.5 11a6.5 6.5 0 1 0 13 0a6.5 6.5 0 1 0 -13 0zM16 16l5 5"),
    ("shield", "M12 3l8 3v6c0 5-3.500 8-8 9-4.500-1-8-4-8-9V6zM8.500 12l2.500 2.500 4.500-5"),
    ("spark", "M12 3l1.800 5.200L19 10l-5.200 1.800L12 17l-1.800-5.200L5 10l5.200-1.800zM19 16l.8 2.200L22 19l-2.200.8L19 22l-.8-2.200L16 19l2.200-.8z"),
    ("ssd", "M6.5 3h11a2.5 2.5 0 0 1 2.5 2.5v13a2.5 2.5 0 0 1 -2.5 2.5h-11a2.5 2.5 0 0 1 -2.5 -2.5v-13a2.5 2.5 0 0 1 2.5 -2.5zM8 7h8M8 17h3M15 17a1 1 0 1 0 2 0a1 1 0 1 0 -2 0z"),
    ("star", "M12 3.500l2.600 5.400 5.900.8-4.300 4.100 1 5.900-5.200-2.800-5.200 2.800 1-5.900L3.500 9.700l5.900-.8z"),
    ("tag", "M3 12V4h8l10 10-8 8zM6.3 8.5a1.2 1.2 0 1 0 2.4 0a1.2 1.2 0 1 0 -2.4 0z"),
    ("text", "M5 6h14M12 6v13"),
    ("tune", "M4 7h9M19 7h1M4 17h1M11 17h9M13.5 7a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0 -5 0zM5.5 17a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0 -5 0z"),
    ("up", "M12 19V5M6 11l6-6 6 6"),
    ("usb", "M10 9h4a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-4a2 2 0 0 1 -2 -2v-8a2 2 0 0 1 2 -2zM9.500 9V3h5v6M11.500 5.500v.1M13 5.500v.1"),
    ("video", "M5 5h9a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-9a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2zM16 10l5-3v10l-5-3"),
    ("wallpaper", "M5 4h14a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-8a2 2 0 0 1 2 -2zM9 20h6M12 16v4M6 13l4-4 3 3 2-2 3 3"),
];

const FOLDER: &str = r##"<svg viewBox="0 0 64 52" width="64" height="52" xmlns="http://www.w3.org/2000/svg"><path d="M4 10a5 5 0 0 1 5-5h14l6 6h26a5 5 0 0 1 5 5v4H4z" fill="#3a8fd6"/><rect x="4" y="15" width="56" height="33" rx="5" fill="#62b0ee"/><path d="M4 21a5 5 0 0 1 5-5h46a5 5 0 0 1 5 5" stroke="#9bd0f8" fill="none" stroke-width="1.5"/></svg>"##;
const BIN: &str = r##"<svg viewBox="0 0 64 64" width="64" height="64" xmlns="http://www.w3.org/2000/svg"><path d="M14 20h36l-3 35a5 5 0 0 1-5 4.600H22a5 5 0 0 1-5-4.600Z" fill="#8fa3a8"/><path d="M14 20h36l-.6 7H14.600Z" fill="#768b91"/><path d="M25 31v20M32 31v20M39 31v20" stroke="#e6eef0" stroke-width="3" stroke-linecap="round"/><path d="M26 11V9a3 3 0 0 1 3-3h6a3 3 0 0 1 3 3v2" fill="none" stroke="#768b91" stroke-width="3.5"/><rect x="9" y="11" width="46" height="8" rx="4" fill="#a9bbbf"/></svg>"##;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Sign {
        pub path: OnceCell<gsk::Path>,
        pub filled: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Sign {
        const NAME: &'static str = "AlpFinderSign";
        type Type = super::Sign;
        type Interfaces = (gdk::Paintable, gtk4::SymbolicPaintable);
    }

    impl ObjectImpl for Sign {}

    impl PaintableImpl for Sign {
        fn intrinsic_width(&self) -> i32 {
            24
        }
        fn intrinsic_height(&self) -> i32 {
            24
        }
        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            self.snapshot_symbolic(snapshot, width, height, &[]);
        }
    }

    impl SymbolicPaintableImpl for Sign {
        fn snapshot_symbolic(
            &self,
            snapshot: &gdk::Snapshot,
            width: f64,
            height: f64,
            colors: &[gdk::RGBA],
        ) {
            let (Some(s), Some(path)) =
                (snapshot.downcast_ref::<gtk4::Snapshot>(), self.path.get())
            else {
                return;
            };
            let ink = colors.first().copied().unwrap_or(gdk::RGBA::BLACK);
            s.save();
            let k = (width.min(height) / 24.0) as f32;
            s.translate(&graphene::Point::new(
                (width as f32 - 24.0 * k) / 2.0,
                (height as f32 - 24.0 * k) / 2.0,
            ));
            s.scale(k, k);
            if self.filled.get() {
                s.append_fill(path, gsk::FillRule::Winding, &ink);
            }
            let line = gsk::Stroke::new(1.8);
            line.set_line_cap(gsk::LineCap::Round);
            line.set_line_join(gsk::LineJoin::Round);
            s.append_stroke(path, &line, &ink);
            s.restore();
        }
    }
}

glib::wrapper! {
    /// A sign that takes the colour of its widget.
    pub struct Sign(ObjectSubclass<imp::Sign>)
        @implements gdk::Paintable, gtk4::SymbolicPaintable;
}

/// The sign `name` in `size` pixels; `filled`: a star that is on.
fn make(name: &str, size: i32, filled: bool) -> gtk4::Image {
    thread_local! {
        static MADE: RefCell<HashMap<(String, bool), Sign>> = RefCell::default();
    }
    let sign = MADE.with_borrow_mut(|m| {
        m.entry((name.to_string(), filled))
            .or_insert_with(|| {
                let s: Sign = glib::Object::new();
                let lines = SIGNS.iter().find(|x| x.0 == name).map_or("", |x| x.1);
                if let Ok(p) = gsk::Path::parse(lines) {
                    // Set once, here.
                    let _ = s.imp().path.set(p);
                }
                s.imp().filled.set(filled);
                s
            })
            .clone()
    });
    let i = gtk4::Image::from_paintable(Some(&sign));
    i.set_pixel_size(style::px(size));
    i.set_accessible_role(gtk4::AccessibleRole::Presentation);
    i
}

pub fn sign(name: &str, size: i32) -> gtk4::Image {
    make(name, size, false)
}

pub fn star(size: i32) -> gtk4::Image {
    make("star", size, true)
}

/// A picture in its own colours, drawn once for each size.
fn picture(svg: &'static str, width: i32, height: i32) -> gtk4::Picture {
    thread_local! {
        static DRAWN: RefCell<HashMap<(usize, i32), Option<gdk::Paintable>>> = RefCell::default();
    }
    let w = style::px(width);
    let t = DRAWN.with_borrow_mut(|m| {
        m.entry((svg.as_ptr() as usize, w))
            .or_insert_with(|| {
                let s = gtk4::gio::MemoryInputStream::from_bytes(&glib::Bytes::from_static(
                    svg.as_bytes(),
                ));
                // Twice as large: sharp on a fine screen too.
                let p = gtk4::gdk_pixbuf::Pixbuf::from_stream_at_scale(
                    &s,
                    w * 2,
                    -1,
                    true,
                    gtk4::gio::Cancellable::NONE,
                );
                let t = gdk::Texture::for_pixbuf(&p.ok()?);
                let (w, h) = (w as f32, style::px(height) as f32);
                let s = gtk4::Snapshot::new();
                s.append_texture(&t, &graphene::Rect::new(0.0, 0.0, w, h));
                s.to_paintable(Some(&graphene::Size::new(w, h)))
            })
            .clone()
    });
    let p = gtk4::Picture::builder()
        .width_request(w)
        .height_request(style::px(height))
        .can_shrink(true)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .accessible_role(gtk4::AccessibleRole::Presentation)
        .build();
    p.set_paintable(t.as_ref());
    p
}

pub fn folder(size: i32) -> gtk4::Picture {
    picture(FOLDER, size, size * 52 / 64)
}

pub fn bin(size: i32) -> gtk4::Picture {
    picture(BIN, size, size)
}
