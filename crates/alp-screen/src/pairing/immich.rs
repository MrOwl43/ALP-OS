// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Immich app" (demo 0.70): the address and the sign-in to type, or the
//! wait for the gallery. Only while Settings lets phones in with it.

use alp_screen::i18n::Texts;
use alp_screen::model::pairing;
use gtk4::prelude::*;
use serde_json::Value;

use super::pages::{self, Shell, Tester};
use crate::plan::parts;
use crate::style;

pub struct ImmichPage {
    pub shell: Shell,
    pub test: Tester,
    address: gtk4::Label,
    numbers: gtk4::Box,
    user: gtk4::Label,
    password: gtk4::Label,
}

/// A line under a step that can be copied.
fn value() -> gtk4::Label {
    let l = style::text("", &["step-value"], false);
    l.set_selectable(true);
    l
}

fn named(name: &str, value: &gtk4::Label) -> gtk4::Box {
    let b = gtk4::Box::builder().spacing(style::px(6)).build();
    b.append(&style::text(name, &[], false));
    value.set_hexpand(true);
    b.append(value);
    b
}

impl ImmichPage {
    pub fn new(t: &Texts) -> Self {
        let app = t.t("phone.app.name");
        let install = style::text(&t.fill("pair.immich.install", &[("app", &app)]), &[], false);
        let why = style::Help::new(&t.t("pair.immich.install.help"), &install.label());
        let first = gtk4::Box::builder().spacing(style::px(8)).build();
        first.append(&install);
        first.append(&why.button);

        let address = value();
        let second = gtk4::Box::builder().spacing(style::px(5)).build();
        second.append(&style::text(&t.t("pair.immich.address"), &[], false));
        address.set_hexpand(true);
        second.append(&address);
        let numbers = parts::column(0);

        let sign_in = style::text("", &[], false);
        style::set_strong(&sign_in, &t.t("pair.immich.signin"));
        let (user, password) = (value(), value());
        let steps = pages::steps();
        steps.append(&pages::step(1, &[first.upcast_ref()]));
        steps.append(&pages::step(
            2,
            &[second.upcast_ref(), numbers.upcast_ref()],
        ));
        steps.append(&pages::step(
            3,
            &[
                sign_in.upcast_ref(),
                named(&t.t("pair.immich.user"), &user).upcast_ref(),
                named(&t.t("pair.immich.password"), &password).upcast_ref(),
            ],
        ));
        let test = Tester::new(t);
        steps.append(&test.root);
        Self {
            shell: Shell::new(t, &pages::app_name(t), &steps),
            test,
            address,
            numbers,
            user,
            password,
        }
    }

    /// Before the first answer, and when the page is left.
    pub fn wipe(&self) {
        for l in [&self.address, &self.user, &self.password] {
            l.set_label("");
        }
        parts::clear(&self.numbers);
        self.test.clear();
        self.shell.wait.clear();
    }

    pub fn show(&self, t: &Texts, answer: &Value) {
        if let Some((key, words)) = pairing::immich_wait(answer) {
            self.shell.waits(t, key, &words, false);
            return;
        }
        let Some((name, numbers)) = pairing::immich_address(answer) else {
            self.shell.waits(t, "", &t.t("phone.noaddress"), false);
            return;
        };
        // Written only when they change: a word being selected stays so.
        let set = |l: &gtk4::Label, s: &str| {
            if l.label() != s {
                l.set_label(s);
            }
        };
        set(&self.address, &name);
        parts::clear(&self.numbers);
        for n in &numbers {
            let l = value();
            l.remove_css_class("step-value");
            l.set_label(n);
            self.numbers.append(&named(&t.t("pair.immich.number"), &l));
        }
        set(&self.user, answer["email"].as_str().unwrap_or_default());
        let password = answer["password"].as_str();
        set(
            &self.password,
            &password.map_or_else(|| t.t("phone.pw.later"), str::to_string),
        );
        self.shell.ready(t);
    }
}
