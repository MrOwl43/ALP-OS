// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 Files page (S16, demo 0.28 `files`) and the Import page behind
//! its button. The archive's file list is not on it yet: alpd's side of
//! `files_view` comes first.

use std::rc::Rc;

use gtk4::prelude::*;
use serde_json::Value;

use crate::dialogs::Ctx;
use crate::import_page::ImportUi;
use crate::style::{self, Tone};

/// The page's name in the stack.
pub const PAGE: &str = "files3";

pub struct FilesUi {
    ctx: Ctx,
    import: Rc<ImportUi>,
}

impl FilesUi {
    pub fn new(ctx: &Ctx, on_back: impl Fn() + 'static) -> Rc<Self> {
        let show = {
            let s = ctx.stack.clone();
            move || s.set_visible_child_name(PAGE)
        };
        let import = ImportUi::new(ctx, show.clone(), move |_| show());
        let title = style::text(&ctx.t("files3.title"), &["title-1"], true);
        let icon = style::hero("folder-symbolic", Tone::Violet);
        let empty = style::text(&ctx.t("files3.soon"), &["lead"], true);
        let note = style::Note::new("", &ctx.t("files3.note"));
        let back = style::button("go-previous-symbolic", &ctx.t("common.back"), &["pill"]);
        back.connect_clicked(move |_| on_back());
        let get = style::button(
            "document-save-symbolic",
            &ctx.t("files3.import"),
            &["suggested-action", "pill"],
        );
        let i = import.clone();
        get.connect_clicked(move |_| i.open());
        let buttons = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::Center)
            .build();
        buttons.append(&back);
        buttons.append(&get);
        let page = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();
        page.append(&style::window(
            &style::panel(
                &[
                    icon.upcast_ref(),
                    title.upcast_ref(),
                    empty.upcast_ref(),
                    note.root.upcast_ref(),
                    buttons.upcast_ref(),
                ],
                640,
            ),
            800,
        ));
        ctx.stack.add_named(&page, Some(PAGE));
        Rc::new(FilesUi {
            ctx: ctx.clone(),
            import,
        })
    }

    pub fn open(&self) {
        self.ctx.stack.set_visible_child_name(PAGE);
    }

    /// alpd's state changed (every few seconds).
    pub fn update(&self, state: &Value) {
        self.import.update(state);
    }
}
