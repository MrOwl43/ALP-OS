// SPDX-License-Identifier: AGPL-3.0-or-later
//! The panel of running work at the bottom of Home, drawn from the pure
//! model [`alp_screen::work_view`] with the demo's tile, bar and icons, and
//! its switch in Settings > Display (ADR 0061).
//!
//! It stands under the page, not on it: Home gets shorter and scrolls, so
//! the panel never covers a button. Lines change in place; they are built
//! again only when other work is on the list, and the buttons never are, so
//! an answer every two seconds does not move the keyboard focus.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::i18n::Texts;
use alp_screen::work_view::{LINES, Look, Panel, Row, Show, fit};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::{self, Ctx};
use crate::style::{self, Tone};

thread_local! {
    /// One panel and one switch, on the one GTK thread.
    static UI: RefCell<Option<Rc<PanelUi>>> = const { RefCell::new(None) };
    static SWITCH: RefCell<Option<Switch>> = const { RefCell::new(None) };
}

struct Line {
    kind: String,
    look: Cell<Look>,
    root: gtk4::Box,
    mark: gtk4::CenterBox,
    text: gtk4::Label,
    note: gtk4::Label,
    bar: gtk4::LevelBar,
    percent: gtk4::Label,
}

struct PanelUi {
    texts: Rc<Texts>,
    model: RefCell<Panel>,
    root: gtk4::Box,
    /// Home with the panel, and Home's page alone: how much room is left.
    all: gtk4::Box,
    page: gtk4::Widget,
    title: gtk4::Label,
    /// The screen's text size the lines were built for.
    scale: Cell<f64>,
    /// The lines with their heading, and the words after "Hide".
    work: gtk4::Box,
    said: gtk4::Box,
    list: gtk4::Box,
    scroll: gtk4::ScrolledWindow,
    more: gtk4::Button,
    again: gtk4::Button,
    hide: gtk4::Button,
    lines: RefCell<Vec<Line>>,
}

#[derive(Clone)]
struct Switch {
    row: adw::SwitchRow,
    texts: Rc<Texts>,
    /// The row is being set from the state, not by the person.
    quiet: Rc<Cell<bool>>,
}

/// Home with the panel under it: `page` scrolls, the panel stays.
pub fn under(page: &impl IsA<gtk4::Widget>, texts: &Rc<Texts>) -> gtk4::Box {
    let ui = PanelUi::new(texts, page.upcast_ref());
    let all = ui.all.clone();
    // Home's background goes on behind the panel.
    if page.has_css_class("home-scroll") {
        page.remove_css_class("home-scroll");
        all.add_css_class("home-scroll");
    }
    all.append(page);
    all.append(&ui.root);
    UI.set(Some(ui));
    all
}

/// A new answer of alpd (signed in; Home may be behind another page).
pub fn update(w: &Value) {
    let Some(ui) = UI.with_borrow(Clone::clone) else {
        return;
    };
    let (lines, heading) = ui.fits();
    ui.title.set_visible(heading);
    let show = {
        let mut m = ui.model.borrow_mut();
        m.set_lines(lines);
        m.update(w, &ui.texts, dialogs::now())
    };
    ui.draw(&show);
    show_switch(&ui);
}

/// "Show what is running" for Settings > Display.
pub fn settings_row(ctx: &Ctx) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(ctx.t("work.set"))
        .subtitle(ctx.t("work.set.d"))
        .build();
    row.add_prefix(&style::chip("alp:list", Tone::Blue, 20));
    let s = Switch {
        row: row.clone(),
        texts: ctx.texts.clone(),
        quiet: Rc::new(Cell::new(false)),
    };
    SWITCH.set(Some(s.clone()));
    let ctx = ctx.clone();
    row.connect_active_notify(move |r| {
        if s.quiet.get() {
            return;
        }
        let on = r.is_active();
        // Hidden for now and turned on: it shows again, nothing to save.
        let ui = UI.with_borrow(Clone::clone);
        let hidden = ui
            .as_ref()
            .is_some_and(|u| u.model.borrow().hidden_for_now());
        if let (true, true, Some(u)) = (on, hidden, ui) {
            u.again();
            return;
        }
        let (s2, c) = (s.clone(), ctx.clone());
        ctx.post(
            "live/prefs",
            json!({ "work_panel": on }),
            move |res| match res {
                Ok(_) => {
                    c.note.set("");
                    c.refresh();
                }
                Err(e) => {
                    s2.set(!on);
                    c.fail(&e);
                }
            },
        );
    });
    row
}

impl Switch {
    fn set(&self, on: bool) {
        self.quiet.set(true);
        self.row.set_active(on);
        self.quiet.set(false);
    }
}

