// SPDX-License-Identifier: AGPL-3.0-or-later
//! The small pictures of the finder: kept while the page is used, and asked
//! for a few at a time, the ones that came into view last first. A fast
//! scroll through a hundred thousand photos asks for what it stops at.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use alp_screen::api::Client;
use gtk4::prelude::*;
use gtk4::{gdk, gdk_pixbuf, gio, glib};
use serde_json::Value;

use crate::dialogs::Ctx;

/// At most this many pictures, and this many bytes of them unpacked.
const KEPT: usize = 900;
const KEPT_BYTES: usize = 256 << 20;
/// A whole photo as its own small picture.
const MOST: usize = 4 * 1024 * 1024;
/// Asked for at once.
const AT_ONCE: usize = 4;

/// What is waited for: the picture, its size, and where it goes.
struct Wanted {
    id: String,
    from: Option<String>,
    key: Value,
    px: i32,
    to: glib::WeakRef<gtk4::Widget>,
    then: Box<dyn Fn(&gdk::Texture)>,
}

#[derive(Default)]
struct Shelf {
    /// `None`: there is none.
    have: HashMap<String, (u64, Option<gdk::Texture>)>,
    bytes: usize,
    /// Counts uses: the oldest goes first.
    clock: u64,
    line: Vec<Wanted>,
}

thread_local! {
    static SHELF: RefCell<Shelf> = RefCell::default();
    static ASKED: Cell<usize> = const { Cell::new(0) };
    /// Bumped when everything is forgotten: a late answer is dropped.
    static TIME: Cell<u32> = const { Cell::new(0) };
}

fn bytes(t: &Option<gdk::Texture>) -> usize {
    t.as_ref()
        .map_or(0, |t| (t.width() * t.height() * 4) as usize)
}

impl Shelf {
    fn get(&mut self, id: &str) -> Option<Option<gdk::Texture>> {
        self.clock += 1;
        let (used, t) = self.have.get_mut(id)?;
        *used = self.clock;
        Some(t.clone())
    }

    fn put(&mut self, id: String, t: Option<gdk::Texture>) {
        self.clock += 1;
        self.bytes += bytes(&t);
        if let Some((_, old)) = self.have.insert(id, (self.clock, t)) {
            self.bytes -= bytes(&old);
        }
        if self.have.len() <= KEPT && self.bytes <= KEPT_BYTES {
            return;
        }
        // The older half goes at once, not one for every new one.
        let mut used: Vec<u64> = self.have.values().map(|v| v.0).collect();
        used.sort_unstable();
        let from = used[used.len() / 2];
        self.have.retain(|_, v| v.0 >= from);
        self.bytes = self.have.values().map(|v| bytes(&v.1)).sum();
    }
}

/// Nothing of it stays (the Secret folder closes, another disk).
pub fn forget() {
    SHELF.take();
    TIME.set(TIME.get() + 1);
}

/// Shows the small picture of `key` with `then`: now, or when it comes and
/// `to` is still on the page. `from`: the disk it is on; `px`: its longest
/// side.
pub fn show(
    ctx: &Ctx,
    from: Option<&str>,
    key: &Value,
    px: i32,
    to: &impl IsA<gtk4::Widget>,
    then: impl Fn(&gdk::Texture) + 'static,
) {
    if key.is_null() {
        return;
    }
    let id = format!("{px} {} {key}", from.unwrap_or_default());
    match SHELF.with_borrow_mut(|s| s.get(&id)) {
        Some(Some(t)) => return then(&t),
        Some(None) => return,
        None => {}
    }
    SHELF.with_borrow_mut(|s| {
        s.line.push(Wanted {
            id,
            from: from.map(str::to_string),
            key: key.clone(),
            px,
            to: to.as_ref().downgrade(),
            then: Box::new(then),
        });
    });
    let ctx = ctx.clone();
    // What is only scrolled past is gone by then.
    glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || next(&ctx));
}

fn next(ctx: &Ctx) {
    while ASKED.get() < AT_ONCE {
        let w = SHELF.with_borrow_mut(|s| {
            s.line
                .retain(|w| w.to.upgrade().is_some_and(|t| t.root().is_some()));
            s.line.pop()
        });
        let Some(w) = w else { return };
        // The same picture may have come for another tile.
        if let Some(t) = SHELF.with_borrow_mut(|s| s.get(&w.id)) {
            if let Some(t) = t {
                (w.then)(&t);
            }
            continue;
        }
        ASKED.set(ASKED.get() + 1);
        let time = TIME.get();
        let (from, key, px) = (w.from.clone(), w.key.clone(), w.px);
        let ctx2 = ctx.clone();
        ctx.run(
            move |c| read(c, from.as_deref(), &key, px),
            move |t| {
                ASKED.set(ASKED.get() - 1);
                // Not read this time: asked again when it is next drawn.
                if let Some(t) = t.filter(|_| time == TIME.get()) {
                    SHELF.with_borrow_mut(|s| s.put(w.id.clone(), t.clone()));
                    if let Some(t) = t
                        && w.to.upgrade().is_some_and(|t| t.root().is_some())
                    {
                        (w.then)(&t);
                    }
                }
                next(&ctx2);
            },
        );
    }
}

/// The small picture of a file, unpacked on a worker. `Some(None)`: there is
/// none; `None`: alpd did not answer.
fn read(c: &Client, from: Option<&str>, key: &Value, px: i32) -> Option<Option<gdk::Texture>> {
    match c.view_small(from, key, MOST) {
        Ok((kind, bytes)) => Some(unpack(&kind, bytes, px)),
        Err(e) if e.status == 0 => None,
        Err(_) => Some(None),
    }
}

fn unpack(kind: &str, bytes: Vec<u8>, px: i32) -> Option<gdk::Texture> {
    /// Unpacked one at a time: a screenful of whole previews at once would
    /// take the screen's memory.
    static UNPACK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = UNPACK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let s = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
    let p =
        gdk_pixbuf::Pixbuf::from_stream_at_scale(&s, px, px, true, gio::Cancellable::NONE).ok()?;
    // alpd says how a camera's own small picture has to be turned; a whole
    // photo says it itself.
    use gdk_pixbuf::PixbufRotation as R;
    let p = match kind.split_once("turn=").map(|(_, t)| t) {
        Some("90") => p.rotate_simple(R::Clockwise),
        Some("180") => p.rotate_simple(R::Upsidedown),
        Some("270") => p.rotate_simple(R::Counterclockwise),
        _ => p.apply_embedded_orientation(),
    }?;
    Some(gdk::Texture::for_pixbuf(&p))
}
