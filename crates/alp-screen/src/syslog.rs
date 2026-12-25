// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Advanced > System log (owner, 2026-12-25): what happens behind
//! the screen, this start and the four before it, in large words, so that it
//! can be photographed. Nothing here is changed by reading it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::syslog_view::{Kind, Line, STARTS, lines, programs, shown};
use gtk4::{gio, glib, prelude::*};
use serde_json::json;

use crate::dialogs::Ctx;
use crate::style;

/// The page's name in the window's stack.
const PAGE: &str = "syslog";

pub struct SysLogUi {
    ctx: Ctx,
    start: Cell<u8>,
    /// Counts the questions: a late answer to an older one is not shown.
    seq: Cell<u32>,
    text: RefCell<Vec<Line>>,
    rows: gio::ListStore,
    view: gtk4::ListView,
    program: gtk4::DropDown,
    names: RefCell<Vec<String>>,
    problems: gtk4::ToggleButton,
    says: gtk4::Label,
    spin: gtk4::Spinner,
    filling: Cell<bool>,
    from: RefCell<String>,
}

impl SysLogUi {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let col = |space: i32| {
            gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(space))
                .build()
        };
        let pick = |key: &str| {
            gtk4::ToggleButton::builder()
                .label(ctx.t(key))
                .css_classes(["pill", "small-btn"])
                .build()
        };
        let body = col(10);
        body.append(&style::text(&ctx.t("syslog.title"), &["title-set"], false));
        // Which start.
        let line = gtk4::Box::builder().spacing(style::px(8)).build();
        style::wrap(&line, 8);
        let mut starts: Vec<gtk4::ToggleButton> = Vec::new();
        for k in STARTS {
            let b = pick(k);
            match starts.first() {
                Some(first) => b.set_group(Some(first)),
                None => b.set_active(true),
            }
            line.append(&b);
            starts.push(b);
        }
        body.append(&line);
        // What of it.
        let line = gtk4::Box::builder().spacing(style::px(8)).build();
        style::wrap(&line, 8);
        line.add_css_class("syslog-tools");
        let problems = pick("syslog.problems");
        let program = gtk4::DropDown::from_strings(&[&ctx.t("syslog.programs")]);
        style::name(&program, &ctx.t("syslog.programs"));
        let again = style::button(
            "view-refresh-symbolic",
            &ctx.t("syslog.again"),
            &["pill", "small-btn"],
        );
        let save = style::button("alp:imp", &ctx.t("errs.save"), &["pill", "small-btn"]);
        let spin = gtk4::Spinner::new();
        for w in [
            problems.upcast_ref::<gtk4::Widget>(),
            program.upcast_ref(),
            again.upcast_ref(),
            save.upcast_ref(),
            spin.upcast_ref(),
        ] {
            w.set_valign(gtk4::Align::Center);
            line.append(w);
        }
        body.append(&line);
        let says = style::text("", &["dim-label"], false);
        says.set_visible(false);
        body.append(&says);

        let rows = gio::ListStore::new::<glib::BoxedAnyObject>();
        let f = gtk4::SignalListItemFactory::new();
        f.connect_setup(|_, i| {
            if let Some(i) = i.downcast_ref::<gtk4::ListItem>() {
                let l = gtk4::Label::builder()
                    .xalign(0.0)
                    .wrap(true)
                    .wrap_mode(gtk4::pango::WrapMode::WordChar)
                    .build();
                l.set_direction(gtk4::TextDirection::Ltr);
                i.set_activatable(false);
                i.set_child(Some(&l));
            }
        });
        f.connect_bind(|_, i| {
            let Some(i) = i.downcast_ref::<gtk4::ListItem>() else {
                return;
            };
            if let (Some(l), Some(b)) = (
                i.child().and_downcast::<gtk4::Label>(),
                i.item().and_downcast::<glib::BoxedAnyObject>(),
            ) {
                let x = b.borrow::<Line>();
                l.set_label(&x.text);
                l.set_css_classes(match x.kind {
                    Kind::Title => &["syslog-title"],
                    Kind::Problem => &["syslog-line", "bad"],
                    Kind::Plain => &["syslog-line"],
                });
            }
        });
        let view = gtk4::ListView::builder()
            .model(&gtk4::NoSelection::new(Some(rows.clone())))
            .factory(&f)
            .css_classes(["syslog"])
            .build();
        view.update_property(&[gtk4::accessible::Property::Label(&ctx.t("syslog.title"))]);
        // The list itself scrolls: thousands of lines, only those in sight
        // are drawn.
        let sc = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .child(&view)
            .vexpand(true)
            .build();
        let back = gtk4::Button::builder()
            .label(ctx.t("common.back"))
            .css_classes(["pill", "way-back"])
            .halign(gtk4::Align::End)
            .build();
        style::edge(&body, 4000);
        // After `edge`, which would put a column between the bar and the
        // list; then every line counts as in sight.
        sc.set_margin_start(style::px(24));
        sc.set_margin_end(style::px(24));
        body.append(&sc);
        body.set_margin_top(style::px(14));
        body.set_margin_bottom(style::px(8));
        let page = col(0);
        page.append(&body);
        page.append(&style::foot_bar(back.upcast_ref()));
        ctx.stack.add_named(&page, Some(PAGE));

        let me = Rc::new(Self {
            ctx: ctx.clone(),
            start: Cell::new(0),
            seq: Cell::new(0),
            text: RefCell::default(),
            rows,
            view,
            program,
            names: RefCell::default(),
            problems,
            says,
            spin,
            filling: Cell::new(false),
            from: RefCell::new("home".into()),
        });
        for (n, b) in starts.iter().enumerate() {
            let me = me.clone();
            b.connect_toggled(move |b| {
                if b.is_active() && me.start.replace(n as u8) != n as u8 {
                    me.read();
                }
            });
        }
        let m = me.clone();
        me.problems.connect_toggled(move |_| m.draw());
        let m = me.clone();
        me.program.connect_selected_notify(move |_| {
            if !m.filling.get() {
                m.draw();
            }
        });
        let m = me.clone();
        again.connect_clicked(move |_| m.read());
        let m = me.clone();
        save.connect_clicked(move |b| m.save(b));
        let m = me.clone();
        back.connect_clicked(move |_| {
            let from = m.from.borrow().clone();
            m.ctx.stack.set_visible_child_name(&from);
        });
        me
    }

    /// Shows the page; Back leads to the page that was open.
    pub fn open(self: &Rc<Self>) {
        let now = self.ctx.stack.visible_child_name().unwrap_or_default();
        if now != PAGE {
            *self.from.borrow_mut() = now.to_string();
        }
        self.ctx.stack.set_visible_child_name(PAGE);
        self.read();
    }

    fn say(&self, words: &str) {
        self.says.set_label(words);
        self.says.set_visible(!words.is_empty());
    }

    fn read(self: &Rc<Self>) {
        let my = self.seq.get().wrapping_add(1);
        self.seq.set(my);
        self.spin.start();
        self.say("");
        let path = format!("live/log/system?start={}", self.start.get());
        let me = self.clone();
        self.ctx.run(
            move |c| c.get_slow(&path),
            move |r| {
                if me.seq.get() != my {
                    return;
                }
                me.spin.stop();
                let text = match r {
                    Ok(v) => v["text"].as_str().unwrap_or_default().to_string(),
                    Err(e) => {
                        me.say(&me.ctx.err_text(&e));
                        String::new()
                    }
                };
                me.text.replace(lines(&text));
                me.fill_programs();
                me.draw();
            },
        );
    }

    /// The programs in the menu; the chosen one stays while it is there.
    fn fill_programs(&self) {
        let was = self.chosen();
        let names = programs(&self.text.borrow());
        let all = self.ctx.t("syslog.programs");
        let mut words = vec![all.as_str()];
        words.extend(names.iter().map(String::as_str));
        let at = was
            .and_then(|w| names.iter().position(|n| *n == w))
            .map_or(0, |n| n as u32 + 1);
        self.filling.set(true);
        self.program.set_model(Some(&gtk4::StringList::new(&words)));
        self.program.set_selected(at);
        self.filling.set(false);
        self.names.replace(names);
    }

    fn chosen(&self) -> Option<String> {
        let n = (self.program.selected() as usize).checked_sub(1)?;
        self.names.borrow().get(n).cloned()
    }

    fn draw(&self) {
        let chosen = self.chosen();
        let text = self.text.borrow();
        let now: Vec<glib::BoxedAnyObject> =
            shown(&text, self.problems.is_active(), chosen.as_deref())
                .into_iter()
                .cloned()
                .map(glib::BoxedAnyObject::new)
                .collect();
        if now.is_empty() && !text.is_empty() {
            self.say(&self.ctx.t("syslog.nothing"));
        } else if !text.is_empty() {
            self.say("");
        }
        let n = now.len() as u32;
        self.rows.splice(0, self.rows.n_items(), &now);
        // The newest lines are the last ones.
        if n > 0 {
            // Only once it has its place on the screen does the list know how
            // long it is; before that nothing scrolls.
            let tries = Cell::new(0);
            self.view.add_tick_callback(move |v, _| {
                tries.set(tries.get() + 1);
                let at = v.vadjustment();
                let ready = at.as_ref().is_some_and(|a| a.upper() > a.page_size());
                if ready && tries.get() > 2 {
                    v.scroll_to(n - 1, gtk4::ListScrollFlags::NONE, None);
                }
                if tries.get() > 300 || ready && tries.get() > 12 {
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
        }
    }

    fn save(self: &Rc<Self>, b: &gtk4::Button) {
        b.set_sensitive(false);
        self.spin.start();
        let (me, b) = (self.clone(), b.clone());
        self.ctx.run(
            |c| c.post_slow("live/report/save", &json!({})),
            move |r| {
                b.set_sensitive(true);
                me.spin.stop();
                me.say(&match r {
                    Ok(_) => me.ctx.t("errs.saved"),
                    Err(e) => me.ctx.err_text(&e),
                });
            },
        );
    }
}
