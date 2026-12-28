// SPDX-License-Identifier: AGPL-3.0-or-later
//! The person's own photo behind Home and the lock screen, or the photos of a folder, another
//! one every 15 seconds (demo 0.28 `paint24`).
//!
//! alpd gives one photo at a time, on the lock screen too as long as the
//! archive is open (ADR 0078); an archive that is closed shows the colour.
//! Photos are read and made as small as the window on a worker, and only
//! while one of the two pages is on the screen.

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

/// One page with the photo behind it.
struct Page {
    page: gtk4::Widget,
    photos: gtk4::Stack,
    veil: gtk4::Box,
}

pub struct Wallpaper {
    ctx: Ctx,
    pages: RefCell<Vec<Page>>,
    /// The photo shown now.
    now: RefCell<Option<gdk::Texture>>,
    behind: Cell<Behind>,
    /// The photo of the folder shown now.
    n: Cell<u64>,
    /// Bumped with every other choice: an older photo that arrives late is
    /// dropped, and an older clock ends.
    seq: Cell<u32>,
    /// A photo of this choice is on its way.
    reading: Cell<bool>,
}

thread_local! {
    static HERE: RefCell<Option<Rc<Wallpaper>>> = const { RefCell::new(None) };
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

impl Page {
    fn colour(&self) {
        self.page.remove_css_class("photo");
        self.veil.set_visible(false);
        while let Some(c) = self.photos.first_child() {
            self.photos.remove(&c);
        }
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
        self.page.add_css_class("photo");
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

impl Wallpaper {
    /// Once, at the start.
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let me = Rc::new(Wallpaper {
            ctx: ctx.clone(),
            pages: RefCell::default(),
            now: RefCell::default(),
            behind: Cell::default(),
            n: Cell::new(0),
            seq: Cell::new(0),
            reading: Cell::new(false),
        });
        HERE.set(Some(me.clone()));
        me
    }

    /// `page` with the photo behind it.
    pub fn behind(self: &Rc<Self>, page: &impl IsA<gtk4::Widget>) -> gtk4::Overlay {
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
        root.add_overlay(page);
        // The page gives the size, not the photo.
        root.set_measure_overlay(page, true);
        let w = Rc::downgrade(self);
        // Back on the page: a photo that could not be read before, once more.
        root.connect_map(move |_| {
            if let Some(me) = w.upgrade()
                && me.behind.get() != Behind::Colour
                && me.now.borrow().is_none()
                && !me.reading.get()
            {
                me.read(me.n.get());
            }
        });
        self.pages.borrow_mut().push(Page {
            page: page.clone().upcast(),
            photos,
            veil,
        });
        root
    }

    /// One of the pages is on the screen.
    fn seen(&self) -> bool {
        self.pages.borrow().iter().any(|p| p.page.is_mapped())
    }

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
                    // One at a time: a slow disk gets no queue.
                    if me.seen() && !me.reading.get() {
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
        *self.now.borrow_mut() = None;
        for p in self.pages.borrow().iter() {
            p.colour();
        }
    }

    fn read(self: &Rc<Self>, n: u64) {
        let my = self.seq.get();
        let px = (self.pages.borrow().iter())
            .map(|p| p.page.width().max(p.page.height()).max(1280) * p.page.scale_factor())
            .max()
            .unwrap_or(1280);
        self.reading.set(true);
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
                me.reading.set(false);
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
        *self.now.borrow_mut() = Some(t.clone());
        for p in self.pages.borrow().iter() {
            p.show(t);
        }
    }
}
