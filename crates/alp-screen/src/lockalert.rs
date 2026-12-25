// SPDX-License-Identifier: AGPL-3.0-or-later
//! Important changes on this archive, told until the person closes them: in
//! Home's status window, and on the lock page in a window of its own at the
//! left. Neither moves the tiles (owner 2026-12-25, ADR 0082).

use std::cell::RefCell;
use std::rc::Rc;

use crate::dialogs::Ctx;
use crate::style;
use alp_screen::set::Msg;
use gtk4::prelude::*;

/// UI for the lock-screen alert banner.
pub struct LockAlert {
    ctx: Ctx,
    root: gtk4::Box,
    rows: gtk4::Box,
    /// What the rows show (id and text): the same again changes nothing,
    /// or every 2 s poll would take the focus and clicks away.
    shown: RefCell<Vec<(String, String)>>,
}

impl LockAlert {
    /// Create a new instance.
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        // Root container.
        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .css_classes(["status-ask"])
            .build();
        root.set_visible(false);

        // Header with warning icon and title.
        let header = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(style::px(6))
            .build();

        let img = gtk4::Image::from_icon_name("dialog-warning-symbolic");
        img.add_css_class("msg-change");
        header.append(&img);

        let title = gtk4::Label::new(Some(&ctx.t("msg.lock.title")));
        title.add_css_class("heading");
        title.set_xalign(0.0);
        title.set_wrap(true);
        title.set_max_width_chars(12);
        header.append(&title);

        root.append(&header);

        // Container for individual alert rows.
        let rows = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .build();

        root.append(&rows);

        Rc::new(Self {
            ctx: ctx.clone(),
            root,
            rows,
            shown: RefCell::default(),
        })
    }

    /// The window of the lock page: over the page, so nothing makes room.
    pub fn on_lock(&self, over: &gtk4::Overlay) {
        for c in ["status-win", "lock-alert"] {
            self.root.add_css_class(c);
        }
        self.root.set_halign(gtk4::Align::Start);
        self.root.set_valign(gtk4::Align::Start);
        self.root.set_width_request(style::px(168));
        for set in [
            gtk4::Box::set_margin_start as fn(&gtk4::Box, i32),
            gtk4::Box::set_margin_top,
        ] {
            set(&self.root, style::px(8));
        }
        over.add_overlay(&self.root);
    }

    /// Return the root widget.
    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    /// Update the banner with the given alerts.
    pub fn update(self: &Rc<Self>, alerts: &[Msg], signed_in: bool) {
        let now: Vec<(String, String)> = alerts
            .iter()
            .map(|m| (m.id.clone(), m.text.clone()))
            .collect();
        if self.shown.replace(now.clone()) == now {
            return;
        }
        // Remove all existing rows.
        while let Some(child) = self.rows.first_child() {
            self.rows.remove(&child);
        }

        for m in alerts {
            let hbox = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(6))
                .build();

            // Message text.
            let label = gtk4::Label::new(Some(&m.text));
            label.set_hexpand(true);
            label.set_wrap(true);
            label.set_xalign(0.0);
            label.set_max_width_chars(14);
            hbox.append(&label);

            // Close button if the user is signed in.
            if signed_in && !m.stays() {
                let btn = gtk4::Button::new();
                btn.set_label(&self.ctx.t("msg.lock.close"));
                btn.add_css_class("flat");

                let me = self.clone();
                let id = m.id.clone();
                btn.connect_clicked(move |_| {
                    let changed = me.ctx.errs.borrow_mut().dismiss(&id);
                    if changed {
                        let _ = me.ctx.tx.send(crate::Msg::ErrorsChanged);
                    }
                });

                hbox.append(&btn);
            }

            self.rows.append(&hbox);
        }

        // Show or hide the banner.
        self.root.set_visible(!alerts.is_empty());
    }
}

/// Run by the display test in `lockdown.rs` (GTK stays on one thread).
#[cfg(test)]
pub fn the_same_rows_are_not_rebuilt(ctx: &Ctx) {
    let alert = LockAlert::new(ctx);
    let mut m = Msg::new("sv:1", alp_screen::set::Lv::Info, "words replaced");
    alert.update(std::slice::from_ref(&m), true);
    let row = alert.rows.first_child().unwrap();
    alert.update(std::slice::from_ref(&m), true);
    assert_eq!(alert.rows.first_child().unwrap(), row);
    m.text = "other".into();
    alert.update(std::slice::from_ref(&m), true);
    assert_ne!(alert.rows.first_child().unwrap(), row);
}
