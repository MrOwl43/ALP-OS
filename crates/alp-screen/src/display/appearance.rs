// SPDX-License-Identifier: AGPL-3.0-or-later
//! Appearance (Dark or Light) and Text size (Small to Extra large): in "More
//! options" and in Settings > Display. The appearance is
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
    let moon = style::chip("alp:moon", Tone::Blue, 20);
    let sun = style::chip("alp:sun", Tone::Blue, 20);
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

/// How far the knob's middle is from the end of its way.
const KNOB: i32 = 11;

/// The Text size row of "More options": a small and a large A with a slider
/// of this screen's sizes, and "Screen settings" for the resolution and the
/// finer scale.
pub fn size_row(ctx: &Ctx, screen: &Rc<ScreenRows>) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(ctx.t("disp.size"))
        .activatable(false)
        .build();
    row.add_prefix(&style::chip("alp:textsize", Tone::Teal, 20));
    row.add_suffix(&size_slider(ctx, screen));
    let more = style::button("alp:gear", &ctx.t("disp.more"), &["soft", "small-pill"]);
    more.set_valign(gtk4::Align::Center);
    let (s, c) = (screen.clone(), ctx.clone());
    more.connect_clicked(move |b| s.open_window(&c, b));
    row.add_suffix(&more);
    row
}

fn size_slider(ctx: &Ctx, screen: &Rc<ScreenRows>) -> gtk4::Box {
    let letter = |class: &str| {
        gtk4::Label::builder()
            .label("A")
            .css_classes([class])
            .accessible_role(gtk4::AccessibleRole::Presentation)
            .build()
    };
    let line = gtk4::Box::builder()
        .css_classes(["size-line"])
        .valign(gtk4::Align::Center)
        .margin_start(style::px(KNOB))
        .margin_end(style::px(KNOB))
        .build();
    let dots = gtk4::Box::builder()
        .valign(gtk4::Align::Center)
        .can_target(false)
        .margin_start(style::px(KNOB - 5))
        .margin_end(style::px(KNOB - 5))
        .build();
    let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 0.0, 3.0, 1.0);
    scale.set_round_digits(0);
    scale.set_draw_value(false);
    scale.add_css_class("size-scale");
    style::name(&scale, &ctx.t("disp.size"));
    let track = gtk4::Overlay::builder()
        .child(&line)
        .width_request(style::px(200))
        .height_request(style::px(28))
        .build();
    track.add_overlay(&dots);
    track.add_overlay(&scale);
    let quiet = Rc::new(std::cell::Cell::new(false));
    {
        let (scale, quiet, c) = (scale.clone(), quiet.clone(), ctx.clone());
        screen.on_scale(move |now, sizes| {
            let at = alp_screen::set::size_index(&sizes, now);
            crate::plan::parts::clear(&dots);
            for n in 0..sizes.len() {
                if n > 0 {
                    dots.append(&gtk4::Box::builder().hexpand(true).build());
                }
                let class = if n <= at { "size-dot on" } else { "size-dot" };
                let dot = gtk4::Box::builder()
                    .css_classes(class.split(' ').collect::<Vec<_>>())
                    .build();
                dots.append(&dot);
            }
            quiet.set(true);
            scale.set_range(0.0, (sizes.len() as f64 - 1.0).max(0.1));
            scale.set_value(at as f64);
            quiet.set(false);
            let name = sizes.get(at).map(|s| c.t(s.0)).unwrap_or_default();
            scale.update_property(&[gtk4::accessible::Property::ValueText(&name)]);
        });
    }
    let s = screen.clone();
    // A drag passes other sizes: only where it stays counts.
    let last = Rc::new(std::cell::Cell::new(0u32));
    scale.connect_value_changed(move |v| {
        if quiet.get() {
            return;
        }
        let n = v.value().round().max(0.0) as usize;
        let turn = last.get().wrapping_add(1);
        last.set(turn);
        let (s, last) = (s.clone(), last.clone());
        gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(350), move || {
            if last.get() == turn
                && let Some((_, size)) = s.sizes().get(n)
            {
                s.choose_scale(*size);
            }
        });
    });
    let b = gtk4::Box::builder()
        .spacing(style::px(12))
        .valign(gtk4::Align::Center)
        .build();
    b.append(&letter("size-small"));
    b.append(&track);
    b.append(&letter("size-large"));
    b
}
