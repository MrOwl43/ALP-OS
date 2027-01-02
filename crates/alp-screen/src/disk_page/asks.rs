// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a click on a card does: a delete first asks in the three pages.

use std::rc::Rc;

use alp_screen::delete_wizard::Wizard;
use alp_screen::disk_cards::{Button, Card, Page};
use gtk4::prelude::*;
use serde_json::Value;

use super::DiskPage;
use crate::delete_page::DeletePage;

impl DiskPage {
    /// What a card's button does: a delete asks first.
    pub(super) fn press(self: &Rc<Self>, c: &Card, b: &Button) {
        if b.deletes() {
            self.confirm_delete(c, &b.action);
        } else {
            (self.on_pick)(&c.disk, &b.action);
        }
    }

    /// Runs the delete wizard over the cards; reports the pick only once
    /// it is confirmed.
    fn confirm_delete(self: &Rc<Self>, card: &Card, action: &Value) {
        let me = self.clone();
        let was = card.clone();
        let what = action.clone();
        // ALP-OS goes only on the disk of the first step.
        let whole = self.page.get() != Page::FullSystem;
        self.ask_delete(card, action, whole, self.root.upcast_ref(), move |ok| {
            // Not for a disk that went, or changed, behind the wizard.
            if ok && me.offers(&was, &what) {
                (me.on_pick)(&was.disk, &what);
            }
        });
    }

    /// The delete wizard for `card`, over the whole window; `done` gets the
    /// answer. It goes, with nothing confirmed, once `under`, the page that
    /// asked, is off the screen. A list alpd sent without LAST CHANCE! is
    /// refused by the wizard, and nothing is reported.
    pub fn ask_delete(
        &self,
        card: &Card,
        action: &Value,
        whole_disk: bool,
        under: &gtk4::Widget,
        done: impl Fn(bool) + 'static,
    ) {
        let Some(mut w) = Wizard::from_offer(action, &card.said) else {
            return;
        };
        w.drive = card.drive;
        w.whole_disk = whole_disk;
        w.archive = card.archive_line.clone();
        self.ask(w, under, done);
    }

    /// The pages of `w` over the whole window, as [`DiskPage::ask_delete`].
    pub fn ask(&self, w: Wizard, under: &gtk4::Widget, done: impl Fn(bool) + 'static) {
        let shade = gtk4::Box::builder().hexpand(true).vexpand(true).build();
        let shade2 = shade.clone();
        let host = self
            .host
            .borrow()
            .clone()
            .unwrap_or_else(|| self.root.clone());
        let host2 = host.clone();
        let window = under.root();
        let before = window.as_ref().and_then(|w| w.focus());
        let page = DeletePage::new(w, self.texts.clone(), move |ok| {
            host2.remove_overlay(&shade2);
            behind(&host2, true);
            // Back to the button that was pressed. Left alone, the keyboard
            // went to the first button of the window, Power, and an Enter
            // still held on Cancel pressed that.
            if let Some(w) = &window {
                w.set_focus(before.as_ref().filter(|b| b.is_mapped()));
            }
            done(ok);
        });
        if let Some(s) = outermost_stack(under, &host) {
            page.stand_over(&s);
        }
        page.root.set_hexpand(true);
        shade.append(&page.root);
        host.add_overlay(&shade);
        behind(&host, false);
        // It lies over the whole window: when this page goes (the screen
        // locks), it goes too, and nothing was confirmed.
        let (host, shade) = (host.downgrade(), shade.downgrade());
        let gone = Rc::new(std::cell::RefCell::new(None));
        let gone2 = gone.clone();
        let id = under.connect_unmap(move |page| {
            if let (Some(h), Some(s)) = (host.upgrade(), shade.upgrade())
                && s.parent().as_ref() == Some(h.upcast_ref())
            {
                h.remove_overlay(&s);
                behind(&h, true);
            }
            if let Some(id) = gone2.take() {
                page.disconnect(id);
            }
        });
        *gone.borrow_mut() = Some(id);
    }
}

/// Whether what lies under the wizard's shade can take the keyboard: Tab
/// must not reach the cards and Power behind it.
fn behind(host: &gtk4::Overlay, on: bool) {
    if let Some(c) = host.child() {
        c.set_can_focus(on);
    }
}

/// The window's pages, when `host` covers the whole window.
fn outermost_stack(w: &gtk4::Widget, host: &gtk4::Overlay) -> Option<gtk4::Widget> {
    let mut found = None;
    let mut at = w.parent();
    while let Some(p) = at.filter(|p| p != host) {
        if p.is::<gtk4::Stack>() {
            found = Some(p.clone());
        }
        at = p.parent();
    }
    found
}
