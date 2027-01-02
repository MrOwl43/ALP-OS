// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Display (0.2.7): what the lock screen shows, the photo frame,
//! lock after, natural scrolling, the screen (resolution with the 15 second
//! "Keep this resolution?" question, and scale, chosen apart like the usual
//! desktop Display settings; also opened from Welcome) and the home
//! background.

pub mod appearance;
pub mod brightness;
pub mod keyboard;
mod looks;
pub mod mouse;
pub mod screenoff;
pub mod sound;
mod status;
pub mod wallpaper;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::colours::Colours;
use alp_screen::set::{self, DisplayPrefs, LocalPrefs, Mode};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

/// Told the text size picked on this screen.
type ScaleHook = Rc<dyn Fn(f64, Vec<(&'static str, f64)>)>;

pub struct DisplayUi {
    ctx: Ctx,
    pub page: adw::PreferencesPage,
    lock_group: adw::PreferencesGroup,
    lock_rows: Vec<(&'static str, adw::SwitchRow)>,
    saver: adw::SwitchRow,
    activity: adw::SwitchRow,
    work: Rc<crate::work_panel::Switch>,
    idle: adw::ComboRow,
    /// The seconds behind each entry of the "Lock after" list (the usual
    /// choices, plus the current value when it is none of them).
    idle_values: RefCell<Vec<u64>>,
    idle_plain: adw::ActionRow,
    screen: Rc<ScreenRows>,
    /// Refresh the screen, and the status window (demo 0.36).
    status: Rc<status::StatusRows>,
    own: Rc<looks::Looks>,
    last: RefCell<Option<(DisplayPrefs, LocalPrefs)>>,
    /// A control is being set from the state, not by the person.
    quiet: Cell<bool>,
    /// What the lock screen is to hide, while alpd was not told all of it.
    hide_want: RefCell<Option<Vec<String>>>,
    hide_sent: Cell<bool>,
}

/// Sets the text and control size of the whole screen: what was chosen for
/// the screen in front, else what suits it (alpd knows both).
pub fn apply_scale(w: &Value) {
    let p = DisplayPrefs::from_state(w);
    style::set_scale(p.scale.or(p.auto_scale).unwrap_or(1.0));
    style::set_dark(p.dark);
    style::motion::set_less(w["prefs"]["less_motion"] == true);
    style::motion::set_computer(w["system"]["battery"]["percent"].is_number());
    style::set_colours(Colours::from_state(w));
    wallpaper::update(w);
}

impl DisplayUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let page = adw::PreferencesPage::new();
        page.set_vexpand(true);
        // As in demo 0.28: Appearance, then the display settings.
        let looks = adw::PreferencesGroup::builder()
            .title(ctx.t("disp.look"))
            .build();
        looks.add(&appearance::theme_row(ctx));
        let own = looks::Looks::new(ctx);
        for r in own.rows() {
            looks.add(r);
        }
        looks.add(&appearance::motion_row(ctx));
        page.add(&looks);
        let status = status::StatusRows::new(ctx);
        page.add(&status.freeze);
        page.add(&status.group);
        let screen = ScreenRows::new(ctx);
        page.add(&screen.group);

        // What a person who has not signed in may see.
        let lock_group = adw::PreferencesGroup::builder()
            .title(ctx.t("set.lockshow").trim_end_matches('.'))
            .description(ctx.t("set.lockshow.d"))
            .build();
        style::group_more(&lock_group);
        let mut lock_rows = Vec::new();
        for (k, icon) in [
            ("phones", "phone-symbolic"),
            ("network", "network-wireless-symbolic"),
            ("space", "drive-harddisk-symbolic"),
            ("backup", "object-select-symbolic"),
        ] {
            let r = adw::SwitchRow::builder()
                .title(ctx.t(&format!("set.lockshow.{k}")))
                .subtitle(ctx.t(&format!("set.lockshow.{k}.d")))
                .build();
            r.add_prefix(&style::chip(icon, Tone::Blue, 20));
            lock_group.add(&r);
            lock_rows.push((k, r));
        }
        page.add(&lock_group);

        let g = adw::PreferencesGroup::new();
        let saver = adw::SwitchRow::builder()
            .title(ctx.t("set.saver"))
            .subtitle(ctx.t("set.saver.d"))
            .build();
        saver.add_prefix(&style::chip("image-x-generic-symbolic", Tone::Violet, 20));
        g.add(&saver);
        let activity = adw::SwitchRow::builder()
            .title(crate::setup::text(
                &ctx.texts,
                "set.activity",
                "Show live activity",
            ))
            .subtitle(crate::setup::text(
                &ctx.texts,
                "set.activity.d",
                "Network and disk graphs on the lock screen.",
            ))
            .build();
        activity.add_prefix(&style::chip(
            "network-transmit-receive-symbolic",
            Tone::Blue,
            20,
        ));
        g.add(&activity);
        let work = crate::work_panel::Switch::new(ctx);
        g.add(&work.row);

        let mins = gtk4::StringList::new(&[]);
        for v in set::IDLE_CHOICES {
            mins.append(&ctx.fill("set.lockafter.min", &[("n", &(v / 60).to_string())]));
        }
        let idle = adw::ComboRow::builder()
            .title(ctx.t("set.lockafter"))
            .model(&mins)
            .build();
        crate::style::as_select(&idle);
        idle.add_prefix(&style::chip("system-lock-screen-symbolic", Tone::Teal, 20));
        let idle_plain = crate::icon_row(
            &ctx.t("set.lockafter"),
            "system-lock-screen-symbolic",
            Tone::Teal,
        );
        g.add(&idle);
        g.add(&idle_plain);

        // Natural scrolling moved to Mouse and touchpad (demo 0.36).
        page.add(&g);

        let ui = Rc::new(DisplayUi {
            ctx: ctx.clone(),
            page,
            lock_group,
            lock_rows,
            saver,
            activity,
            work,
            idle,
            idle_values: RefCell::new(set::IDLE_CHOICES.to_vec()),
            idle_plain,
            screen,
            status,
            own,
            last: RefCell::new(None),
            quiet: Cell::new(false),
            hide_want: RefCell::new(None),
            hide_sent: Cell::new(false),
        });
        ui.connect();
        ui
    }

    fn connect(self: &Rc<Self>) {
        for (k, row) in &self.lock_rows {
            let (u, k) = (self.clone(), *k);
            row.connect_active_notify(move |r| {
                if u.quiet.get() {
                    return;
                }
                let cur = u.hide_now();
                *u.hide_want.borrow_mut() = Some(set::lock_hide_after(&cur, k, r.is_active()));
                u.send_hide();
            });
        }
        let u = self.clone();
        self.saver.connect_active_notify(move |r| {
            if u.quiet.get() {
                return;
            }
            let p = LocalPrefs {
                saver: r.is_active(),
                ..u.ctx.local.get()
            };
            u.keep_local(p);
        });
        let u = self.clone();
        self.activity.connect_active_notify(move |r| {
            if u.quiet.get() {
                return;
            }
            let p = LocalPrefs {
                activity: r.is_active(),
                ..u.ctx.local.get()
            };
            u.keep_local(p);
        });
        let u = self.clone();
        self.idle.connect_selected_notify(move |r| {
            if u.quiet.get() {
                return;
            }
            let Some(v) = u.idle_values.borrow().get(r.selected() as usize).copied() else {
                return;
            };
            if u.last.borrow().as_ref().is_some_and(|l| l.0.idle == v) {
                return;
            }
            let u2 = u.clone();
            u.ctx.post(
                "live/prefs",
                json!({"idle_lock_seconds": v}),
                move |res| match res {
                    Ok(_) => {
                        u2.ctx.note.set("");
                        u2.ctx.refresh();
                    }
                    Err(e) => {
                        // Back to the time that holds.
                        let now = u2.last.borrow().as_ref().map(|l| l.0.idle);
                        let at = u2.idle_values.borrow().iter().position(|v| Some(*v) == now);
                        if let Some(i) = at {
                            u2.set_quiet(|| u2.idle.set_selected(i as u32));
                        }
                        u2.ctx.fail(&e);
                    }
                },
            );
        });
    }

    /// Keeps what this screen remembers by itself (a few bytes). Not
    /// written: the switches go back, and it is told.
    fn keep_local(&self, p: LocalPrefs) {
        if let Err(e) = p.save(&set::prefs_path()) {
            eprintln!("alp-screen: the screen's settings: {e}");
            let now = self.ctx.local.get();
            self.set_quiet(|| {
                self.saver.set_active(now.saver);
                self.activity.set_active(now.activity);
            });
            self.ctx.fail(&crate::account::local_error("internal"));
            return;
        }
        self.ctx.local.set(p);
    }

    /// What the lock screen hides, with the changes still on their way.
    fn hide_now(&self) -> Vec<String> {
        self.hide_want.borrow().clone().unwrap_or_else(|| {
            let last = self.last.borrow();
            last.as_ref()
                .map(|l| l.0.lock_hide.clone())
                .unwrap_or_default()
        })
    }

    /// alpd has this list now.
    fn told_hide(&self, list: Vec<String>) {
        let mut last = self.last.borrow_mut();
        if let Some(l) = last.as_mut() {
            l.0.lock_hide = list;
        }
    }

    fn draw_hide(&self) {
        let hide = self.hide_now();
        self.set_quiet(|| {
            for (k, r) in &self.lock_rows {
                r.set_active(!hide.iter().any(|h| h == k));
            }
        });
    }

    /// Sends the whole list, one request at a time; what changed meanwhile
    /// goes with the next one.
    fn send_hide(self: &Rc<Self>) {
        let Some(list) = self.hide_want.borrow().clone() else {
            return;
        };
        if self.hide_sent.replace(true) {
            return;
        }
        let u = self.clone();
        self.ctx
            .post("live/prefs", json!({"lock_hide": list}), move |r| {
                u.hide_sent.set(false);
                match r {
                    Ok(_) if u.hide_want.borrow().as_ref() == Some(&list) => {
                        u.told_hide(list);
                        u.hide_want.replace(None);
                        u.ctx.note.set("");
                        u.ctx.refresh();
                    }
                    Ok(_) => {
                        u.told_hide(list);
                        u.send_hide();
                    }
                    Err(e) => {
                        u.hide_want.replace(None);
                        u.draw_hide();
                        u.ctx.fail(&e);
                    }
                }
            });
    }

    fn set_quiet(&self, f: impl FnOnce()) {
        self.quiet.set(true);
        f();
        self.quiet.set(false);
    }

    /// Reads the state.
    pub fn update(self: &Rc<Self>, w: &Value, local: LocalPrefs) {
        apply_scale(w);
        self.screen.update(w);
        self.own.update(w);
        self.status.update(w);
        self.work.show(w);
        let p = DisplayPrefs::from_state(w);
        if self.last.borrow().as_ref() == Some(&(p.clone(), local)) {
            return;
        }
        *self.last.borrow_mut() = Some((p.clone(), local));
        self.draw_hide();
        self.set_quiet(|| {
            self.lock_group.set_visible(p.lock_hide_pref);
            self.saver.set_active(local.saver);
            self.activity.set_active(local.activity);
            let mins = p.idle.div_ceil(60).max(1);
            self.idle.set_visible(p.idle_pref);
            self.idle_plain.set_visible(!p.idle_pref);
            self.idle_plain.set_subtitle(
                &self
                    .ctx
                    .fill("set.lockafter.d", &[("n", &mins.to_string())]),
            );
            self.idle.set_subtitle(
                &self
                    .ctx
                    .fill("set.lockafter.d", &[("n", &mins.to_string())]),
            );
            let mut values = set::IDLE_CHOICES.to_vec();
            if !values.contains(&p.idle) {
                values.push(p.idle);
                values.sort_unstable();
            }
            if *self.idle_values.borrow() != values
                || self.idle.model().is_none_or(|m| m.n_items() == 0)
            {
                let list = gtk4::StringList::new(&[]);
                for v in &values {
                    list.append(
                        &self
                            .ctx
                            .fill("set.lockafter.min", &[("n", &(v.div_ceil(60)).to_string())]),
                    );
                }
                self.idle.set_model(Some(&list));
                *self.idle_values.borrow_mut() = values.clone();
            }
            if let Some(i) = values.iter().position(|v| *v == p.idle) {
                self.idle.set_selected(i as u32);
            }
        });
    }
}

/// "1366 × 768", as the list of sizes writes it.
fn size_now() -> String {
    let (w, h) = style::screen_size();
    format!("{w} × {h}")
}

/// Resolution and scale, chosen apart (owner, 0.2.87): in Settings >
/// Display and in a small window from Welcome (one per place).
pub struct ScreenRows {
    ctx: Ctx,
    pub group: adw::PreferencesGroup,
    scale: adw::ComboRow,
    res: adw::ComboRow,
    note: style::Note,
    /// The list now shown: the scale behind each entry (after them stands
    /// "Custom") and the recommended one.
    listed: RefCell<Option<(Vec<f64>, f64)>>,
    modes: RefCell<Vec<Mode>>,
    modes_asked: Cell<bool>,
    modes_failed: Cell<Option<std::time::Instant>>,
    last: RefCell<Option<DisplayPrefs>>,
    quiet: Cell<bool>,
    compact: bool,
    /// Settings only, not Welcome.
    bright: Option<Rc<brightness::Brightness>>,
    /// Told the scale at every change (the sizes on "More options").
    on_scale: RefCell<Option<ScaleHook>>,
    /// Welcome's "Screen settings" window, made when first opened.
    window: RefCell<Option<adw::Dialog>>,
}

impl ScreenRows {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        Self::build(ctx, false)
    }

    /// For Welcome: the rows open in a window of their own
    /// ([`appearance::size_row`]); the group holds only the error line.
    pub fn compact(ctx: &Ctx) -> Rc<Self> {
        Self::build(ctx, true)
    }

    fn build(ctx: &Ctx, compact: bool) -> Rc<Self> {
        let group = adw::PreferencesGroup::new();
        if !compact {
            group.set_title(&ctx.t("disp.settings"));
        }
        let res = adw::ComboRow::builder()
            .title(ctx.t("set.res"))
            .subtitle(ctx.t("disp.res.loading"))
            // The size it has, until the list is here.
            .model(&gtk4::StringList::new(&[&size_now()]))
            .visible(false)
            .build();
        crate::style::as_select(&res);
        if compact {
            res.set_subtitle(&ctx.t("disp.res.more"));
            res.set_subtitle_lines(0);
        } else {
            res.add_prefix(&style::chip("video-display-symbolic", Tone::Blue, 20));
        }
        let scale = adw::ComboRow::builder()
            .title(ctx.t("disp.size"))
            .subtitle(ctx.t("disp.scale.d"))
            .model(&gtk4::StringList::new(&[]))
            .build();
        crate::style::as_select(&scale);
        if compact {
            scale.set_title(&ctx.t("disp.scale"));
            scale.set_subtitle(&ctx.t("disp.scale.more"));
        } else {
            scale.add_prefix(&style::chip("zoom-in-symbolic", Tone::Blue, 20));
        }
        let bright = (!compact).then(|| brightness::Brightness::new(ctx));
        if !compact {
            group.add(&scale);
            group.add(&res);
        }
        if let Some(b) = &bright {
            group.add(&b.row);
        }
        let note = style::Note::new("bad", "");
        note.root.set_margin_top(style::px(8));
        group.add(&note.root);
        let u = Rc::new(ScreenRows {
            ctx: ctx.clone(),
            group,
            scale,
            res,
            note,
            listed: RefCell::default(),
            modes: RefCell::new(Vec::new()),
            modes_asked: Cell::new(false),
            modes_failed: Cell::new(None),
            last: RefCell::new(None),
            quiet: Cell::new(false),
            compact,
            bright,
            on_scale: RefCell::new(None),
            window: RefCell::new(None),
        });
        // Compact: the group holds only the error line, shown with it.
        u.group.set_visible(!compact);
        u.show_scale();
        {
            let v = u.clone();
            u.scale.connect_selected_notify(move |r| {
                if v.quiet.get() {
                    return;
                }
                let listed = v.listed.borrow();
                let want = listed
                    .as_ref()
                    .and_then(|(l, _)| l.get(r.selected() as usize));
                let want = want.copied();
                drop(listed);
                // Not inside the click: the list may not be replaced while
                // it is still closing (GTK crashes).
                let (v, r) = (v.clone(), r.clone());
                gtk4::glib::idle_add_local_once(move || match want {
                    Some(want) => v.choose_scale(want),
                    None => {
                        v.show_scale();
                        v.ask_own_scale(&r);
                    }
                });
            });
            let v = u.clone();
            u.res.connect_selected_notify(move |r| {
                if v.quiet.get() {
                    return;
                }
                let m = v.modes.borrow().get(r.selected() as usize).cloned();
                if let Some(m) = m
                    && !m.current
                {
                    v.change_mode(&m);
                }
            });
        }
        u
    }

    /// Calls `f` with the scale now and after every change.
    fn on_scale(&self, f: impl Fn(f64, Vec<(&'static str, f64)>) + 'static) {
        f(self.scale_now(), self.sizes());
        *self.on_scale.borrow_mut() = Some(Rc::new(f));
    }

    /// The largest size this screen has room for.
    fn most(&self) -> f64 {
        set::most_scale(style::screen_size())
    }

    /// What suits this screen.
    fn auto(&self) -> f64 {
        let last = self.last.borrow();
        let auto = last.as_ref().and_then(|l| l.auto_scale);
        auto.unwrap_or(1.0).min(self.most())
    }

    /// Small to Extra large on this screen.
    fn sizes(&self) -> Vec<(&'static str, f64)> {
        set::text_sizes(self.auto(), self.most())
    }

    fn scale_now(&self) -> f64 {
        self.last
            .borrow()
            .as_ref()
            .and_then(|l| l.scale.or(l.auto_scale))
            .unwrap_or(1.0)
            .min(self.most())
    }

    /// The person picked a scale: alpd keeps it for this screen.
    fn choose_scale(self: &Rc<Self>, want: f64) {
        if (self.scale_now() - want).abs() < 0.001 {
            return;
        }
        let v = self.clone();
        let save = set::scale_to_save(want, self.auto());
        self.ctx
            .post("live/prefs", json!({ "ui_scale": save }), move |res| {
                match res {
                    Ok(_) => {
                        v.note.set("");
                        v.group.set_visible(!v.compact);
                        v.ctx.refresh();
                    }
                    Err(e) => {
                        // Back to the size that holds.
                        v.show_scale();
                        v.fail(&e);
                    }
                }
            });
    }

    /// "Custom…": any whole percent this screen has room for.
    fn ask_own_scale(self: &Rc<Self>, from: &impl IsA<gtk4::Widget>) {
        let t = &self.ctx;
        let percent = |s: f64| (s * 100.0).round();
        let (least, most) = (percent(set::SCALE_STEPS[0]), percent(self.most()));
        let spin = gtk4::SpinButton::with_range(least, most, 1.0);
        spin.set_increments(5.0, 25.0);
        spin.set_value(percent(self.scale_now()));
        spin.set_halign(gtk4::Align::Center);
        spin.set_activates_default(true);
        style::name(&spin, &t.t("disp.scale"));
        let range = [("a", least.to_string()), ("b", most.to_string())];
        let range: Vec<(&str, &str)> = range.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let d = adw::AlertDialog::new(
            Some(&t.t("disp.scale.own")),
            Some(&t.fill("disp.scale.own.d", &range)),
        );
        d.set_extra_child(Some(&spin));
        d.add_responses(&[
            ("cancel", &t.t("common.cancel")),
            ("ok", &t.t("disp.scale.own.ok")),
        ]);
        d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("ok"));
        d.set_close_response("cancel");
        let v = self.clone();
        d.connect_response(None, move |_, r| {
            if r == "ok" {
                spin.update(); // What was typed and not yet left.
                v.choose_scale(spin.value().round() / 100.0);
            }
        });
        d.present(Some(from));
    }

    /// Resolution and scale in a small window over Welcome (demo 0.28:
    /// "Screen settings").
    fn open_window(self: &Rc<Self>, ctx: &Ctx, from: &impl IsA<gtk4::Widget>) {
        if self.window.borrow().is_none() {
            let rows = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(8))
                .build();
            for row in [&self.scale, &self.res] {
                let list = gtk4::ListBox::builder()
                    .selection_mode(gtk4::SelectionMode::None)
                    .css_classes(["boxed-list"])
                    .build();
                list.append(row);
                rows.append(&list);
            }
            let close = gtk4::Button::builder()
                .label(ctx.t("common.done"))
                .css_classes(["suggested-action", "pill"])
                .halign(gtk4::Align::End)
                .build();
            let col = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(14))
                .margin_top(style::px(20))
                .margin_bottom(style::px(20))
                .margin_start(style::px(22))
                .margin_end(style::px(22))
                .css_classes(["alp", "screen-window"])
                .build();
            let head = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(4))
                .build();
            head.append(&style::text(&ctx.t("disp.more"), &["title-2"], false));
            head.append(&style::text(&ctx.t("disp.more.d"), &["dim-label"], false));
            col.append(&head);
            col.append(&rows);
            col.append(&close);
            let d = adw::Dialog::builder()
                .title(ctx.t("disp.more"))
                .child(&col)
                .content_width(style::px(560))
                .build();
            let d2 = d.clone();
            close.connect_clicked(move |_| {
                d2.close();
            });
            *self.window.borrow_mut() = Some(d);
        }
        let d = self.window.borrow().clone();
        if let Some(d) = d {
            d.present(Some(from));
        }
    }

    fn fail(&self, e: &alp_screen::api::ApiError) {
        self.group.set_visible(true);
        self.note.say("bad", &self.ctx.err_text(e));
    }

    /// "25%" … "300%" and "Custom…", with the scale now chosen in it.
    fn show_scale(&self) {
        let (now, auto) = (self.scale_now(), self.auto());
        let scales = set::scale_list(style::screen_size(), now);
        let at = set::scale_index(&scales, now) as u32;
        // The same list stays: a person may have it open.
        if self.listed.replace(Some((scales.clone(), auto))) == Some((scales.clone(), auto)) {
            self.set_quiet(|| self.scale.set_selected(at));
            return;
        }
        let list = gtk4::StringList::new(&[]);
        for s in &scales {
            let n = (s * 100.0).round().to_string();
            list.append(&if (s - auto).abs() < 0.001 {
                self.ctx.fill("disp.scale.rec", &[("n", &n)])
            } else {
                format!("{n}%")
            });
        }
        list.append(&self.ctx.t("disp.scale.custom"));
        self.set_quiet(|| {
            self.scale.set_model(Some(&list));
            self.scale.set_selected(at);
        });
    }

    pub fn update(self: &Rc<Self>, w: &Value) {
        // Here, because this also runs while the screen is locked.
        screenoff::follow(w, self.ctx.local.get().saver);
        keyboard::follow(w);
        sound::ui(&self.ctx).update(w);
        if let Some(b) = &self.bright {
            b.update(w);
        }
        let p = DisplayPrefs::from_state(w);
        // Before the look at what changed: a list that could not be read is
        // asked for again, and one of a screen that went is not kept.
        if !p.modes {
            self.modes_asked.set(false);
        } else if !self.modes_asked.get()
            && self
                .modes_failed
                .get()
                .is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(30))
        {
            self.modes_asked.set(true);
            self.load_modes();
        }
        if self.last.borrow().as_ref() == Some(&p) {
            return;
        }
        *self.last.borrow_mut() = Some(p.clone());
        self.show_scale();
        let hook = self.on_scale.borrow().clone();
        if let Some(f) = hook {
            f(self.scale_now(), self.sizes());
        }
        self.res.set_visible(p.modes);
    }

    fn set_quiet(&self, f: impl FnOnce()) {
        self.quiet.set(true);
        f();
        self.quiet.set(false);
    }

    fn load_modes(self: &Rc<Self>) {
        let u = self.clone();
        self.ctx.run(
            |c| c.get("live/display/modes"),
            move |r| {
                u.res.set_sensitive(true);
                match r {
                    Ok(v) => u.show_modes(set::distinct(set::modes(&v))),
                    Err(e) => {
                        u.res.set_subtitle(&u.ctx.err_text(&e));
                        u.modes_failed.set(Some(std::time::Instant::now()));
                        u.modes_asked.set(false);
                    }
                }
            },
        );
    }

    fn show_modes(&self, modes: Vec<Mode>) {
        // A screen with no other size keeps showing the one it has.
        if modes.is_empty() {
            return self.res.set_sensitive(false);
        }
        let list = gtk4::StringList::new(&[]);
        // Only "1920 × 1080" in the list and the row, so nothing is cut
        // off; the recommended size is named in the line under the title
        // (UX gate 0.2.87).
        for m in &modes {
            list.append(&m.text());
        }
        let sub = match modes.iter().find(|m| m.native) {
            Some(m) => self.ctx.fill("set.res.rec", &[("res", &m.text())]),
            None => self.ctx.t("set.res.d"),
        };
        self.set_quiet(|| {
            self.res.set_model(Some(&list));
            if let Some(i) = modes.iter().position(|m| m.current) {
                self.res.set_selected(i as u32);
            }
            if !self.compact {
                self.res.set_subtitle(&sub);
            }
        });
        // Another resolution has room for other text sizes.
        self.show_scale();
        *self.modes.borrow_mut() = modes;
    }

    /// A new resolution goes back by itself after a few seconds unless
    /// kept.
    fn change_mode(self: &Rc<Self>, m: &Mode) {
        let u = self.clone();
        // One at a time, until it is kept or gone back and read again.
        self.res.set_sensitive(false);
        self.ctx.post(
            "live/display/mode",
            json!({"id": m.id, "width": m.width, "height": m.height}),
            move |r| match r {
                Err(e) => {
                    u.fail(&e);
                    u.load_modes();
                }
                Ok(v) => u.keep_question(set::revert_in(&v)),
            },
        );
    }

    fn keep_question(self: &Rc<Self>, secs: u64) {
        let t = &self.ctx;
        let left = Rc::new(Cell::new(secs));
        let d = adw::AlertDialog::new(
            Some(&t.t("disp.keep.title")),
            Some(&t.fill("disp.keep.left", &[("n", &secs.to_string())])),
        );
        d.add_responses(&[("revert", &t.t("disp.revert")), ("keep", &t.t("disp.keep"))]);
        d.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("keep"));
        d.set_close_response("revert");
        let answered = Rc::new(Cell::new(false));
        {
            let (u, answered) = (self.clone(), answered.clone());
            d.connect_response(None, move |_, r| {
                if answered.replace(true) {
                    return;
                }
                let path = if r == "keep" {
                    "live/display/mode/keep"
                } else {
                    "live/display/mode/revert"
                };
                let u2 = u.clone();
                u.ctx.post(path, json!({}), move |res| {
                    // display.no_pending: alpd already went back.
                    if let Err(e) = res
                        && e.key != "display.no_pending"
                    {
                        u2.fail(&e);
                    }
                    u2.load_modes();
                });
            });
        }
        let (d2, ctx) = (d.clone(), self.ctx.clone());
        glib::timeout_add_seconds_local(1, move || {
            if answered.get() {
                return glib::ControlFlow::Break;
            }
            left.set(left.get().saturating_sub(1));
            if left.get() == 0 {
                d2.close();
                return glib::ControlFlow::Break;
            }
            d2.set_body(&ctx.fill("disp.keep.left", &[("n", &left.get().to_string())]));
            glib::ControlFlow::Continue
        });
        d.present(Some(&self.res));
    }
}
