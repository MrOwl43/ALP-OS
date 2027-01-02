// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the Import and the Export page share (demo 0.70): a window with its
//! title, the finder to choose in, the card of a copy over it, and the
//! buttons that start one.

use std::rc::Rc;

use alp_screen::copy_view::Copy;
use alp_screen::finder_view::Source;
use gtk4::prelude::*;
use libadwaita as adw;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::finder::progress::{Press, Progress};
use crate::finder::{Finder, Out};
use crate::style;

pub struct CopyPage {
    ctx: Ctx,
    name: &'static str,
    title: gtk4::Label,
    pub finder: Rc<Finder>,
    pub progress: Rc<Progress>,
    /// "Import the whole device", and "Import 12 files".
    pub whole: gtk4::Button,
    pub go: gtk4::Button,
}

impl CopyPage {
    /// `name`: its place in the stack.
    pub fn new(
        ctx: &Ctx,
        name: &'static str,
        source: Source,
        out: impl Fn(Out) + 'static,
        press: impl Fn(Press) + 'static,
        back: impl Fn() + 'static,
    ) -> Self {
        let title = gtk4::Label::builder()
            .css_classes(["fi-page-title"])
            .build();
        let finder = Finder::new(ctx, source, out);
        let progress = Progress::new(ctx, press);
        let over = gtk4::Overlay::builder()
            .child(&finder.root)
            .vexpand(true)
            .build();
        over.add_overlay(&progress.root);
        let inside = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();
        inside.append(&title);
        inside.append(&over);
        let b = style::button("go-previous-symbolic", &ctx.t("common.back"), &["pill"]);
        b.connect_clicked(move |_| back());
        let forward = || style::button("go-next-symbolic", "", &["pill"]);
        let (whole, go) = (forward(), forward());
        let page = style::sheet_window(&inside, &b, &[whole.upcast_ref(), go.upcast_ref()]);
        ctx.stack.add_named(&page, Some(name));
        CopyPage {
            ctx: ctx.clone(),
            name,
            title,
            finder,
            progress,
            whole,
            go,
        }
    }

    pub fn open(&self, title: &str) {
        self.title.set_label(&self.ctx.t(title));
        self.ctx.go(self.name);
    }

    /// The page is what the person sees.
    pub fn on_screen(&self) -> bool {
        self.ctx.stack.visible_child_name().as_deref() == Some(self.name)
    }

    /// The button `b` says `words`; `main`: it is the one that goes on.
    pub fn say(b: &gtk4::Button, words: &str, on: bool, main: bool) {
        // Only the one that goes on has an arrow.
        if main == b.child().is_some_and(|c| c.is::<adw::ButtonContent>()) {
            style::set_button_text(b, words);
        } else if main {
            let as_drawn = style::button("go-next-symbolic", words, &[]);
            let child = as_drawn.child();
            as_drawn.set_child(None::<&gtk4::Widget>);
            b.set_child(child.as_ref());
        } else {
            b.set_label(words);
        }
        b.set_sensitive(on);
        if main {
            b.add_css_class("suggested-action");
        } else {
            b.remove_css_class("suggested-action");
        }
    }

    /// Asks alpd; a refusal is said on the page.
    pub fn ask(&self, path: &'static str, body: Value, then: impl FnOnce(bool) + 'static) {
        let (ctx, finder) = (self.ctx.clone(), self.finder.clone());
        self.ctx.post(path, body, move |r| {
            ctx.refresh();
            then(r.is_ok());
            if let Err(e) = r {
                finder.failed(&e);
            }
        });
    }

    pub fn stop(&self, path: &'static str) {
        self.progress.stopping(true);
        let p = self.progress.clone();
        self.ask(path, json!({}), move |ok| {
            if !ok {
                p.stopping(false);
            }
        });
    }

    /// Ejects the disks of a copy that ended; `then`, when they all can be
    /// unplugged.
    pub fn eject(&self, c: &Copy, then: impl Fn() + 'static) {
        let media = c.media.clone();
        let (ctx, finder) = (self.ctx.clone(), self.finder.clone());
        self.ctx.run(
            move |c| {
                for m in &media {
                    match c.post("live/media/eject", &json!({ "media": m })) {
                        // Another one may have been taken out already.
                        Err(e) if e.status != 404 => return Err(e),
                        _ => {}
                    }
                }
                Ok(())
            },
            move |r| {
                ctx.refresh();
                match r {
                    Ok(()) => then(),
                    Err(e) => finder.failed(&e),
                }
            },
        );
    }
}
