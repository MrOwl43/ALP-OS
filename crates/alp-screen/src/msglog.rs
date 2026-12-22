// SPDX-License-Identifier: AGPL-3.0-or-later
//! Activity log dialog for the GTK4 (gtk4-rs + libadwaita) application.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::msgkind::{FILTERS, Filter, kind_of, log_rows};
use alp_screen::set::Msg;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::dialogs::Ctx;
use crate::style;
use crate::welcome::at;

/// UI for the activity log dialog.
pub struct MsgLogUi {
    ctx: Ctx,
    dialog: RefCell<Option<adw::Dialog>>,
    body: gtk4::Box,
    filter: Cell<Filter>,
    zone: RefCell<Option<String>>,
    /// "Save log to USB", and what came of it.
    save: (gtk4::Button, gtk4::Box),
}

impl MsgLogUi {
    /// Create a new instance.
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let body = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .margin_start(style::px(12))
            .margin_end(style::px(12))
            .margin_top(style::px(12))
            .margin_bottom(style::px(12))
            .build();

        Rc::new(Self {
            ctx: ctx.clone(),
            dialog: RefCell::new(None),
            body,
            filter: Cell::new(Filter::All),
            zone: RefCell::new(None),
            save: {
                let s = crate::notes_page::logsave::button(ctx);
                s.0.set_halign(gtk4::Align::Start);
                s
            },
        })
    }

    /// Set the time zone to use when formatting timestamps.
    pub fn set_zone(&self, zone: Option<String>) {
        *self.zone.borrow_mut() = zone;
    }

    /// Open the dialog if it is not already open.
    pub fn open(self: &Rc<Self>, parent: &impl IsA<gtk4::Widget>) {
        let title = adw::WindowTitle::builder()
            .title(self.ctx.t("msg.log.title"))
            .build();

        let header = adw::HeaderBar::builder().title_widget(&title).build();

        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&header);

        let sc = style::scroll(&self.body);
        sc.set_propagate_natural_height(true);
        sc.set_max_content_height(style::px(620));
        tv.set_content(Some(&sc));

        let d = adw::Dialog::builder()
            .title(self.ctx.t("msg.log.title"))
            .content_width(style::px(560))
            .child(&tv)
            .build();

        let me = self.clone();
        d.connect_closed(move |_| {
            *me.dialog.borrow_mut() = None;
        });

        *self.dialog.borrow_mut() = Some(d.clone());
        self.draw();
        d.present(Some(parent));
    }

    /// Redraw the dialog if it is open.
    pub fn changed(self: &Rc<Self>) {
        if self.dialog.borrow().is_some() {
            self.draw();
        }
    }

    /// Draw the dialog contents.
    fn draw(self: &Rc<Self>) {
        // Remove all existing widgets from the body.
        while let Some(c) = self.body.first_child() {
            self.body.remove(&c);
        }

        // --- Filter bar ----------------------------------------------------
        let filter_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let mut first_toggle: Option<gtk4::ToggleButton> = None;
        let current_filter = self.filter.get();

        for f in FILTERS.iter() {
            let toggle = gtk4::ToggleButton::builder()
                .label(self.ctx.t(f.text_key()))
                .build();

            if *f == current_filter {
                toggle.set_active(true);
            } else {
                toggle.set_active(false);
            }

            if let Some(ref first) = first_toggle {
                toggle.set_group(Some(first));
            } else {
                first_toggle = Some(toggle.clone());
            }

            let me = self.clone();
            let ff = *f;
            toggle.connect_toggled(move |t| {
                if t.is_active() && me.filter.get() != ff {
                    me.filter.set(ff);
                    // Redraw after the signal: the draw replaces this button.
                    let me = me.clone();
                    gtk4::glib::idle_add_local_once(move || me.draw());
                }
            });

            filter_row.append(&toggle);
        }
        self.body.append(&filter_row);
        self.body.append(&self.save.0);
        self.body.append(&self.save.1);

        // --- Message list --------------------------------------------------
        let listbox = gtk4::ListBox::new();
        listbox.add_css_class("boxed-list");
        listbox.set_selection_mode(gtk4::SelectionMode::None);

        // Clone the message list once.
        let list: Vec<Msg> = {
            let e = self.ctx.errs.borrow();
            e.list.clone()
        };

        let rows = log_rows(&list, self.filter.get());

        if rows.is_empty() {
            self.body.append(&style::text(
                &self.ctx.t("errs.none"),
                &["dim-label"],
                false,
            ));
        } else {
            for m in rows {
                // Image
                let kind = kind_of(m);
                let img = gtk4::Image::from_icon_name(kind.icon_name());
                img.add_css_class(kind.css_class());

                // Date/time label
                let zone = self.zone.borrow().clone();
                let dt_text = at(m.time as i64, zone.as_deref())
                    .and_then(|dt| dt.format("%Y-%m-%d %H:%M").ok())
                    .unwrap_or_default();
                let date_label = gtk4::Label::new(Some(&dt_text));
                date_label.add_css_class("dim-label");

                // Message text
                let text_label = gtk4::Label::new(Some(&m.text));
                text_label.set_hexpand(true);
                text_label.set_wrap(true);
                text_label.set_xalign(0.0);

                // Row
                let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
                hbox.append(&img);
                hbox.append(&date_label);
                hbox.append(&text_label);

                let row = gtk4::ListBoxRow::new();
                row.set_selectable(false);
                row.set_child(Some(&hbox));
                listbox.append(&row);
            }
            self.body.append(&listbox);
        }
    }
}
