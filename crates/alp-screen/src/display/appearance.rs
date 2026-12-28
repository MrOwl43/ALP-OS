// SPDX-License-Identifier: AGPL-3.0-or-later
//! Appearance (Dark or Light) and Text size (Normal, Large, Extra large),
//! as in demo 0.28: on Welcome and in Settings > Display. The appearance is
//! alpd's `ui_dark`, the same as the top bar's switch; the text size is its
//! `ui_scale`, like the finer choice behind "Screen settings".

use std::rc::Rc;

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::json;

use super::ScreenRows;
use crate::dialogs::Ctx;
use crate::style::{self, Tone};

/// alpd's answer to a new look: one it could not keep goes back, unless
/// another was chosen since, and it is told.
pub(crate) fn kept(
    ctx: &Ctx,
    dark: bool,
    answer: Result<serde_json::Value, alp_screen::api::ApiError>,
) {
    if let Err(e) = answer {
        if style::dark() == dark {
            style::set_dark(!dark);
        }
        ctx.fail(&e);
    }
}

/// The Appearance row (Welcome) or Theme (Settings), by its `title` key. It
/// always shows the look now, also after the top bar's switch changed it.
pub fn look_row(ctx: &Ctx, title: &str) -> adw::ComboRow {
    let t = &ctx.texts;
    let row = adw::ComboRow::builder()
        .title(ctx.t(title))
        .model(&gtk4::StringList::new(&[
            &t.t("disp.look.dark"),
            &t.t("disp.look.light"),
        ]))
        .selected(u32::from(!style::dark()))
        .build();
    crate::style::as_select(&row);
    // A moon in the dark look, a sun in the light one (demo).
    let moon = style::chip("alp:moon", Tone::Warn, 20);
    let sun = style::chip("alp:sun", Tone::Warn, 20);
    row.add_prefix(&moon);
    row.add_prefix(&sun);
    sun.set_visible(!style::dark());
    moon.set_visible(style::dark());
    let c = ctx.clone();
    row.connect_selected_notify(move |r| {
        let dark = r.selected() == 0;
        sun.set_visible(!dark);
        moon.set_visible(dark);
        if !style::set_dark(dark) {
            return;
        }
        // At once on the screen, then kept by alpd; if it cannot keep it,
        // the look goes back (as with the top bar's switch).
        let c2 = c.clone();
        c.post("live/prefs", json!({ "ui_dark": dark }), move |res| {
            kept(&c2, dark, res);
        });
    });
    // libadwaita's own look changes with every switch of ours.
    let r = row.downgrade();
    adw::StyleManager::default().connect_color_scheme_notify(move |_| {
        if let Some(r) = r.upgrade() {
            r.set_selected(u32::from(!style::dark()));
        }
    });
    row
}

/// Theme in Settings (demo 0.28): the look now, and one button to the other.
pub fn theme_row(ctx: &Ctx) -> adw::ActionRow {
    let row = crate::icon_row(&ctx.t("disp.theme"), "alp:sun", Tone::Blue);
    let b = gtk4::Button::builder().valign(gtk4::Align::Center).build();
    row.add_suffix(&b);
    let show = {
        let (r, b, c) = (row.downgrade(), b.downgrade(), ctx.clone());
        move || {
            let (Some(r), Some(b)) = (r.upgrade(), b.upgrade()) else {
                return;
            };
            let dark = style::dark();
            r.set_subtitle(&c.t(if dark {
                "disp.look.dark"
            } else {
                "disp.look.light"
            }));
            b.set_label(&c.t(if dark {
                "disp.theme.light"
            } else {
                "disp.theme.dark"
            }));
        }
    };
    show();
    let c = ctx.clone();
    b.connect_clicked(move |_| {
        let dark = !style::dark();
        if !style::set_dark(dark) {
            return;
        }
        // Back if alpd cannot keep it, as with the top bar's switch.
        let c2 = c.clone();
        c.post("live/prefs", json!({ "ui_dark": dark }), move |res| {
            kept(&c2, dark, res);
        });
    });
    adw::StyleManager::default().connect_color_scheme_notify(move |_| show());
    row
}

/// "Less motion" (alpd's `less_motion`): this computer has no other place to
/// ask for it.
pub fn motion_row(ctx: &Ctx) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(ctx.t("disp.motion"))
        .subtitle(ctx.t("disp.motion.d"))
        .active(!style::motion::moves())
        .build();
    row.add_prefix(&style::chip("alp:idle", Tone::Violet, 20));
    let c = ctx.clone();
    row.connect_active_notify(move |r| {
        let less = r.is_active();
        if style::motion::moves() != less {
            return;
        }
        // At once on the screen; back if alpd cannot keep it.
        style::motion::set_less(less);
        c.post("live/prefs", json!({ "less_motion": less }), move |res| {
            if res.is_err() {
                style::motion::set_less(!less);
            }
        });
    });
    // Also when it changes elsewhere.
    if let Some(s) = gtk4::Settings::default() {
        let r = row.downgrade();
        s.connect_gtk_enable_animations_notify(move |_| {
            if let Some(r) = r.upgrade() {
                r.set_active(!style::motion::moves());
            }
        });
    }
    row
}

/// The demo's three text sizes, in the order of [`ScreenRows::sizes`].
const SIZES: [&str; 3] = ["disp.size.normal", "disp.size.large", "disp.size.xl"];

/// The Text size row for Welcome: three buttons, and "Screen settings" for
/// the resolution and the finer scale.
pub fn size_row(ctx: &Ctx, screen: &Rc<ScreenRows>) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(ctx.t("disp.size"))
        .activatable(false)
        .build();
    row.add_prefix(&style::chip("alp:textsize", Tone::Teal, 20));
    let mut buttons = Vec::new();
    for (n, key) in SIZES.into_iter().enumerate() {
        let b = gtk4::Button::builder()
            .label(ctx.t(key))
            .valign(gtk4::Align::Center)
            .build();
        let s = screen.clone();
        b.connect_clicked(move |_| s.choose_scale(s.sizes()[n]));
        row.add_suffix(&b);
        buttons.push(b);
    }
    let show = move |now: f64, sizes: [f64; 3]| {
        let mut before = 0.0;
        for (b, size) in buttons.iter().zip(sizes) {
            // A small screen has no room for a larger one: no second button
            // for the same size.
            b.set_visible(size > before + 0.001);
            before = size;
            if (size - now).abs() < 0.001 {
                b.add_css_class("suggested-action");
            } else {
                b.remove_css_class("suggested-action");
            }
        }
    };
    screen.on_scale(show);
    let more = style::button("alp:gear", &ctx.t("disp.more"), &[]);
    more.set_valign(gtk4::Align::Center);
    {
        let (s, c) = (screen.clone(), ctx.clone());
        more.connect_clicked(move |b| s.open_window(&c, b));
    }
    row.add_suffix(&more);
    row
}
