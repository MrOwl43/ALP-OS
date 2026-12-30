//! "Add a second hard disk?" as demo 0.28 draws it: one line per disk
//! with "Selected" on the picked one, and the two ways to use it as cards.

use super::*;
use crate::setup::summary;
use gtk4::glib;

/// One disk that could be the second one. Click it to pick it, again to
/// take it away; the check button holds the answer and is not drawn. One
/// that is not empty says what is on it, and a click asks (`ask`) first.
pub(super) fn row(
    t: &Texts,
    c: &disk_cards::Card,
    ask: impl Fn() + 'static,
) -> (adw::ActionRow, gtk4::CheckButton) {
    let deletes = c.buttons.first().is_some_and(|b| b.deletes());
    let mut line = vec![c.kind.clone(), c.size.clone()];
    line.extend(c.chips.iter().map(|ch| ch.text().to_string()));
    if deletes {
        line.push(t.t("install.two.deletes"));
    }
    line.retain(|w| !w.is_empty());
    let row = adw::ActionRow::builder()
        .title(&c.title)
        .use_markup(false)
        .subtitle(line.join(" \u{b7} "))
        .activatable(true)
        .css_classes(["pick-row"])
        .build();
    let tone = if deletes { Tone::Warn } else { Tone::Blue };
    row.add_prefix(&style::chip(crate::disk_page::drive_name(c), tone, 20));
    let chip = summary::chip(&t.t("install.two.selected"), Tone::Ok);
    chip.set_visible(false);
    row.add_suffix(&chip);
    let check = gtk4::CheckButton::new();
    row.connect_activated(glib::clone!(
        #[weak]
        check,
        move |_| {
            if deletes && !check.is_active() {
                ask();
            } else {
                check.set_active(!check.is_active());
            }
        }
    ));
    check.connect_toggled(glib::clone!(
        #[weak]
        row,
        move |b| {
            let on = b.is_active();
            chip.set_visible(on);
            if on {
                row.add_css_class("sel");
            } else {
                row.remove_css_class("sel");
            }
            row.upcast_ref::<gtk4::ListBoxRow>()
                .update_state(&[gtk4::accessible::State::Selected(Some(on))]);
        }
    ));
    (row, check)
}

/// The two ways side by side: a second copy (the default), or all the
/// space.
pub(super) fn ways(t: &Texts) -> (gtk4::Box, gtk4::ToggleButton, gtk4::ToggleButton) {
    let mirror = way(
        Tone::Ok,
        &t.t("install.two.mirror"),
        &t.t("install.two.mirror.d"),
    );
    let all = way(
        Tone::Blue,
        &t.t("install.two.all"),
        &t.t("install.two.all.d"),
    );
    all.set_group(Some(&mirror));
    mirror.set_active(true);
    // The "?" cannot be inside the button: it lies on its corner.
    let help = style::Help::new("", &t.t("install.two.all.help"));
    help.button.set_halign(gtk4::Align::End);
    help.button.set_valign(gtk4::Align::Start);
    help.button.set_margin_top(style::px(12));
    help.button.set_margin_end(style::px(12));
    let over = gtk4::Overlay::builder().child(&all).build();
    over.add_overlay(&help.button);
    let b = gtk4::Box::builder()
        .spacing(style::px(14))
        .homogeneous(true)
        .build();
    b.append(&mirror);
    b.append(&over);
    (b, mirror, all)
}

fn way(tone: Tone, title: &str, line: &str) -> gtk4::ToggleButton {
    let b = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(6))
        .build();
    let i = style::glyph("alp:hdd", tone, 40);
    i.set_halign(gtk4::Align::Center);
    b.append(&i);
    b.append(&style::text(title, &["heading"], true));
    b.append(&style::text(line, &["dim-label"], true));
    let c = gtk4::ToggleButton::builder()
        .child(&b)
        .css_classes(["opt"])
        .build();
    c.update_property(&[
        gtk4::accessible::Property::Label(title),
        gtk4::accessible::Property::Description(line),
    ]);
    c
}
