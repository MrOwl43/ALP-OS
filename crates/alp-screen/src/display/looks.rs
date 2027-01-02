// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Display (demo 0.28): the colour of buttons and switches, the
//! colours of Home and the lock screen, and the person's own photos behind
//! Home.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::colours::{Behind, Colours, Kind, swatch};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

pub struct Looks {
    ctx: Ctx,
    rows: Vec<gtk4::Widget>,
    swatches: Vec<(Kind, Vec<gtk4::ToggleButton>)>,
    behind_row: adw::ActionRow,
    best_row: adw::ActionRow,
    /// Opens Files at the photos that suit a background.
    on_best: RefCell<Option<Rc<dyn Fn()>>>,
    colour_btn: gtk4::Button,
    behind: Cell<Behind>,
    /// Buttons are being set from the state, not by the person.
    quiet: Cell<bool>,
}

fn suffix() -> gtk4::Box {
    gtk4::Box::builder()
        .spacing(style::px(8))
        .valign(gtk4::Align::Center)
        .build()
}

impl Looks {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let mut rows = Vec::new();
        let mut swatches = Vec::new();
        for k in Kind::ALL {
            let title = ctx.t(k.title());
            let row = crate::icon_row(&title, "alp:sparkle", Tone::Violet);
            if k == Kind::Accent {
                row.set_subtitle(&ctx.t("look.accent.d"));
            }
            let all = suffix();
            let mut buttons: Vec<gtk4::ToggleButton> = Vec::new();
            for (n, name) in k.names().into_iter().enumerate() {
                let b = gtk4::ToggleButton::builder()
                    .css_classes(if k == Kind::Accent {
                        vec!["swatch".to_string(), swatch(k, n)]
                    } else {
                        vec!["swatch".to_string(), "paper".to_string(), swatch(k, n)]
                    })
                    .valign(gtk4::Align::Center)
                    .build();
                if let Some(first) = buttons.first() {
                    b.set_group(Some(first));
                }
                let word = ctx.t(&k.name_key(name));
                style::name(&b, &format!("{title}: {word}"));
                b.set_tooltip_text(Some(&word));
                all.append(&b);
                buttons.push(b);
            }
            row.add_suffix(&all);
            rows.push(row.upcast());
            swatches.push((k, buttons));
        }
        let behind_row = crate::icon_row(&ctx.t("look.behind"), "alp:pics", Tone::Blue);
        let button = |key: &str| {
            gtk4::Button::builder()
                .label(ctx.t(key))
                .valign(gtk4::Align::Center)
                .build()
        };
        let photos = button("files3.choose");
        let colour_btn = button("look.behind.use");
        let all = suffix();
        for b in [&photos, &colour_btn] {
            all.append(b);
        }
        behind_row.add_suffix(&all);
        rows.push(behind_row.clone().upcast());
        // Demo 0.70: smart search looks for photos that suit.
        let best_row = crate::icon_row(&ctx.t("look.best"), "alp:sparkle", Tone::Violet);
        let find = button("look.best.find");
        best_row.add_suffix(&find);
        style::help_suffix(
            &best_row,
            &style::Help::new(&ctx.t("look.best.help"), &ctx.t("look.best")),
        );
        rows.push(best_row.clone().upcast());

        let me = Rc::new(Looks {
            ctx: ctx.clone(),
            rows,
            swatches,
            behind_row,
            best_row,
            on_best: RefCell::default(),
            colour_btn: colour_btn.clone(),
            behind: Cell::default(),
            quiet: Cell::new(false),
        });
        for (k, buttons) in &me.swatches {
            for (n, b) in buttons.iter().enumerate() {
                let (w, k) = (Rc::downgrade(&me), *k);
                b.connect_toggled(move |b| {
                    if let Some(me) = w.upgrade()
                        && b.is_active()
                        && !me.quiet.get()
                    {
                        me.choose(k, n);
                    }
                });
            }
        }
        for (b, f) in [
            (
                &photos,
                (|me| crate::photo_chooser::open(&me.ctx, &me.behind_row)) as fn(&Rc<Self>),
            ),
            (&colour_btn, |me| me.set_behind(json!({}))),
            (&find, |me| {
                let f = me.on_best.borrow().clone();
                if let Some(f) = f {
                    f();
                }
            }),
        ] {
            let w = Rc::downgrade(&me);
            b.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    f(&me);
                }
            });
        }
        me.draw(Colours::DEFAULT, Behind::Colour);
        me
    }

    pub fn set_on_best(&self, f: impl Fn() + 'static) {
        self.on_best.replace(Some(Rc::new(f)));
    }

    pub fn rows(&self) -> &[gtk4::Widget] {
        &self.rows
    }

    pub fn update(&self, w: &Value) {
        let has = |f: &str| {
            w["features"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == f))
        };
        for r in &self.rows[..Kind::ALL.len()] {
            r.set_visible(has("colors"));
        }
        let photos = has("home_photos") && w["archive"]["state"] == "open";
        self.behind_row.set_visible(photos);
        // Without smart search nobody can look for them.
        let smart = alp_screen::search_view::home(w).is_some_and(|(s, _)| s.on);
        self.best_row.set_visible(photos && smart);
        self.draw(Colours::from_state(w), Behind::from_state(w));
    }

    fn draw(&self, c: Colours, b: Behind) {
        self.quiet.set(true);
        for (k, buttons) in &self.swatches {
            if let Some(x) = buttons.get(c.of(*k)) {
                x.set_active(true);
            }
        }
        self.quiet.set(false);
        self.behind.set(b);
        self.colour_btn.set_visible(b != Behind::Colour);
        self.behind_row.set_subtitle(&match b {
            Behind::Colour => self.ctx.t("look.behind.colour"),
            Behind::Photos { photos, .. } if photos > 1 => self
                .ctx
                .fill("look.behind.many", &[("n", &photos.to_string())]),
            _ => self.ctx.t("look.behind.one"),
        });
    }

    /// At once on the screen, then kept by alpd; if it cannot keep it, the
    /// colour goes back.
    fn choose(self: &Rc<Self>, k: Kind, n: usize) {
        let old = style::colours();
        style::set_colours(old.with(k, n));
        let me = self.clone();
        let mut ask = json!({});
        ask[k.pref()] = k.names()[n].into();
        self.ctx.post("live/prefs", ask, move |r| match r {
            Ok(_) => {
                me.ctx.note.set("");
                // A colour for Home takes the photo away, as in the demo.
                if k == Kind::Home && me.behind.get() != Behind::Colour {
                    me.set_behind(json!({}));
                } else {
                    me.ctx.refresh();
                }
            }
            Err(e) => {
                // Only this one, and not when another was chosen since.
                let now = style::colours();
                if now.of(k) == n {
                    let back = now.with(k, old.of(k));
                    style::set_colours(back);
                    me.draw(back, me.behind.get());
                }
                me.ctx.fail(&e);
            }
        });
    }

    fn set_behind(self: &Rc<Self>, ask: Value) {
        let me = self.clone();
        self.ctx
            .post("live/home/background", ask, move |r| match r {
                Ok(_) => {
                    me.ctx.note.set("");
                    me.ctx.refresh();
                }
                Err(e) => me.ctx.fail(&e),
            });
    }
}