fn show_switch(ui: &PanelUi) {
    let Some(s) = SWITCH.with_borrow(Clone::clone) else {
        return;
    };
    let (on, hidden) = {
        let m = ui.model.borrow();
        (m.switch(), m.hidden_for_now())
    };
    if s.row.is_active() != on {
        s.set(on);
    }
    s.row.set_subtitle(&s.texts.t(if hidden {
        "work.set.hidden"
    } else {
        "work.set.d"
    }));
}

fn mark(look: Look) -> gtk4::Widget {
    let (icon, tone) = match look {
        Look::Working => {
            let s = gtk4::Spinner::builder().spinning(true).build();
            s.set_size_request(style::px(16), style::px(16));
            // The words beside it say it.
            s.set_accessible_role(gtk4::AccessibleRole::Presentation);
            return s.upcast();
        }
        Look::Waiting => ("alp:clock", Tone::Blue),
        Look::Done => ("alp:check", Tone::Ok),
        Look::Stopped => ("alp:info", Tone::Blue),
        Look::Failed => ("alp:warn", Tone::Warn),
    };
    style::glyph(icon, tone, 16).upcast()
}

impl Line {
    fn new(r: &Row) -> Self {
        let root = gtk4::Box::builder()
            .spacing(style::px(10))
            .accessible_role(gtk4::AccessibleRole::Group)
            .build();
        let holder = gtk4::CenterBox::builder()
            .valign(gtk4::Align::Center)
            .width_request(style::px(18))
            .build();
        let text = style::text(&r.text, &[], false);
        text.set_max_width_chars(48);
        text.set_hexpand(true);
        // Two short lines at the most: the window's least height is counted
        // with every text at its narrowest.
        text.set_width_chars(24);
        let note = style::text("", &["dim-label", "caption"], false);
        note.set_max_width_chars(42);
        note.set_width_chars(20);
        note.set_xalign(1.0);
        note.set_justify(gtk4::Justification::Right);
        let bar = gtk4::LevelBar::builder()
            .min_value(0.0)
            .max_value(100.0)
            .valign(gtk4::Align::Center)
            .width_request(style::px(130))
            .build();
        let percent = gtk4::Label::builder()
            .css_classes(["caption", "numeric"])
            .width_chars(5)
            .xalign(1.0)
            .build();
        root.append(&holder);
        for w in [&text, &note] {
            root.append(w);
        }
        root.append(&bar);
        root.append(&percent);
        let l = Line {
            kind: r.kind.clone(),
            look: Cell::new(r.look),
            root,
            mark: holder,
            text,
            note,
            bar,
            percent,
        };
        l.mark.set_center_widget(Some(&mark(r.look)));
        l.set(r, false);
        l
    }

    /// `bars`: another line has a bar, so this one keeps its place free
    /// and the words stand in one column.
    fn set(&self, r: &Row, bars: bool) {
        if self.look.replace(r.look) != r.look {
            self.mark.set_center_widget(Some(&mark(r.look)));
        }
        self.text.set_label(&r.text);
        self.note.set_label(r.note.as_deref().unwrap_or_default());
        self.note.set_visible(r.note.is_some());
        let shown = r.percent.is_some();
        self.bar.set_visible(shown || bars);
        self.percent.set_visible(shown || bars);
        self.bar.set_opacity(if shown { 1.0 } else { 0.0 });
        self.bar.set_value(f64::from(r.percent.unwrap_or(0)));
        self.percent
            .set_label(&r.percent.map(|p| format!("{p}%")).unwrap_or_default());
        self.root
            .update_property(&[gtk4::accessible::Property::Label(&r.spoken())]);
    }
}

/// Only somebody who works by keyboard needs the focus moved when the button
/// they pressed goes away.
fn by_keyboard(b: &gtk4::Button) -> bool {
    b.root()
        .and_downcast::<gtk4::Window>()
        .is_some_and(|w| gtk4::prelude::GtkWindowExt::gets_focus_visible(&w))
}

fn small_button(text: &str) -> gtk4::Button {
    gtk4::Button::builder()
        .label(text)
        .css_classes(["flat", "work-btn"])
        .valign(gtk4::Align::Center)
        .build()
}

