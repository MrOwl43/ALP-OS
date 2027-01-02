// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Set language and time" (demo 0.70): from the first page, from "More
//! options", from "Ready to set up" and from Settings.

use std::rc::Weak;

use gtk4::prelude::*;
use libadwaita::prelude::ActionRowExt;

use super::{Asks, StartUi, row};
use crate::plan::parts::{Foot, act, column, page};
use crate::setup::page::Head;
use crate::style;

pub struct Page {
    pub root: gtk4::Box,
    /// Where "Time" stands while this page shows.
    pub time: gtk4::Box,
    pub foot: Foot,
}

impl Page {
    pub fn new(asks: &Asks, me: &Weak<StartUi>) -> Self {
        let t = &asks.texts;
        let language = row(&t.t("welcome.language"), "", "alp:globe");
        // English is the only language so far.
        language.add_suffix(&style::select_look(&t.t("welcome.language.english")));
        let time = column(0);
        let inside = column(0);
        inside.append(&Head::new(&t.t("zone.title"), "").root);
        inside.append(&super::cards(&[language.upcast_ref()]));
        inside.append(&time);
        let foot = Foot::new(t, &[]);
        for b in [&foot.back, &foot.go] {
            let go = act(me, |me| me.leave());
            b.connect_clicked(move |_| go());
        }
        let root = page(&inside, &foot, style::SETUP_W, false);
        root.add_css_class("pg-zone");
        Self { root, time, foot }
    }
}
