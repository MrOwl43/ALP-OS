// SPDX-License-Identifier: AGPL-3.0-or-later
//! The person's own photo behind Home, or the photos of a folder, another
//! one every 15 seconds (demo 0.28 `paint24`).
//!
//! alpd gives one photo at a time and only while signed in: with the lock
//! the photo goes from here too. Photos are read and made as small as the
//! window on a worker, and only while Home is on the screen.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use alp_screen::colours::Behind;
use gtk4::prelude::*;
use gtk4::{gdk, gdk_pixbuf, gio, glib};
use serde_json::Value;

use crate::dialogs::Ctx;

/// Another photo of a folder this often, as in the demo.
const EVERY: Duration = Duration::from_secs(15);
/// One photo goes over into the next. GTK leaves it out for a person who
/// asked for less motion.
const FADE_MS: u32 = 900;
/// A photo is read up to this many bytes.
const MOST: usize = 32 << 20;

struct Wallpaper {
    ctx: Ctx,
    home: gtk4::Widget,
    photos: gtk4::Stack,
    veil: gtk4::Box,
    behind: Cell<Behind>,
    /// The photo of the folder shown now.
    n: Cell<u64>,
    /// Bumped with every other choice: an older photo that arrives late is
    /// dropped, and an older clock ends.
    seq: Cell<u32>,
}

thread_local! {
    static HERE: RefCell<Option<Rc<Wallpaper>>> = const { RefCell::new(None) };
}

/// Home with the photo behind it. Once, at the start.
pub fn behind(ctx: &Ctx, home: &impl IsA<gtk4::Widget>) -> gtk4::Overlay {
    let photos = gtk4::Stack::builder()
        .transition_type(gtk4::StackTransitionType::Crossfade)
        .transition_duration(FADE_MS)
        .can_target(false)
        .build();
    let veil = gtk4::Box::builder()
        .css_classes(["wall-veil"])
        .can_target(false)
        .visible(false)
        .build();
    let root = gtk4::Overlay::builder().child(&photos).build();
    root.add_overlay(&veil);
    root.add_overlay(home);
    // Home gives the size, not the photo.
    root.set_measure_overlay(home, true);
    let me = Rc::new(Wallpaper {
        ctx: ctx.clone(),
        home: home.clone().upcast(),
        photos,
        veil,
        behind: Cell::default(),
        n: Cell::new(0),
        seq: Cell::new(0),
    });
    let w = Rc::downgrade(&me);
    // Back on Home: a photo that could not be read before, once more.
    root.connect_map(move |_| {
        if let Some(me) = w.upgrade()
            && me.behind.get() != Behind::Colour
            && me.photos.first_child().is_none()
        {
            me.read(me.n.get());
        }
    });
    HERE.set(Some(me));
    root
}

/// alpd's state (every few seconds).
pub fn update(w: &Value) {
    let me = HERE.with_borrow(Clone::clone);
    if let Some(me) = me {
        me.set(Behind::from_state(w));
    }
}

fn picture(bytes: Vec<u8>, px: i32) -> Option<gdk::Texture> {
    let s = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
    let p =
        gdk_pixbuf::Pixbuf::from_stream_at_scale(&s, px, px, true, gio::Cancellable::NONE).ok()?;
    Some(gdk::Texture::for_pixbuf(&p.apply_embedded_orientation()?))
}

impl Wallpaper {
    fn set(self: &Rc<Self>, b: Behind) {
        if self.behind.replace(b) == b {
            return;
        }
        let my = self.seq.get().wrapping_add(1);
        self.seq.set(my);
        self.n.set(0);
        if b == Behind::Colour {
            self.colour();
            return;
        }
        self.read(0);
        if b.photos() > 1 {
            let w = Rc::downgrade(self);
            glib::timeout_add_local(EVERY, move || match w.upgrade() {
                Some(me) if me.seq.get() == my => {
                    if me.home.is_mapped() {
                        let n = (me.n.get() + 1) % me.behind.get().photos().max(1);
                        me.n.set(n);
                        me.read(n);
                    }
                    glib::ControlFlow::Continue
                }
                _ => glib::ControlFlow::Break,
            });
        }
    }

    fn colour(&self) {
        self.home.remove_css_class("photo");
        self.veil.set_visible(false);
        while let Some(c) = self.photos.first_child() {
            self.photos.remove(&c);
        }
    }

    fn read(self: &Rc<Self>, n: u64) {
        let my = self.seq.get();
        let side = self.home.width().max(self.home.height()).max(1280);
        let px = side * self.home.scale_factor();
        let me = self.clone();
        self.ctx.run(
            move |c| {
                let (_, bytes) = c.home_photo(n, MOST).ok()?;
                picture(bytes, px)
            },
            move |t| {
                if me.seq.get() != my {
                    return;
                }
                match t {
                    Some(t) => me.show(&t),
                    // It cannot be shown (any more), so nor can one from
                    // before it: the colour stands there until the next.
                    None => me.colour(),
                }
            },
        );
    }

    fn show(&self, t: &gdk::Texture) {
        let p = gtk4::Picture::builder()
            .paintable(t)
            .content_fit(gtk4::ContentFit::Cover)
            .can_shrink(true)
            .accessible_role(gtk4::AccessibleRole::Presentation)
            .build();
        self.photos.add_child(&p);
        self.photos.set_visible_child(&p);
        self.home.add_css_class("photo");
        self.veil.set_visible(true);
        // The one before is needed until it has faded.
        let photos = self.photos.clone();
        glib::timeout_add_local_once(Duration::from_millis(u64::from(FADE_MS) + 200), move || {
            while let Some(c) = photos.first_child() {
                if photos.visible_child().as_ref() == Some(&c) {
                    break;
                }
                photos.remove(&c);
            }
        });
    }
}