impl PanelUi {
    fn new(texts: &Rc<Texts>, page: &gtk4::Widget) -> Rc<Self> {
        let t = |k: &str| texts.t(k);
        let column = || {
            gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .build()
        };
        // The heading over the lines, "Show n more" and "Hide" beside them.
        let title = style::text(&t("work.title"), &["heading"], false);
        title.set_max_width_chars(-1);
        title.set_hexpand(true);
        let more = small_button("");
        let hide = small_button(&t("work.hide"));
        hide.set_tooltip_text(Some(&t("work.hide.d")));
        hide.update_property(&[gtk4::accessible::Property::Description(&t("work.hide.d"))]);
        let buttons = gtk4::Box::builder()
            .spacing(style::px(4))
            .valign(gtk4::Align::Start)
            .build();
        buttons.append(&more);
        buttons.append(&hide);
        let list = column();
        list.set_spacing(style::px(4));
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(style::px(190))
            .child(&list)
            .build();
        let left = column();
        left.set_spacing(style::px(4));
        left.set_hexpand(true);
        left.set_valign(gtk4::Align::Center);
        left.append(&title);
        left.append(&scroll);
        let work = gtk4::Box::builder().spacing(style::px(12)).build();
        work.append(&left);
        work.append(&buttons);

        let words = style::text(&t("work.hidden"), &[], false);
        words.set_max_width_chars(-1);
        words.set_width_chars(24);
        words.set_hexpand(true);
        let again = small_button(&t("work.show"));
        let said = gtk4::Box::builder().spacing(style::px(8)).build();
        said.append(&words);
        said.append(&again);

        let frame = column();
        frame.set_css_classes(&["glass", "edge-system", "work-panel"]);
        frame.set_accessible_role(gtk4::AccessibleRole::Region);
        frame.update_property(&[gtk4::accessible::Property::Label(&t("work.title"))]);
        frame.append(&work);
        frame.append(&said);
        let root = column();
        root.set_margin_start(style::px(20));
        root.set_margin_end(style::px(20));
        root.set_margin_top(style::px(4));
        root.set_margin_bottom(style::px(12));
        // As wide as Home's tiles.
        root.append(
            &adw::Clamp::builder()
                .maximum_size(960)
                .tightening_threshold(960)
                .child(&frame)
                .build(),
        );
        root.set_visible(false);

        let ui = Rc::new(PanelUi {
            texts: texts.clone(),
            model: RefCell::new(Panel::default()),
            root,
            all: column(),
            page: page.clone(),
            title,
            scale: Cell::new(style::scale()),
            work,
            said,
            list,
            scroll,
            more,
            again,
            hide: hide.clone(),
            lines: RefCell::new(Vec::new()),
        });
        let u = Rc::downgrade(&ui);
        hide.connect_clicked(move |b| {
            let Some(u) = u.upgrade() else { return };
            let keys = by_keyboard(b);
            let show = u.model.borrow_mut().hide(dialogs::now());
            u.draw(&show);
            if keys {
                u.again.grab_focus();
            }
            show_switch(&u);
        });
        let u = Rc::downgrade(&ui);
        ui.again.connect_clicked(move |b| {
            let Some(u) = u.upgrade() else { return };
            let keys = by_keyboard(b);
            u.again();
            if keys {
                u.hide.grab_focus();
            }
        });
        let u = Rc::downgrade(&ui);
        ui.more.connect_clicked(move |_| {
            let Some(u) = u.upgrade() else { return };
            let show = u.model.borrow_mut().toggle_all();
            u.draw(&show);
        });
        ui
    }

    /// How many lines fit under Home before it has to scroll, and whether
    /// the heading does.
    fn fits(&self) -> (usize, bool) {
        let (width, height) = (self.all.width(), self.all.height());
        if height <= 0 {
            return (LINES, true);
        }
        // Past what scrolls: that asks for no height of its own.
        let mut page = self.page.clone();
        while page.is::<gtk4::ScrolledWindow>() || page.is::<gtk4::Viewport>() {
            let Some(c) = page.first_child() else { break };
            page = c;
        }
        let (_, page, _, _) = page.measure(gtk4::Orientation::Vertical, width);
        fit(height - page, style::px(40), style::px(26))
    }

    fn again(&self) {
        let show = self.model.borrow_mut().show_again();
        self.draw(&show);
        show_switch(self);
    }

    fn draw(&self, show: &Show) {
        self.root.set_visible(*show != Show::Nothing);
        self.said.set_visible(*show == Show::Hidden);
        let Show::Lines { rows, more, all } = show else {
            self.work.set_visible(false);
            return;
        };
        self.work.set_visible(true);
        // It scrolls only when all lines are asked for: with a scroll bar it
        // would be higher than one line.
        self.scroll.set_vscrollbar_policy(if *all {
            gtk4::PolicyType::Automatic
        } else {
            gtk4::PolicyType::Never
        });
        self.more.set_visible(*more > 0);
        self.more.set_label(&if *all {
            self.texts.t("work.less")
        } else {
            self.texts.fill("work.more", &[("n", &more.to_string())])
        });
        let mut lines = self.lines.borrow_mut();
        let scale = style::scale();
        let same = self.scale.replace(scale) == scale
            && lines.len() == rows.len()
            && lines.iter().zip(rows).all(|(l, r)| l.kind == r.kind);
        if !same {
            while let Some(c) = self.list.first_child() {
                self.list.remove(&c);
            }
            *lines = rows.iter().map(Line::new).collect();
            for l in lines.iter() {
                self.list.append(&l.root);
            }
            self.scroll.vadjustment().set_value(0.0);
        }
        let bars = rows.iter().any(|r| r.percent.is_some());
        for (l, r) in lines.iter().zip(rows) {
            l.set(r, bars);
        }
    }
}
