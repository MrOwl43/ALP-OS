// SPDX-License-Identifier: AGPL-3.0-or-later
//! The screen's look: the owner's clickable demo 0.70, in dark and light.
//!
//! Pages are sheets of paper in a landscape ([`scenery`]), with one pine
//! green for everything that can be pressed; red and amber only where they
//! mean something. Home, its windows and the lock screen stand on the colour
//! the person chose or on their own photo instead. The two colour sets are the demo's `#frame` variables, as named
//! colours ([`DARK`], [`LIGHT`]); every rule of the style sheet uses those
//! names, so a page never sets a colour itself.
//!
//! Accessibility rules kept here:
//! - A colour never stands alone: every status has an icon and words.
//! - Buttons and fields are at least 40 px high (main buttons 48); base
//!   text 12 pt; the demo's grey for small text reaches 4.5:1.
//! - A clear 3 px focus ring for the keyboard.
//! - Icon-only controls carry a spoken name ([`name`]).
//!
//! Icons: the demo's own ([`glyph`], [`chip`], [`hero`]) and the Adwaita symbolic set
//! (package adwaita-icon-theme).

use alp_screen::colours::Colours;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub mod held;
pub mod motion;
mod scenery;
mod wrap;
pub use wrap::wrap;

/// The demo's two appearances (Welcome and Settings > Display).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Look {
    Dark,
    #[default]
    Light,
}

/// What [`install`] starts with, until alpd says what was chosen
/// (`prefs.ui_dark`).
pub struct Theme {
    pub look: Look,
}

impl Theme {
    /// The demo starts light.
    pub const DEFAULT: Theme = Theme { look: Look::Light };
}

/// The demo's dark colours (`#frame.v62`): `a_*` surfaces and texts, `h_*`
/// the icon tile at the top of a page, `i_*` icons.
const DARK: &str = "
@define-color a_bg #17211f; @define-color a_surf #202c2a; @define-color a_surf2 #2b3936;
@define-color a_hov #364844; @define-color a_top #131b1a; @define-color a_txt #f1f4ee;
@define-color a_sub #b9c6bf; @define-color a_mut #94a49c; @define-color a_inp #111918;
@define-color a_line #40524d; @define-color a_sel #24403a; @define-color a_hb #26332f;
@define-color a_paper #18221f; @define-color a_glass rgba(20,29,27,0.85);
@define-color a_sage #28403a; @define-color a_pine #9fd4c2; @define-color a_shade rgba(0,0,0,0.5);
@define-color a_cg #1d4334; @define-color a_cgt #a5e8c5; @define-color a_ca #4a3a17;
@define-color a_cat #ffd98a; @define-color a_cr #4f2320; @define-color a_crt #ffc2b8; @define-color a_last #f0656b;
@define-color a_cb #20404c; @define-color a_cbt #b2def0; @define-color a_vio #dcb5ee;
@define-color a_tea #9fd4c2; @define-color a_hero #26332f;
@define-color a_enc #1d3550; @define-color a_enct #8fc1f7;
@define-color a_open #323a19; @define-color a_opent #c4dc6a;
@define-color a_veil rgba(15,25,23,0.4);
@define-color a_step #9fd4c2; @define-color a_rule rgba(255,255,255,0.12); @define-color a_tile #202c2a;
@define-color h_gr #28403a; @define-color h_or #4a3a17; @define-color h_bl #28403a;
@define-color h_go #f3d489; @define-color h_pu #3a2c4a; @define-color h_lm #323a19;
@define-color i_ok #7fdcaf; @define-color i_warn #ffd98a; @define-color i_or #ffb86b;
@define-color i_bad #ff8f80; @define-color i_blue #9fd4c2; @define-color i_vio #9fd4c2;
@define-color i_tea #9fd4c2; @define-color i_lime #c4dc6a;
@define-color a_dis alpha(@a_acc, 0.42); @define-color a_dis_fg alpha(@a_acc_fg, 0.6);
";

/// The demo's light colours (`#frame.v62.light`).
const LIGHT: &str = "
@define-color a_bg #fbfaf4; @define-color a_surf #ffffff; @define-color a_surf2 #eef0e6;
@define-color a_hov #e1e5d6; @define-color a_top #f6f5ec; @define-color a_txt #16302f;
@define-color a_sub #435a55; @define-color a_mut #536761; @define-color a_inp #ffffff;
@define-color a_line #bccac0; @define-color a_sel #e4eee6; @define-color a_hb #f1f3e8;
@define-color a_paper #fbfaf4; @define-color a_glass rgba(251,250,244,0.88);
@define-color a_sage #e1ece3; @define-color a_pine #1f5c50; @define-color a_shade rgba(23,51,44,0.2);
@define-color a_cg #dcefe1; @define-color a_cgt #175238; @define-color a_ca #fbeccb;
@define-color a_cat #6e4a00; @define-color a_cr #fbe0db; @define-color a_crt #97231a; @define-color a_last #c3202b;
@define-color a_cb #dcebf2; @define-color a_cbt #1b4f68; @define-color a_vio #7b3fc4;
@define-color a_tea #1f5c50; @define-color a_hero #e4eee6;
@define-color a_enc #e2eefb; @define-color a_enct #2563a8;
@define-color a_open #eef3d6; @define-color a_opent #5f6f16;
@define-color a_veil rgba(251,250,244,0.2);
@define-color a_step #1f5c50; @define-color a_rule rgba(22,48,47,0.11); @define-color a_tile #ffffff;
@define-color h_gr #e1ece3; @define-color h_or #fbeccb; @define-color h_bl #e1ece3;
@define-color h_go #f3d489; @define-color h_pu #ead9f3; @define-color h_lm #eef3d6;
@define-color i_ok #23875a; @define-color i_warn #6e4a00; @define-color i_or #a85d00;
@define-color i_bad #b3261e; @define-color i_blue #1f5c50; @define-color i_vio #1f5c50;
@define-color i_tea #1f5c50; @define-color i_lime #5f6f16;
@define-color a_dis alpha(@a_acc, 0.62); @define-color a_dis_fg alpha(@a_acc_fg, 0.9);
";

/// Every rule of the screen; its colours are the names above.
const CSS: &str = concat!(
    include_str!("style/sheet.css"),
    include_str!("style/files.css")
);

/// Opens a done setup step again (main.rs), with the words for its
/// tooltip ("Back to step {n}").
pub type StepJump = Rc<dyn Fn(usize)>;

thread_local! {
    /// The screen's size when it was last on ([`screen_size`]).
    static LAST_SIZE: Cell<(i32, i32)> = const { Cell::new((1366, 768)) };
    /// A click on a done step's dot (owner, 2026-12-01): set by main.rs;
    /// `None` (or [`set_steps_open`] false) leaves the dots as pictures.
    static STEP_JUMP: RefCell<Option<(StepJump, String)>> = const { RefCell::new(None) };
    /// Done steps can be opened again only while nothing is saved yet.
    static STEPS_OPEN: Cell<bool> = const { Cell::new(false) };
    /// The text and control size chosen for this screen (1.0 = 96 dpi).
    static SCALE: Cell<f64> = const { Cell::new(1.0) };
    static PROVIDER: RefCell<Option<gtk4::CssProvider>> = const { RefCell::new(None) };
    static LOOK: Cell<Look> = const { Cell::new(Look::Light) };
    static COLOURS: Cell<Colours> = const { Cell::new(Colours::DEFAULT) };
    /// The demo icons drawn so far (image, id, size at 1.0, colour), drawn
    /// again when the look or the scale changes.
    static DRAWN: RefCell<Vec<Drawn>> = const { RefCell::new(Vec::new()) };
    /// Widgets whose pixel size follows the scale, with their size at 1.0.
    static ICONS: RefCell<Vec<(glib::WeakRef<gtk4::Image>, i32)>> = const { RefCell::new(Vec::new()) };
    /// Widgets whose width follows the scale; the width at 1.0.
    static WIDTHS: RefCell<Vec<(glib::WeakRef<gtk4::Widget>, i32)>> = const { RefCell::new(Vec::new()) };
    /// The version of ALP-OS, and the labels that show it ([`set_version`]).
    static VERSION: RefCell<String> = const { RefCell::new(String::new()) };
    static VERSIONS: RefCell<Vec<glib::WeakRef<gtk4::Label>>> = const { RefCell::new(Vec::new()) };
    static CLAMPS: RefCell<Vec<(glib::WeakRef<adw::Clamp>, i32)>> = const { RefCell::new(Vec::new()) };
}

/// The current screen scale (1.0 = 96 dpi; a 14 inch full HD laptop is
/// about 1.5). Text follows it through the font resolution; every size in
/// pixels follows it through [`px`] and the style sheet, so icons, buttons
/// and windows keep their proportions to the text.
pub fn scale() -> f64 {
    SCALE.with(Cell::get)
}

use alp_screen::live_list::push as push_live;

/// A side list `base` wide, a little narrower where the text is large for
/// the screen.
fn tighter(base: i32) -> i32 {
    let room = f64::from(screen_size().0) / scale();
    if room < 760.0 { base - 16 } else { base }
}

/// Makes `w` at least `base` wide (at scale 1.0), now and after every change
/// of the text size.
pub fn wide(w: &impl IsA<gtk4::Widget>, base: i32) {
    let w: &gtk4::Widget = w.upcast_ref();
    w.set_width_request(px(tighter(base)));
    WIDTHS.with(|v| {
        push_live(&mut v.borrow_mut(), (w.downgrade(), base), |(w, _)| {
            w.upgrade().is_some()
        })
    });
}

/// The screen's width and height in pixels.
///
/// A screen that is turned off is no monitor: then the last size holds, or
/// everything would be laid out for 1366 x 768 and again at each wake.
pub fn screen_size() -> (i32, i32) {
    let now = gtk4::gdk::Display::default()
        .and_then(|d| d.monitors().item(0))
        .and_downcast::<gtk4::gdk::Monitor>()
        .map(|m| (m.geometry().width(), m.geometry().height()))
        .filter(|s| s.0 > 0 && s.1 > 0);
    if let Some(s) = now {
        LAST_SIZE.set(s);
    }
    LAST_SIZE.get()
}

/// Whether a page has room for its picture: at least 740 px of height at
/// scale 1.0 (a 1366 x 768 screen at 100%).
pub fn roomy() -> bool {
    f64::from(screen_size().1) / scale() >= 740.0
}

/// `n` pixels at scale 1.0, in pixels for this screen.
pub fn px(n: i32) -> i32 {
    ((f64::from(n) * scale()).round() as i32).max(i32::from(n > 0))
}

/// Multiplies every `<number>px` in a style sheet by `scale`.
pub fn scale_css(css: &str, scale: f64) -> String {
    let b = css.as_bytes();
    let mut out = String::with_capacity(css.len() + 64);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let starts_number = c.is_ascii_digit()
            && (i == 0
                || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'.' || b[i - 1] == b'#'));
        if starts_number {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.') {
                j += 1;
            }
            if css[j..].starts_with("px")
                && !b.get(j + 2).is_some_and(u8::is_ascii_alphanumeric)
                && let Ok(n) = css[i..j].parse::<f64>()
            {
                let v = n * scale;
                // Hairlines stay at least one pixel.
                let v = if n >= 1.0 { v.max(1.0) } else { v };
                let r = (v * 10.0).round() / 10.0;
                out.push_str(&format!("{r}px"));
                i = j + 2;
                continue;
            }
            out.push_str(&css[i..j]);
            i = j;
            continue;
        }
        // Copy one UTF-8 character.
        let len = css[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&css[i..i + len]);
        i += len;
    }
    out
}

/// The whole style sheet of one look at one scale.
fn sheet(look: Look, colours: Colours, scale: f64) -> String {
    let names = match look {
        Look::Dark => DARK,
        Look::Light => LIGHT,
    };
    let own = colours.css(look == Look::Dark);
    scale_css(&format!("{names}{own}{CSS}"), scale)
}

/// The colours chosen now.
pub fn colours() -> Colours {
    COLOURS.get()
}

/// Changes the chosen colours of the whole screen at once; returns false
/// when they did not change.
pub fn set_colours(c: Colours) -> bool {
    if COLOURS.replace(c) == c {
        return false;
    }
    load_css();
    true
}

fn load_css() {
    let css = sheet(LOOK.get(), COLOURS.get(), scale());
    PROVIDER.with(|p| {
        let mut p = p.borrow_mut();
        let prov = p.get_or_insert_with(|| {
            let prov = gtk4::CssProvider::new();
            if let Some(d) = gtk4::gdk::Display::default() {
                gtk4::style_context_add_provider_for_display(
                    &d,
                    &prov,
                    gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            prov
        });
        prov.load_from_string(&css);
    });
}

/// Sets the size scale of the whole screen: the font resolution, the style
/// sheet, and the icons and windows made so far. Returns false when it did
/// not change.
pub fn set_scale(s: f64) -> bool {
    // Never so large that a page is wider than this screen (QA U05).
    let most = alp_screen::set::most_scale(screen_size());
    let s = s.clamp(alp_screen::set::SCALE_STEPS[0], most);
    if (scale() - s).abs() < 0.001 {
        return false;
    }
    SCALE.with(|c| c.set(s));
    if let Some(st) = gtk4::Settings::default() {
        st.set_gtk_xft_dpi((96.0 * s * 1024.0).round() as i32);
    }
    load_css();
    ICONS.with(|v| {
        v.borrow_mut().retain(|(w, base)| match w.upgrade() {
            Some(i) => {
                i.set_pixel_size(px(*base));
                true
            }
            None => false,
        });
    });
    WIDTHS.with(|v| {
        v.borrow_mut().retain(|(w, base)| match w.upgrade() {
            Some(w) => {
                w.set_width_request(px(tighter(*base)));
                true
            }
            None => false,
        });
    });
    CLAMPS.with(|v| {
        v.borrow_mut().retain(|(w, base)| match w.upgrade() {
            Some(c) => {
                c.set_maximum_size(px(*base));
                c.set_tightening_threshold(px(*base));
                true
            }
            None => false,
        });
    });
    true
}

/// The look shown now.
pub fn look() -> Look {
    LOOK.get()
}

/// The dark look is on.
pub fn dark() -> bool {
    look() == Look::Dark
}

/// Turns the dark look on or off (the top bar's switch, and `ui_dark` from
/// alpd); returns false when it did not change.
pub fn set_dark(on: bool) -> bool {
    set_look(if on { Look::Dark } else { Look::Light })
}

/// Changes the whole screen to `look` at once: colours, libadwaita's own
/// parts and the drawn icons. Returns false when it did not change.
pub fn set_look(look: Look) -> bool {
    if LOOK.replace(look) == look {
        return false;
    }
    show_look();
    scenery::show(look);
    load_css();
    DRAWN.with(|v| {
        v.borrow_mut().retain(|d| match d.image.upgrade() {
            Some(i) => {
                paint(&i, d.id, d.size);
                true
            }
            None => false,
        });
    });
    true
}

fn show_look() {
    adw::StyleManager::default().set_color_scheme(match LOOK.get() {
        Look::Dark => adw::ColorScheme::ForceDark,
        Look::Light => adw::ColorScheme::ForceLight,
    });
}

/// Loads the look for the whole screen (once, at start).
pub fn install(theme: &Theme) {
    held::watch();
    LOOK.set(theme.look);
    show_look();
    // The project's own icons (the Settings gear: the image's Adwaita has
    // none), as loose files GTK finds by name beside the theme's.
    if let Some(d) = gtk4::gdk::Display::default() {
        gtk4::IconTheme::for_display(&d).add_search_path(ICON_DIR);
    }
    scenery::show(theme.look);
    load_css();
}

/// Where the project's own symbolic icons are installed (image extra tree).
pub const ICON_DIR: &str = "/usr/share/icons/alp";

fn clamp(width: i32) -> adw::Clamp {
    // Plain pixels: `px` already follows the scale. In the default unit
    // (sp, which follows the font resolution set in `set_scale`) the width
    // was scaled twice: a 640 card was 1440 pixels wide at 150% (owner,
    // 0.2.86 test: "a wide, flat rectangle").
    let c = adw::Clamp::builder()
        .unit(adw::LengthUnit::Px)
        .maximum_size(px(width))
        .tightening_threshold(px(width))
        .build();
    CLAMPS.with(|v| {
        push_live(&mut v.borrow_mut(), (c.downgrade(), width), |(w, _)| {
            w.upgrade().is_some()
        })
    });
    c
}

/// A light window over the wallpaper holding `child` (settings, install),
/// at most `width` wide, filling the height.
/// The width of every first-start card (UX review 0.2.86, P1 setup 3:
/// one card shape on every setup page; owner 0.2.87: not a wide strip).
pub const SETUP_W: i32 = 760;

pub fn window(child: &impl IsA<gtk4::Widget>, width: i32) -> adw::Clamp {
    let card = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .css_classes(["window-card"])
        .overflow(gtk4::Overflow::Hidden)
        .vexpand(true)
        .build();
    card.append(child);
    let c = clamp(width);
    c.set_child(Some(&card));
    c.set_vexpand(true);
    c.set_margin_top(px(20));
    c.set_margin_bottom(px(20));
    c.set_margin_start(px(24));
    c.set_margin_end(px(24));
    c
}

/// The width of a scroll bar that is always drawn ([`scroll`]).
const BAR: i32 = 18;

/// Lets the pieces of a page stand in a column of at most `width`, while
/// its scroll bar is at the right edge of the screen (owner, 2026-12-24: on
/// every full-screen page). `page` holds the pieces one under the other; the
/// one that scrolls is a scrolled window or a libadwaita page directly in it.
pub fn edge(page: &gtk4::Box, width: i32) {
    let column = |w: &gtk4::Widget| {
        let c = clamp(width);
        c.set_child(Some(w));
        c.set_margin_start(px(24));
        c.set_margin_end(px(24));
        c
    };
    // A libadwaita page draws its bar over its content, [`scroll`] beside it.
    let mut child = page.first_child();
    let mut bar = 0;
    while let Some(w) = child {
        if w.is::<gtk4::ScrolledWindow>() {
            bar = BAR;
        }
        child = w.next_sibling();
    }
    let mut next = page.first_child();
    while let Some(w) = next {
        next = w.next_sibling();
        if w.is::<adw::PreferencesPage>() {
            continue;
        }
        if let Some(sw) = w.downcast_ref::<gtk4::ScrolledWindow>() {
            let inside = sw.child().map(|c| match c.downcast::<gtk4::Viewport>() {
                Ok(v) => {
                    let inner = v.child();
                    v.set_child(gtk4::Widget::NONE);
                    inner
                }
                Err(c) => Some(c),
            });
            if let Some(Some(inner)) = inside {
                sw.set_child(gtk4::Widget::NONE);
                sw.set_child(Some(&column(&inner)));
            }
            continue;
        }
        let before = w.prev_sibling();
        page.remove(&w);
        let c = column(&w);
        // In line with what scrolls.
        c.set_margin_end(px(24 + bar));
        // A hidden piece leaves no gap.
        w.bind_property("visible", &c, "visible")
            .sync_create()
            .build();
        page.insert_child_after(&c, before.as_ref());
    }
}

/// A list at the left side of a page: it scrolls without a bar of its own,
/// which would stand in the middle of the screen.
pub fn no_bar(list: &gtk4::ScrolledWindow) {
    list.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::External);
}

/// Gives a libadwaita page's column another width (its own is 600), and
/// leaves `right` pixels between the column and the scroll bar.
pub fn widen_beside(page: &adw::PreferencesPage, width: i32, right: i32) {
    widen(page, width);
    if let Some(c) = column_of(page.upcast_ref()) {
        c.set_margin_end(px(right));
    }
}

/// The name of a page of Settings, at the top of its column: it scrolls with
/// the page (demo 0.70).
pub fn page_name(page: &adw::PreferencesPage, name: &str) {
    if let Some(column) = column_of(page.upcast_ref())
        && let Some(b) = column.child().and_downcast::<gtk4::Box>()
    {
        b.prepend(&text(name, &["title-set"], false));
    }
}

fn column_of(w: &gtk4::Widget) -> Option<adw::Clamp> {
    if let Some(c) = w.downcast_ref::<adw::Clamp>() {
        return Some(c.clone());
    }
    let mut c = w.first_child();
    while let Some(x) = c {
        if let Some(f) = column_of(&x) {
            return Some(f);
        }
        c = x.next_sibling();
    }
    None
}

/// Gives a libadwaita page's column another width (its own is 600).
pub fn widen(page: &adw::PreferencesPage, width: i32) {
    let Some(c) = column_of(page.upcast_ref()) else {
        return;
    };
    c.set_unit(adw::LengthUnit::Px);
    c.set_maximum_size(px(width));
    c.set_tightening_threshold(px(width));
    CLAMPS.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|(w, _)| w.upgrade().as_ref() != Some(&c));
        v.push((c.downgrade(), width));
    });
}

/// The tone classes, in one place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Ok,
    Warn,
    Bad,
    Blue,
    Violet,
    Teal,
    /// The demo's yellow-green of an open padlock ("Not encrypted").
    Lime,
    /// The orange of the ALP-OS disk in the summary.
    Orange,
    Grey,
}

impl Tone {
    /// The colour of an icon of this tone (the `i_*` colours), as text for
    /// the drawn icons.
    fn ink(self, look: Look) -> &'static str {
        let (dark, light) = match self {
            Tone::Ok => ("#7fdcaf", "#23875a"),
            Tone::Warn => ("#ffd98a", "#6e4a00"),
            Tone::Bad => ("#ff8f80", "#b3261e"),
            // One green for every icon: a colour only where it says something.
            Tone::Blue | Tone::Violet | Tone::Teal => ("#9fd4c2", "#1f5c50"),
            Tone::Lime => ("#c4dc6a", "#5f6f16"),
            Tone::Orange => ("#ffb86b", "#a85d00"),
            Tone::Grey => ("#b9c6bf", "#435a55"),
        };
        match look {
            Look::Dark => dark,
            Look::Light => light,
        }
    }

    pub fn class(self) -> &'static str {
        match self {
            Tone::Ok => "tone-ok",
            Tone::Warn => "tone-warn",
            Tone::Bad => "tone-bad",
            Tone::Blue => "tone-blue",
            Tone::Violet => "tone-violet",
            Tone::Teal => "tone-teal",
            Tone::Lime => "tone-lime",
            Tone::Orange => "tone-orange",
            Tone::Grey => "tone-grey",
        }
    }

    pub const ALL: [Tone; 9] = [
        Tone::Ok,
        Tone::Warn,
        Tone::Bad,
        Tone::Blue,
        Tone::Violet,
        Tone::Teal,
        Tone::Lime,
        Tone::Orange,
        Tone::Grey,
    ];

    /// Sets this tone on `w`, removing any other.
    pub fn apply(self, w: &impl IsA<gtk4::Widget>) {
        for t in Tone::ALL {
            w.remove_css_class(t.class());
        }
        w.add_css_class(self.class());
    }
}

impl From<alp_screen::model::bar::Tone> for Tone {
    fn from(t: alp_screen::model::bar::Tone) -> Self {
        use alp_screen::model::bar::Tone as B;
        match t {
            B::Ok => Tone::Ok,
            B::Warn => Tone::Warn,
            B::Bad => Tone::Bad,
        }
    }
}

/// Gives a control its spoken name (and the same text as a tooltip).
pub fn name(w: &(impl IsA<gtk4::Widget> + IsA<gtk4::Accessible>), text: &str) {
    w.update_property(&[gtk4::accessible::Property::Label(text)]);
    w.set_tooltip_text(Some(text));
}

/// Its spoken name only: for what shows these words itself, where a tooltip
/// would say them twice and cover what is next to it.
pub fn say(w: &impl IsA<gtk4::Accessible>, text: &str) {
    w.update_property(&[gtk4::accessible::Property::Label(text)]);
}

#[cfg(test)]
pub use held::press as held_press;
#[cfg(test)]
pub use held::watch as held_watch;

/// Keyboard path for a slide (review U6): hold Enter or Space for
/// [`holdkey::HOLD_MS`] and it fills. `set` gets 0..=100; `done` says it is
/// confirmed already. Letting go early, the focus leaving or the page going
/// away (a lock) empties it again, never confirms.
pub fn hold_keys(
    w: &impl IsA<gtk4::Widget>,
    done: impl Fn() -> bool + 'static,
    set: impl Fn(f64) + 'static,
) {
    use alp_screen::holdkey;
    // Since when, and with which key.
    let since: Rc<Cell<Option<(std::time::Instant, u32)>>> = Rc::default();
    let set = Rc::new(set);
    let key = gtk4::EventControllerKey::new();
    {
        let (since, set, weak) = (since.clone(), set.clone(), w.as_ref().downgrade());
        key.connect_key_pressed(move |_, k, code, _| {
            use gtk4::gdk::Key;
            if !matches!(k, Key::Return | Key::KP_Enter | Key::space) {
                return glib::Propagation::Proceed;
            }
            // Enter still down from the page before is not a new press.
            if done() || since.get().is_some() || !held::fresh() {
                return glib::Propagation::Stop;
            }
            since.set(Some((std::time::Instant::now(), code)));
            // Never out of sight while it fills.
            if let Some(w) = weak.upgrade() {
                reveal(&w);
            }
            let (since, set, weak) = (since.clone(), set.clone(), weak.clone());
            glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                let shown = weak.upgrade().is_some_and(|w| w.is_mapped());
                let Some((t, _)) = since.get().filter(|_| shown) else {
                    since.set(None);
                    return glib::ControlFlow::Break;
                };
                let ms = t.elapsed().as_millis() as u64;
                if holdkey::confirmed(ms) {
                    since.set(None);
                    set(100.0);
                    return glib::ControlFlow::Break;
                }
                set(holdkey::value_after(ms));
                glib::ControlFlow::Continue
            });
            glib::Propagation::Stop
        });
    }
    {
        let (since, set) = (since.clone(), set.clone());
        key.connect_key_released(move |_, _, code, _| {
            // Another key (Shift, say) is not the one held.
            let Some((t, _)) = since.get().filter(|s| s.1 == code) else {
                return;
            };
            since.set(None);
            // Held long enough, between two looks of the clock above.
            let ms = t.elapsed().as_millis() as u64;
            set(if holdkey::confirmed(ms) { 100.0 } else { 0.0 });
        });
    }
    let let_go = move || {
        if since.take().is_some() {
            set(0.0);
        }
    };
    let focus = gtk4::EventControllerFocus::new();
    focus.connect_leave(move |_| let_go());
    w.add_controller(key);
    w.add_controller(focus);
}

/// [`hold_keys`] on a `GtkScale` slide: its own `value_changed` handlers run
/// exactly as for a drag.
pub fn hold_to_confirm(slide: &gtk4::Scale) {
    let (a, b) = (slide.downgrade(), slide.downgrade());
    hold_keys(
        slide,
        move || a.upgrade().is_some_and(|s| s.value() >= 100.0),
        move |v| {
            if let Some(s) = b.upgrade() {
                s.set_value(v);
            }
        },
    );
    slide.add_css_class("hold");
    slide.update_property(&[gtk4::accessible::Property::Description(
        "Or hold Enter for two seconds",
    )]);
}

pub fn icon(name: &str, size: i32) -> gtk4::Image {
    let i = gtk4::Image::from_icon_name(name);
    i.set_pixel_size(px(size));
    ICONS.with(|v| {
        push_live(&mut v.borrow_mut(), (i.downgrade(), size), |(w, _)| {
            w.upgrade().is_some()
        })
    });
    i.set_accessible_role(gtk4::AccessibleRole::Presentation);
    i
}

/// An icon on a tinted rounded square (tiles, rows): the demo's drawing
/// where it has one.
pub fn chip(name: &str, tone: Tone, px: i32) -> gtk4::Image {
    // A row's icon is 22 px in a 38 px square (demo: `.row .ico`).
    let i = drawn_or_theme(name, if px == 20 { 22 } else { px }, tone);
    i.add_css_class("chip");
    i.set_halign(gtk4::Align::Start);
    i.set_valign(gtk4::Align::Center);
    i
}

struct Drawn {
    image: glib::WeakRef<gtk4::Image>,
    id: &'static str,
    size: i32,
}

/// Draws the demo icon `id` on `i` in the colour of its tone class. Three times the size, so it stays
/// sharp when the scale grows later.
fn paint(i: &gtk4::Image, id: &str, size: i32) {
    let tone = Tone::ALL
        .into_iter()
        .find(|t| i.has_css_class(t.class()))
        .unwrap_or(Tone::Blue);
    // The white disc of Home and the lock screen is white in both looks, and
    // so are the solid tiles of the setup choice.
    let (color, dark) = match tone {
        _ if i.has_css_class("on-colour") => ("#ffffff", true),
        _ if i.has_css_class("in-words") && LOOK.get() == Look::Dark => ("#f1f4ee", true),
        _ if i.has_css_class("in-words") => ("#16302f", false),
        // On the light green of Import: its dark green.
        _ if i.has_css_class("grass") => ("#184418", false),
        _ if i.has_css_class("on-lime") => ("#233300", false),
        _ if i.has_css_class("on-sky") => ("#1b4f9c", false),
        // The points of an open way, in that way's colour.
        _ if i.has_css_class("ink-full") => ("#3584e4", LOOK.get() == Look::Dark),
        _ if i.has_css_class("ink-live") => ("#26a269", LOOK.get() == Look::Dark),
        _ if i.has_css_class("ink-restore") && LOOK.get() == Look::Dark => ("#f4c84f", true),
        _ if i.has_css_class("ink-restore") => ("#9a6700", false),
        _ if i.has_css_class("ink-internal") => ("#d9652b", LOOK.get() == Look::Dark),
        _ if i.has_css_class("ink-portable") => ("#b768bd", LOOK.get() == Look::Dark),
        _ if i.has_css_class("gold") => ("#5b3f00", false),
        _ if i.has_css_class("on-yellow") => ("#06201f", false),
        Tone::Warn if i.has_css_class("ring") => ("#b36b00", false),
        Tone::Bad if i.has_css_class("ring") => ("#c4000f", false),
        _ if i.has_css_class("ring") => ("#1c7c3c", false),
        t => (t.ink(LOOK.get()), LOOK.get() == Look::Dark),
    };
    let Some(svg) = alp_screen::icons::svg(id, dark) else {
        return;
    };
    let svg = alp_screen::icons::one_colour(id, svg);
    let drawn = alp_screen::icons::tinted(&svg, color, (px(size) * 3).max(1) as u32);
    match gtk4::gdk::Texture::from_bytes(&glib::Bytes::from_owned(drawn.into_bytes())) {
        Ok(t) => i.set_paintable(Some(&t)),
        Err(e) => eprintln!("alp-screen: icon {id}: {e}"),
    }
}

fn draw(id: &'static str, size: i32) -> gtk4::Image {
    let i = gtk4::Image::new();
    i.set_pixel_size(px(size));
    ICONS.with(|v| {
        push_live(&mut v.borrow_mut(), (i.downgrade(), size), |(w, _)| {
            w.upgrade().is_some()
        })
    });
    i.set_accessible_role(gtk4::AccessibleRole::Presentation);
    paint(&i, id, size);
    DRAWN.with(|v| {
        push_live(
            &mut v.borrow_mut(),
            Drawn {
                image: i.downgrade(),
                id,
                size,
            },
            |d| d.image.upgrade().is_some(),
        );
    });
    follow_tone(&i);
    i
}

/// Another tone, another colour (a check that turns into a warning).
fn follow_tone(i: &gtk4::Image) {
    i.connect_css_classes_notify(|i| {
        if i.storage_type() == gtk4::ImageType::Paintable
            && let Some((id, size)) = drawn_as(i)
        {
            paint(i, id, size);
        }
    });
}

/// One of the demo's icons in a colour of the caller's own (the top bar's
/// text colour); [`paint_demo_icon`] draws it again after a change.
pub fn demo_icon(id: &str, size: i32, color: &str) -> gtk4::Image {
    let i = gtk4::Image::new();
    i.set_pixel_size(px(size));
    ICONS.with(|v| {
        push_live(&mut v.borrow_mut(), (i.downgrade(), size), |(w, _)| {
            w.upgrade().is_some()
        })
    });
    i.set_accessible_role(gtk4::AccessibleRole::Presentation);
    paint_demo_icon(&i, id, size, color);
    i
}

/// The demo's icon `id` in two colours only (the mark on a folder).
pub fn two_colour_icon(id: &str, size: i32, ink: &str, paper: &str) -> Option<gtk4::gdk::Texture> {
    let svg = alp_screen::icons::svg(alp_screen::icons::known(id)?, dark())?;
    let svg = alp_screen::icons::two_colours(svg, ink, paper);
    let drawn = alp_screen::icons::tinted(&svg, ink, (px(size) * 3).max(1) as u32);
    gtk4::gdk::Texture::from_bytes(&glib::Bytes::from_owned(drawn.into_bytes())).ok()
}

/// Draws one of the demo's icons into `i` again (another icon or colour,
/// such as after the light/dark switch).
pub fn paint_demo_icon(i: &gtk4::Image, id: &str, size: i32, color: &str) {
    if let Some(svg) = alp_screen::icons::svg(id, dark()) {
        paint_drawing(i, svg, size, color);
    }
}

/// Draws `svg` into `i` in one colour.
pub fn paint_drawing(i: &gtk4::Image, svg: &str, size: i32, color: &str) {
    i.set_pixel_size(px(size));
    {
        let drawn = alp_screen::icons::tinted(svg, color, (px(size) * 3).max(1) as u32);
        let bytes = glib::Bytes::from_owned(drawn.into_bytes());
        match gtk4::gdk::Texture::from_bytes(&bytes) {
            Ok(t) => i.set_paintable(Some(&t)),
            Err(e) => eprintln!("alp-screen: a drawing: {e}"),
        }
    }
}

/// The drawing `i` shows, when it is one of ours.
fn drawn_as(i: &gtk4::Image) -> Option<(&'static str, i32)> {
    DRAWN.with(|v| {
        v.borrow()
            .iter()
            .find(|d| d.image.upgrade().as_ref() == Some(i))
            .map(|d| (d.id, d.size))
    })
}

/// Changes an icon made by [`chip`] or [`hero`]: the demo's drawing for
/// `name` where it has one, else the theme icon.
pub fn set_icon(i: &gtk4::Image, name: &str) {
    let id = match name.strip_prefix("alp:") {
        Some(id) => alp_screen::icons::known(id),
        None => alp_screen::icons::for_theme_icon(name),
    };
    let size = DRAWN.with(|v| {
        let mut v = v.borrow_mut();
        let d = v
            .iter_mut()
            .find(|d| d.image.upgrade().as_ref() == Some(i))?;
        d.id = id.unwrap_or(d.id);
        Some(d.size)
    });
    match (id, size) {
        (Some(id), Some(size)) => paint(i, id, size),
        // It began as an icon of the theme: from now on it is a drawing.
        (Some(id), None) => {
            let size = ICONS
                .with(|v| {
                    v.borrow()
                        .iter()
                        .find(|(w, _)| w.upgrade().as_ref() == Some(i))
                        .map(|(_, s)| *s)
                })
                .unwrap_or(20);
            DRAWN.with(|v| {
                push_live(
                    &mut v.borrow_mut(),
                    Drawn {
                        image: i.downgrade(),
                        id,
                        size,
                    },
                    |d| d.image.upgrade().is_some(),
                );
            });
            follow_tone(i);
            paint(i, id, size);
        }
        _ => {
            // No drawing any more: a new look must not paint the old one.
            DRAWN.with(|v| {
                v.borrow_mut()
                    .retain(|d| d.image.upgrade().is_some_and(|x| x != *i));
            });
            if let Some(size) = size {
                i.set_pixel_size(px(size));
                ICONS.with(|v| {
                    push_live(&mut v.borrow_mut(), (i.downgrade(), size), |(w, _)| {
                        w.upgrade().is_some()
                    });
                });
            }
            i.set_icon_name(Some(name));
        }
    }
}

/// An icon in its tone's colour without a tint behind it (tile titles).
pub fn glyph(name: &str, tone: Tone, size: i32) -> gtk4::Image {
    drawn_or_theme(name, size, tone)
}

/// The demo's drawing for `name` (`alp:<id>`, or a theme icon the demo has
/// a drawing for), else the theme icon itself, in the tone's colour.
fn drawn_or_theme(name: &str, size: i32, tone: Tone) -> gtk4::Image {
    let id = match name.strip_prefix("alp:") {
        Some(id) => alp_screen::icons::known(id),
        None => alp_screen::icons::for_theme_icon(name),
    };
    let i = match id {
        Some(id) => draw(id, size),
        None => icon(name, size),
    };
    i.add_css_class(tone.class());
    i
}

/// The 92 px icon tile at the top of a page. A name `alp:<id>` is one of
/// the demo's icons in the tone's colour; a theme icon's name gives the
/// demo's drawing for it, or the theme icon.
pub fn hero(name: &str, tone: Tone) -> gtk4::Image {
    let i = drawn_or_theme(name, if tone == Tone::Grey { 84 } else { 44 }, tone);
    i.add_css_class("hero-badge");
    if tone != Tone::Grey {
        i.add_css_class("small");
    }
    i.set_halign(gtk4::Align::Center);
    i
}

/// The same tile with the larger drawing of the two lock pages.
pub fn hero_large(name: &str, tone: Tone) -> gtk4::Image {
    let i = drawn_or_theme(name, 56, tone);
    i.add_css_class("hero-badge");
    i.set_halign(gtk4::Align::Center);
    i
}

/// The status on a disc: Home and the lock screen (52 px).
pub fn hero_ring(name: &str, tone: Tone) -> gtk4::Image {
    let i = drawn_or_theme(name, 30, tone);
    for c in ["hero-badge", "ring"] {
        i.add_css_class(c);
    }
    i.set_halign(gtk4::Align::Center);
    i.set_valign(gtk4::Align::Center);
    i
}

/// Another size for a [`hero`]: the drawing `size` px, the whole tile
/// `whole` px (100, 110 or 120).
pub fn hero_resize(i: &gtk4::Image, size: i32, whole: i32) {
    i.remove_css_class("small");
    i.add_css_class(&format!("w{whole}"));
    i.set_pixel_size(px(size));
    ICONS.with(|v| {
        for (w, s) in v.borrow_mut().iter_mut() {
            if w.upgrade().as_ref() == Some(i) {
                *s = size;
            }
        }
    });
    let id = DRAWN.with(|v| {
        let mut v = v.borrow_mut();
        let d = v
            .iter_mut()
            .find(|d| d.image.upgrade().as_ref() == Some(i))?;
        d.size = size;
        Some(d.id)
    });
    if let Some(id) = id {
        paint(i, id, size);
    }
}

/// A button with an icon before its words; the arrow of a main button
/// ("Continue") comes after them, as in the demo.
pub fn button(icon_name: &str, text: &str, classes: &[&str]) -> gtk4::Button {
    // The arrow belongs to the page's main button; a button at the end of a
    // row has its words only (demo).
    if icon_name.is_empty()
        || (icon_name == "go-next-symbolic"
            && !classes
                .iter()
                .any(|c| matches!(*c, "suggested-action" | "pill")))
    {
        return gtk4::Button::builder()
            .label(text)
            .css_classes(classes.to_vec())
            .build();
    }
    if icon_name.starts_with("alp:") {
        // One of the demo's drawings before the words, in their colour.
        let i = drawn_or_theme(icon_name, 16, Tone::Blue);
        let coloured = classes
            .iter()
            .any(|c| matches!(*c, "suggested-action" | "destructive-action"));
        i.add_css_class(if coloured { "on-colour" } else { "in-words" });
        i.set_valign(gtk4::Align::Center);
        let row = gtk4::Box::builder()
            .spacing(px(7))
            .halign(gtk4::Align::Center)
            .build();
        row.append(&i);
        row.append(&gtk4::Label::new(Some(text)));
        let b = gtk4::Button::builder()
            .child(&row)
            .css_classes(classes.to_vec())
            .build();
        b.update_property(&[gtk4::accessible::Property::Label(text)]);
        return b;
    }
    let content = adw::ButtonContent::builder()
        .icon_name(icon_name)
        .label(text)
        .use_underline(false)
        .build();
    if icon_name == "go-next-symbolic" {
        content.add_css_class("goes-on");
    }
    arrow_last(&content, icon_name);
    let b = gtk4::Button::builder()
        .child(&content)
        .css_classes(classes.to_vec())
        .build();
    // The way back of a page looks the same everywhere (demo 0.70).
    if icon_name == "go-previous-symbolic" && classes.contains(&"pill") {
        b.add_css_class("back");
    }
    b
}

/// The bottom bar's main button with a drawing before its words and the
/// arrow after them (demo 0.28: Lock on Home).
pub fn forward_button(icon_name: &str, text: &str) -> gtk4::Button {
    let b = button(icon_name, text, &["suggested-action", "pill"]);
    if let Some(row) = b.child().and_downcast::<gtk4::Box>() {
        let arrow = icon("go-next-symbolic", 16);
        arrow.set_margin_start(px(5));
        row.append(&arrow);
    }
    b
}

/// Turns the order of icon and words round for a forward arrow. Only the
/// box inside is turned: the arrow itself keeps its direction.
fn arrow_last(content: &adw::ButtonContent, icon_name: &str) {
    let forward = icon_name == "go-next-symbolic";
    let normal = gtk4::Widget::default_direction();
    let turned = if normal == gtk4::TextDirection::Rtl {
        gtk4::TextDirection::Ltr
    } else {
        gtk4::TextDirection::Rtl
    };
    if let Some(b) = content.first_child() {
        b.set_direction(if forward { turned } else { normal });
    }
}

/// A choice with one answer today, drawn like the demo's select box.
pub fn select_look(text: &str) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .css_classes(["select-look"])
        .valign(gtk4::Align::Center)
        .build();
    b.append(
        &gtk4::Label::builder()
            .label(text)
            .xalign(0.0)
            .hexpand(true)
            .build(),
    );
    b.append(&icon("pan-down-symbolic", 16));
    b.set_hexpand(false);
    b
}

/// Draws a row's choice like the demo's select box: its own height in the
/// middle of the row, the arrow at its end.
pub fn as_select(row: &adw::ComboRow) {
    let Some(b) = find_class(row.upcast_ref(), "suffixes") else {
        return;
    };
    b.set_valign(gtk4::Align::Center);
    // Only the words grow inside the box, not the box in the row.
    b.set_hexpand(false);
    let mut c = b.last_child();
    while let Some(w) = c {
        if w.is::<gtk4::Image>() || w.is::<gtk4::ListView>() {
            w.set_hexpand(w.is::<gtk4::ListView>());
        }
        c = w.prev_sibling();
    }
}

/// A small coloured label with one of the demo's drawings before its words.
pub struct Pill {
    pub root: gtk4::Box,
    pub label: gtk4::Label,
}

pub fn pill(icon: &str, words: &str, tone: Tone) -> Pill {
    let root = gtk4::Box::builder()
        .spacing(px(5))
        .css_classes(["pill-chip", tone.class()])
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::Center)
        .build();
    let i = drawn_or_theme(icon, 14, tone);
    if tone == Tone::Lime {
        i.add_css_class("on-lime");
    }
    if !icon.is_empty() {
        root.append(&i);
    }
    let label = gtk4::Label::new(Some(words));
    root.append(&label);
    Pill { root, label }
}

/// "Encrypted" (blue, closed lock) or "Not encrypted" (lime, open lock).
pub struct LockPill {
    pub root: gtk4::Box,
    closed: gtk4::Box,
    open: gtk4::Box,
}

impl LockPill {
    pub fn new(t: &alp_screen::i18n::Texts) -> Self {
        let root = gtk4::Box::builder().visible(false).build();
        let closed = pill("alp:lockC", &t.t("summary.encrypted"), Tone::Blue).root;
        let open = pill("alp:lockO", &t.t("summary.open"), Tone::Lime).root;
        root.append(&closed);
        root.append(&open);
        LockPill { root, closed, open }
    }

    /// `None`: nothing to say.
    pub fn show(&self, encrypted: Option<bool>) {
        self.root.set_visible(encrypted.is_some());
        self.closed.set_visible(encrypted == Some(true));
        self.open.set_visible(encrypted == Some(false));
    }
}

/// Changes the words of a [`button`].
pub fn set_button_text(b: &gtk4::Button, text: &str) {
    match b.child().and_downcast::<adw::ButtonContent>() {
        Some(c) => c.set_label(text),
        None => b.set_label(text),
    }
}

/// Changes the icon and the words of a [`button`].
pub fn set_button_icon_text(b: &gtk4::Button, icon_name: &str, text: &str) {
    match b.child().and_downcast::<adw::ButtonContent>() {
        Some(c) => {
            c.set_icon_name(icon_name);
            c.set_label(text);
            arrow_last(&c, icon_name);
        }
        None => b.set_label(text),
    }
}

/// `s` with "ALP-Archive" and "ALP-OS" never parted at the end of a line.
pub fn whole(s: &str) -> String {
    s.replace("ALP-", "ALP-\u{2060}")
}

/// A text label; `center` for headings, left for reading text.
pub fn text(s: &str, classes: &[&str], center: bool) -> gtk4::Label {
    gtk4::Label::builder()
        .label(whole(s))
        .css_classes(classes.to_vec())
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .justify(if center {
            gtk4::Justification::Center
        } else {
            gtk4::Justification::Left
        })
        .xalign(if center { 0.5 } else { 0.0 })
        .max_width_chars(58)
        .build()
}

/// Shows `s` in `l` with the words between two `*` heavier.
pub fn set_strong(l: &gtk4::Label, s: &str) {
    let safe = glib::markup_escape_text(s);
    let mut out = String::new();
    for (i, part) in safe.split('*').enumerate() {
        if i % 2 == 1 {
            out.push_str(&format!("<span weight=\"800\">{part}</span>"));
        } else {
            out.push_str(part);
        }
    }
    l.set_markup(&out);
}

/// A note with an icon in front: `kind` is "", "warn" or "bad".
pub struct Note {
    pub root: gtk4::Box,
    /// The words. A "?" stands after them while there is more to say.
    pub label: gtk4::Label,
    icon: gtk4::Image,
}

impl Note {
    pub fn new(kind: &str, s: &str) -> Self {
        let root = gtk4::Box::builder()
            .spacing(px(12))
            .css_classes(["note"])
            .build();
        let icon = icon("", 20);
        icon.set_valign(gtk4::Align::Start);
        let label = text(s, &[], false);
        label.set_hexpand(true);
        root.append(&icon);
        root.append(&label);
        root.append(&more_of(&label).button);
        let n = Note { root, label, icon };
        n.kind(kind);
        n.root.set_visible(!s.is_empty());
        n
    }

    pub fn kind(&self, kind: &str) {
        for k in ["warn", "bad"] {
            self.root.remove_css_class(k);
        }
        let (name, tone) = match kind {
            "warn" => ("dialog-warning-symbolic", Tone::Warn),
            "bad" => ("dialog-error-symbolic", Tone::Bad),
            "pencil" => ("document-edit-symbolic", Tone::Blue),
            "ok" => ("object-select-symbolic", Tone::Ok),
            _ => ("dialog-information-symbolic", Tone::Blue),
        };
        if matches!(kind, "warn" | "bad") {
            self.root.add_css_class(kind);
        }
        self.icon.set_icon_name(Some(name));
        tone.apply(&self.icon);
    }

    /// Shows `s` as a note of `kind` (hidden when empty).
    pub fn say(&self, kind: &str, s: &str) {
        self.kind(kind);
        self.set(s);
        // A problem must be seen: scroll it into view when the page is
        // taller than the screen (it could open below the fold).
        if matches!(kind, "bad" | "warn") && !s.is_empty() {
            reveal(&self.root);
        }
    }

    /// Something is at work: `s` stands in the middle, as every waiting
    /// line does (owner, 2026-12-26), until something else is said.
    pub fn wait(&self, s: &str) {
        self.kind("");
        self.set(s);
        self.middle(true);
    }

    /// Icon and words together in the middle, or from the start edge.
    fn middle(&self, on: bool) {
        self.icon.set_hexpand(on);
        self.icon.set_halign(if on {
            gtk4::Align::End
        } else {
            gtk4::Align::Fill
        });
        self.label.set_halign(if on {
            gtk4::Align::Start
        } else {
            gtk4::Align::Fill
        });
    }

    /// Shows `s` (hidden when empty).
    pub fn set(&self, s: &str) {
        self.middle(false);
        self.label.set_label(s);
        self.root.set_visible(!s.is_empty());
    }
}

/// Shows a bubble with a short fade (about 0.15 s).
fn fade_in(p: &gtk4::Popover) {
    if p.is_visible() {
        return;
    }
    p.set_opacity(0.0);
    p.popup();
    let p = p.clone();
    gtk4::glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        if !p.is_visible() {
            return gtk4::glib::ControlFlow::Break;
        }
        let o = (p.opacity() + 0.11).min(1.0);
        p.set_opacity(o);
        if o >= 1.0 {
            gtk4::glib::ControlFlow::Break
        } else {
            gtk4::glib::ControlFlow::Continue
        }
    });
}

/// A round "?" that opens a short explanation (owner, 2026-11-25: one
/// sentence on screen, more only for those who ask). The bubble opens
/// while the pointer rests on the "?" and closes when it leaves; a tap or
/// click (touch screens) opens it for a few seconds.
pub struct Help {
    pub button: gtk4::Button,
    words: gtk4::Label,
}

impl Help {
    pub fn new(more: &str, spoken: &str) -> Self {
        let words = gtk4::Label::builder()
            .label(more)
            .wrap(true)
            .max_width_chars(40)
            .xalign(0.0)
            .margin_top(px(8))
            .margin_bottom(px(8))
            .margin_start(px(8))
            .margin_end(px(8))
            .build();
        // A speech bubble: rounded, a small pointer to the "?", a soft
        // shadow, and a short fade in (owner, 2026-11-25).
        let pop = gtk4::Popover::builder()
            .child(&words)
            .has_arrow(true)
            .autohide(false)
            .css_classes(["help-pop"])
            .build();
        let button = gtk4::Button::builder()
            .label("?")
            .valign(gtk4::Align::Center)
            .css_classes(["help-btn"])
            .build();
        pop.set_parent(&button);
        {
            let p = pop.clone();
            button.connect_destroy(move |_| p.unparent());
        }
        let hover = gtk4::EventControllerMotion::new();
        {
            let p = pop.clone();
            hover.connect_enter(move |_, _, _| fade_in(&p));
            let p = pop.clone();
            hover.connect_leave(move |_| p.popdown());
        }
        button.add_controller(hover);
        {
            // A tap, a click or Enter/Space on the focused "?" opens the
            // bubble; the same again closes it (UX gate pass 1: it must
            // work without a mouse and be closable). It also closes by
            // itself after a while.
            let p = pop.clone();
            // One clock: the one of an earlier opening ends with it.
            let clock = Rc::new(RefCell::new(None::<glib::SourceId>));
            let c = clock.clone();
            pop.connect_closed(move |_| {
                let open = c.borrow_mut().take();
                if let Some(id) = open {
                    id.remove();
                }
            });
            button.connect_clicked(move |_| {
                if p.is_visible() && p.opacity() >= 1.0 {
                    p.popdown();
                    return;
                }
                fade_in(&p);
                let (p, c) = (p.clone(), clock.clone());
                let id = glib::timeout_add_seconds_local_once(12, move || {
                    c.borrow_mut().take();
                    p.popdown();
                });
                let old = clock.borrow_mut().replace(id);
                if let Some(old) = old {
                    old.remove();
                }
            });
        }
        {
            // Escape closes it from the keyboard.
            let key = gtk4::EventControllerKey::new();
            let p = pop.clone();
            key.connect_key_pressed(move |_, k, _, _| {
                if k == gtk4::gdk::Key::Escape && p.is_visible() {
                    p.popdown();
                    return gtk4::glib::Propagation::Stop;
                }
                gtk4::glib::Propagation::Proceed
            });
            button.add_controller(key);
        }
        // The bubble opens below the "?", so the sentence it explains
        // (beside or above it) stays readable.
        pop.set_position(gtk4::PositionType::Bottom);
        let h = Help { button, words };
        h.set(more, spoken);
        h
    }

    /// Words with Pango markup (bold) in the bubble: only the screen's own
    /// texts, never anything a file or a person wrote.
    pub fn set_markup(&self, more: &str) {
        self.words.set_markup(more);
    }

    /// New words in the bubble; `spoken` is the "?"'s name for screen
    /// readers (no tooltip: it would cover the bubble).
    pub fn set(&self, more: &str, spoken: &str) {
        self.words.set_label(more);
        self.button
            .update_property(&[gtk4::accessible::Property::Label(spoken)]);
    }
}

thread_local! {
    /// The screen's texts, for the words behind each "?".
    static TEXTS: RefCell<Option<Rc<crate::i18n::Texts>>> = const { RefCell::new(None) };
}

/// Called once when the screen starts: from then on a label or a row whose
/// text has a second part (`<key>.more`) shows a "?" with it.
pub fn explain_with(texts: &Rc<crate::i18n::Texts>) {
    TEXTS.set(Some(texts.clone()));
}

/// A "?" that is there only while `shown` has more to say.
fn more_help(help: &Help, shown: &str) {
    // As the labels hold it: see `whole`, and rows escape their words.
    let plain = shown
        .replace('\u{2060}', "")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let more = TEXTS.with_borrow(|t| t.as_ref().and_then(|t| t.more_in(&plain)));
    if let Some(more) = &more {
        help.set(more, more);
    }
    help.button.set_visible(more.is_some());
}

/// The "?" of `label`: it follows every change of its words.
fn more_of(label: &gtk4::Label) -> Help {
    let help = Help::new("", "");
    help.button.set_valign(gtk4::Align::BaselineCenter);
    more_help(&help, &label.text());
    let (button, words) = (help.button.clone(), help.words.clone());
    label.connect_label_notify(move |l| {
        let help = Help {
            button: button.clone(),
            words: words.clone(),
        };
        more_help(&help, &l.text());
    });
    help
}

/// `label` with its "?" after it, in one box that is shown and hidden with
/// the label.
pub fn with_more(label: &gtk4::Label) -> gtk4::Box {
    let b = gtk4::Box::builder().spacing(px(8)).build();
    if label.justify() == gtk4::Justification::Center {
        b.set_halign(gtk4::Align::Center);
    }
    if label.has_css_class("lead") {
        b.add_css_class("lead-line");
    }
    // A page keeps its pinned lines under the part that scrolls.
    if label.has_css_class("pin") {
        b.add_css_class("pin");
    }
    b.append(label);
    b.append(&more_of(label).button);
    label
        .bind_property("visible", &b, "visible")
        .sync_create()
        .build();
    b
}

/// A text label with its "?" ([`text`]).
pub fn explained(s: &str, classes: &[&str], center: bool) -> gtk4::Box {
    with_more(&text(s, classes, center))
}

/// The "?" of a row, before its switch or button, so that these stand in
/// one line with those of the other rows.
pub fn help_suffix(row: &impl IsA<adw::ActionRow>, help: &Help) {
    use adw::prelude::ActionRowExt;
    row.upcast_ref::<adw::ActionRow>().add_suffix(&help.button);
    if let Some(b) = help.button.parent().and_downcast::<gtk4::Box>() {
        b.reorder_child_after(&help.button, gtk4::Widget::NONE);
    }
}

/// A row whose line under the title may have a "?": at the end of the row,
/// before what is added after it.
pub fn row_more(row: &impl IsA<adw::ActionRow>) {
    use adw::prelude::ActionRowExt;
    let row = row.upcast_ref::<adw::ActionRow>();
    let help = Help::new("", "");
    help_suffix(row, &help);
    let show = move |r: &adw::ActionRow| {
        more_help(&help, &r.subtitle().unwrap_or_default());
    };
    show(row);
    row.connect_subtitle_notify(show);
}

/// The same for the words under a group's title.
pub fn group_more(group: &adw::PreferencesGroup) {
    use adw::prelude::PreferencesGroupExt;
    let help = Help::new("", "");
    more_help(&help, &group.description().unwrap_or_default());
    group.set_header_suffix(Some(&help.button));
}

/// "Step 2 of 4" with dots, for the first-start pages.
/// Hides (or shows again) the step dots inside `page`: during the first
/// setup the top bar shows the act instead (demo 0.28 has no dots in the
/// card); an install opened from Settings keeps its dots.
pub fn steps_in_bar(page: &gtk4::Widget, in_bar: bool) {
    let mut todo = vec![page.clone()];
    while let Some(w) = todo.pop() {
        if w.has_css_class("steps") {
            w.set_visible(!in_bar);
            continue;
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            c = x.next_sibling();
            todo.push(x);
        }
    }
}

pub fn steps(now: usize, of: usize, words: &str) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(px(8))
        .halign(gtk4::Align::Center)
        .css_classes(["steps"])
        .build();
    fill_steps(&b, now, of, words);
    b
}

fn fill_steps(b: &gtk4::Box, now: usize, of: usize, words: &str) {
    // The same dots: only the words, so a dot keeps the keyboard.
    let same = format!("steps-{now}-{of}-{}", STEPS_OPEN.get());
    if b.widget_name() == same
        && let Some(l) = b.last_child().and_downcast::<gtk4::Label>()
    {
        if l.label() != words {
            l.set_label(words);
        }
        return;
    }
    b.set_widget_name(&same);
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
    let dots = gtk4::Box::builder()
        .spacing(px(6))
        .valign(gtk4::Align::Center)
        .build();
    dots.set_accessible_role(gtk4::AccessibleRole::Presentation);
    let jump = STEP_JUMP
        .with(|j| j.borrow().clone())
        .filter(|_| STEPS_OPEN.get());
    // Clickable dots: 24 px targets that do not overlap (UX, 2026-12-01).
    if jump.is_some() && now > 1 {
        dots.set_spacing(px(16));
    }
    for i in 1..=of {
        let d = gtk4::Box::builder()
            .css_classes(["step-dot"])
            .valign(gtk4::Align::Center)
            .build();
        if i < now {
            d.add_css_class("done");
        } else if i == now {
            d.add_css_class("now");
        }
        match &jump {
            Some((f, tip)) if i < now => {
                let tip = tip.replace("{n}", &i.to_string());
                let b = gtk4::Button::builder()
                    .css_classes(["flat", "step-btn"])
                    .child(&d)
                    .tooltip_text(&tip)
                    .valign(gtk4::Align::Center)
                    .build();
                b.update_property(&[gtk4::accessible::Property::Label(&tip)]);
                let f = f.clone();
                b.connect_clicked(move |_| f(i));
                dots.append(&b);
            }
            _ => dots.append(&d),
        }
    }
    b.append(&dots);
    b.append(
        &gtk4::Label::builder()
            .label(words)
            .css_classes(["caption-up"])
            .build(),
    );
}

/// What a click on a done step does, and its tooltip ("Back to step {n}").
pub fn set_step_jump(f: StepJump, tip: &str) {
    STEP_JUMP.with(|j| *j.borrow_mut() = Some((f, tip.to_string())));
}

/// Done steps can be opened again (nothing saved or erased yet). Returns
/// whether it changed, so the pages' step lines are drawn again.
pub fn set_steps_open(open: bool) -> bool {
    STEPS_OPEN.replace(open) != open
}

/// Sets the step line of a first-start page again (the number of steps
/// depends on the choices made: no recovery code without encryption).
pub fn set_steps(page: &impl IsA<gtk4::Widget>, now: usize, of: usize, words: &str) {
    if let Some(s) = find_class(page.upcast_ref(), "steps")
        && let Ok(b) = s.downcast::<gtk4::Box>()
    {
        fill_steps(&b, now, of, words);
    }
}

/// The first widget under `w` that has the css class `class`.
pub fn find_class(w: &gtk4::Widget, class: &str) -> Option<gtk4::Widget> {
    if w.has_css_class(class) {
        return Some(w.clone());
    }
    let mut c = w.first_child();
    while let Some(x) = c {
        if let Some(f) = find_class(&x, class) {
            return Some(f);
        }
        c = x.next_sibling();
    }
    None
}

/// Shows or hides the "Step n of m" line of a first-start page (it makes
/// no sense when the page is opened from Settings).
pub fn show_steps(page: &impl IsA<gtk4::Widget>, shown: bool) {
    if let Some(s) = find_class(page.upcast_ref(), "steps") {
        s.set_visible(shown);
    }
}

/// A centred column, at most `width` wide, that holds a page's content.
pub fn panel(children: &[&gtk4::Widget], width: i32) -> adw::Clamp {
    let col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(px(12))
        .css_classes(["panel"])
        .build();
    for c in children {
        col.append(*c);
    }
    let c = clamp(width);
    c.set_child(Some(&col));
    c.set_valign(gtk4::Align::Center);
    c.set_margin_top(px(12));
    c.set_margin_bottom(px(12));
    c.set_margin_start(px(24));
    c.set_margin_end(px(24));
    c
}

/// Like [`panel`], but the page scrolls only `children`; `footer` (the main
/// button or the buttons row) stays in the bottom bar, always in view.
pub fn panel_pinned(children: &[&gtk4::Widget], footer: &gtk4::Widget, width: i32) -> gtk4::Box {
    let content = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(px(12))
        .css_classes(["panel"])
        .build();
    for c in children {
        content.append(*c);
    }
    let c = clamp(width);
    c.set_child(Some(&content));
    c.set_valign(gtk4::Align::Center);
    c.set_margin_top(px(6));
    c.set_margin_bottom(px(6));
    c.set_margin_start(px(24));
    c.set_margin_end(px(24));
    // The bar is at the right edge of the screen, always drawn: a cut page
    // must show that it goes on (UX gate pass 8), not only on hover.
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    page.append(&scroll(&c));
    page.append(&foot_bar(footer));
    page
}

/// Several pinned pieces in one bottom-bar row (demo 0.28 `.foot`): the
/// "why" lines (labels) in the middle, the buttons on the right; a Back
/// row (a box with a stretching gap) keeps Back on the left, with the why
/// lines in its gap.
pub fn foot_row(pins: &[&gtk4::Widget]) -> gtk4::Box {
    let why = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(px(4))
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .build();
    let mut rest: Vec<&gtk4::Widget> = Vec::new();
    for p in pins {
        // A why line with its "?" is a box around the label ([`with_more`]).
        let line = p
            .downcast_ref::<gtk4::Label>()
            .cloned()
            .or_else(|| p.first_child().and_downcast::<gtk4::Label>())
            .filter(|_| !p.is::<gtk4::Button>());
        if let Some(l) = line {
            l.set_justify(gtk4::Justification::Center);
            l.set_halign(gtk4::Align::Center);
            // Never one letter wide: GTK may ask how high the line is at its
            // least width, and the page then grew far below the screen.
            if l.width_chars() < 0 {
                let n = l.label().chars().count().min(24);
                l.set_width_chars(i32::try_from(n).unwrap_or(24));
            }
            why.append(*p);
        } else {
            rest.push(*p);
        }
    }
    let row = gtk4::Box::builder().spacing(px(12)).hexpand(true).build();
    // A Back row: its empty stretching gap becomes the why lines' place.
    let gap = |b: &gtk4::Box| {
        let mut c = b.first_child();
        while let Some(x) = c {
            if x.is_hexpand_set() && x.first_child().is_none() && x.is::<gtk4::Box>() {
                return Some(x);
            }
            c = x.next_sibling();
        }
        None
    };
    if let [one] = rest.as_slice()
        && let Some(nav) = one.downcast_ref::<gtk4::Box>()
        && let Some(g) = gap(nav)
    {
        if why.first_child().is_some() {
            nav.insert_child_after(&why, Some(&g));
            nav.remove(&g);
        }
        nav.set_hexpand(true);
        row.append(nav);
        return row;
    }
    // No Back: the same empty place on the left (demo: 120 px), so the
    // why lines stay in the middle; none while no button shows.
    let left = gtk4::Box::builder().width_request(px(120)).build();
    row.append(&left);
    row.append(&why);
    let buttons: Vec<_> = rest.iter().map(|w| w.downgrade()).collect();
    let sync = move || {
        let shows = |b: &glib::WeakRef<gtk4::Widget>| {
            b.upgrade().is_some_and(|b| b.property::<bool>("visible"))
        };
        left.set_visible(buttons.iter().any(shows));
    };
    sync();
    for p in &rest {
        let sync = sync.clone();
        p.connect_visible_notify(move |_| sync());
    }
    for p in rest {
        p.set_hexpand(false);
        p.set_valign(gtk4::Align::Center);
        row.append(p);
    }
    row
}

/// "Setting up ALP-OS": the line with a "?" and no button in view stood at
/// the right edge (field report 0.3.65; called by lockdown's one GTK test).
#[cfg(test)]
pub(crate) fn a_why_line_stands_in_the_middle(win: &adw::ApplicationWindow) {
    let why = gtk4::Label::builder()
        .label("Why")
        .css_classes(["pin"])
        .justify(gtk4::Justification::Center)
        .build();
    let line = with_more(&why);
    let button = gtk4::Button::builder()
        .label("Cancel")
        .visible(false)
        .build();
    let row = foot_row(&[button.upcast_ref(), line.upcast_ref()]);
    adw::prelude::AdwApplicationWindowExt::set_content(win, Some(&foot_bar(row.upcast_ref())));
    let off = || {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while std::time::Instant::now() < end {
            glib::MainContext::default().iteration(false);
        }
        let b = line.compute_bounds(win).unwrap();
        (b.x() + b.width() / 2.0 - win.width() as f32 / 2.0).abs()
    };
    assert!(win.width() > 300, "{}", win.width());
    assert!(off() < 20.0, "{}", off());
    // Beside Cancel it is still near the middle, not at an edge.
    button.set_visible(true);
    assert!(off() < 40.0, "{}", off());
}

/// Shows `no` beside "ALP-OS" in every bottom bar (owner, 2026-12-24: which
/// build is this, from its first screen on?).
pub fn set_version(no: Option<&str>) {
    let no = no.unwrap_or_default();
    if VERSION.with(|v| v.replace(no.to_string()) != no) {
        VERSIONS.with(|v| {
            v.borrow_mut().retain(|l| match l.upgrade() {
                Some(l) => {
                    l.set_label(no);
                    true
                }
                None => false,
            });
        });
    }
}

/// The sign, the name and the version at the left of a bottom bar.
fn foot_brand() -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(px(8))
        .valign(gtk4::Align::Center)
        .css_classes(["foot-brand"])
        .build();
    b.append(&draw("alp", 26));
    let words = gtk4::Box::builder().spacing(px(6)).build();
    let name = text("ALP-OS", &["brand-name"], false);
    let no = text(&VERSION.with(|v| v.borrow().clone()), &["brand-no"], false);
    for l in [&name, &no] {
        l.set_wrap(false);
        l.set_valign(gtk4::Align::BaselineCenter);
        words.append(l);
    }
    VERSIONS.with(|v| {
        push_live(&mut v.borrow_mut(), no.downgrade(), |l| {
            l.upgrade().is_some()
        })
    });
    b.append(&words);
    b
}

/// The bottom bar (demo 0.70 `.foot`): "ALP-OS" and its version, then the
/// page's buttons, Back and "why" line on one full-width strip of glass,
/// always in view.
pub fn foot_bar(footer: &gtk4::Widget) -> gtk4::Box {
    footer.set_valign(gtk4::Align::Center);
    words_may_wrap(footer);
    let bar = gtk4::Box::builder()
        .css_classes(["footbar"])
        .valign(gtk4::Align::End)
        .build();
    bar.append(&foot_brand());
    if footer.is::<gtk4::Button>() {
        // One button: on the right, its own size (demo: the main action).
        bar.append(&gtk4::Box::builder().hexpand(true).build());
    } else {
        footer.set_hexpand(true);
        if let Some(row) = footer.downcast_ref::<gtk4::Box>() {
            why_in_the_middle(row);
        }
    }
    bar.append(footer);
    bar
}

/// A window over the landscape (demo 0.70 `.win62`): one rounded sheet of
/// paper with the page's `content`, and under it the bottom bar with the way
/// back on the left and `more` on the right. The class `full` on the answer
/// gives it the whole width (Files, the gallery).
pub fn sheet_window(
    content: &impl IsA<gtk4::Widget>,
    back: &gtk4::Button,
    more: &[&gtk4::Widget],
) -> gtk4::Box {
    let body = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .overflow(gtk4::Overflow::Hidden)
        .vexpand(true)
        .css_classes(["win-body"])
        .build();
    content.set_vexpand(true);
    body.append(content);
    back.add_css_class("back");
    back.add_css_class("suggested-action");
    back.set_valign(gtk4::Align::Center);
    let row = gtk4::Box::builder().spacing(px(10)).build();
    row.append(back);
    row.append(&gtk4::Box::builder().hexpand(true).build());
    for w in more {
        w.set_valign(gtk4::Align::Center);
        row.append(*w);
    }
    let foot = foot_bar(row.upcast_ref());
    foot.add_css_class("win-foot");
    let page = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .css_classes(["win"])
        .build();
    page.append(&body);
    page.append(&foot);
    page
}

/// Words on the buttons of a footer stand in one line where there is room,
/// and in two rather than off the screen (QA U05).
fn words_may_wrap(w: &gtk4::Widget) {
    if let Some(l) = w.downcast_ref::<gtk4::Label>() {
        l.set_wrap(true);
        l.set_natural_wrap_mode(gtk4::NaturalWrapMode::None);
        return;
    }
    let mut c = w.first_child();
    while let Some(x) = c {
        words_may_wrap(&x);
        c = x.next_sibling();
    }
}

/// The same for the buttons at the end of every row of a page of Settings.
pub fn rows_may_wrap(page: &gtk4::Widget) {
    let mut c = page.first_child();
    while let Some(x) = c {
        if x.has_css_class("suffixes") {
            words_may_wrap(&x);
        } else {
            rows_may_wrap(&x);
        }
        c = x.next_sibling();
    }
}

/// A row of Back, a "why" line and the main button: the line stands in the
/// middle of the stretch between them (demo 0.28 `.foot .why`), and the
/// stretch stays when the line hides.
fn why_in_the_middle(row: &gtk4::Box) {
    let mut lines = Vec::new();
    let mut gap = None;
    let mut before = None;
    let mut c = row.first_child();
    while let Some(w) = c {
        c = w.next_sibling();
        if w.is::<gtk4::Label>() && w.has_css_class("dim-label") {
            if gap.is_none() && lines.is_empty() {
                before = w.prev_sibling();
            }
            lines.push(w);
        } else if w.is::<gtk4::Box>() && w.is_hexpand_set() && w.first_child().is_none() {
            gap = Some(w);
        }
    }
    if lines.is_empty() {
        return;
    }
    let gap = gap.unwrap_or_else(|| {
        let g = gtk4::Box::builder().hexpand(true).build();
        row.insert_child_after(&g, before.as_ref());
        g.upcast()
    });
    let Some(gap) = gap.downcast_ref::<gtk4::Box>() else {
        return;
    };
    gap.set_orientation(gtk4::Orientation::Vertical);
    gap.set_valign(gtk4::Align::Center);
    for w in lines {
        row.remove(&w);
        w.set_hexpand(true);
        w.set_halign(gtk4::Align::Center);
        gap.append(&w);
    }
}

/// Lets a page scroll when the screen is small (1366 x 768 laptops,
/// large text).
pub fn scroll(child: &impl IsA<gtk4::Widget>) -> gtk4::ScrolledWindow {
    // A page taller than the window shows its scroll bar all the time (not
    // only while the pointer moves), with a shade at the edge where more
    // follows: with large text, choices below the edge were missed (QA 0.3
    // layout #3).
    let sw = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .overlay_scrolling(false)
        .css_classes(["undershoot-top", "undershoot-bottom"])
        .child(child)
        .vexpand(true)
        .build();
    // A centred column has a margin wide enough for the bar. The bar stands
    // in it and takes no room, or everything in the middle would jump to the
    // side when the page grows past the window (a list that arrives).
    if child.is::<adw::Clamp>() {
        sw.add_css_class("centred");
    }
    sw
}

/// `main` with room for messages over its lower edge: they come and go and
/// nothing under them moves (owner's rule, ADR 0083). A press puts one away.
pub fn with_messages(main: &impl IsA<gtk4::Widget>, messages: &[&gtk4::Widget]) -> gtk4::Overlay {
    let over = gtk4::Overlay::builder().child(main).vexpand(true).build();
    let at = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(px(8))
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::End)
        .margin_bottom(px(14))
        .margin_start(px(24))
        .margin_end(px(24))
        .build();
    for m in messages {
        m.add_css_class("over");
        let click = gtk4::GestureClick::new();
        let w = m.downgrade();
        click.connect_released(move |_, _, _, _| {
            if let Some(w) = w.upgrade() {
                w.set_visible(false);
            }
        });
        m.add_controller(click);
        at.append(*m);
    }
    over.add_overlay(&at);
    over
}

/// Shows or hides what is typed in a password field ("Show").
pub fn show_password(e: &gtk4::PasswordEntry, on: bool) {
    if let Some(t) = e.first_child().and_downcast::<gtk4::Text>() {
        t.set_visibility(on);
    }
}

/// Measures `page` again each time it comes on the screen. GTK keeps the
/// sizes it took while a page was hidden, also when its text size or its
/// lines have changed since; then words lie on top of each other, or a gap
/// stays (seen on Home at 125%).
pub fn settle(page: &impl IsA<gtk4::Widget>) {
    fn again(w: &gtk4::Widget) {
        let mut c = w.first_child();
        while let Some(x) = c {
            again(&x);
            c = x.next_sibling();
        }
        w.queue_resize();
    }
    page.connect_map(|p| {
        // Once it has its place: before that GTK does not listen.
        let first = std::cell::Cell::new(true);
        p.add_tick_callback(move |p, _| {
            if first.replace(false) {
                return glib::ControlFlow::Continue;
            }
            again(p.upcast_ref());
            glib::ControlFlow::Break
        });
    });
}

/// Shows the top of a page again: another question on the same page must
/// not open half way down.
pub fn scroll_top(page: &gtk4::Widget) {
    if let Some(sw) = page.downcast_ref::<gtk4::ScrolledWindow>() {
        sw.vadjustment().set_value(0.0);
        return;
    }
    let mut c = page.first_child();
    while let Some(x) = c {
        scroll_top(&x);
        c = x.next_sibling();
    }
}

/// Scrolls the nearest scrolled window so `w` is in view, once it has its
/// place (a form that opens under a list must not open out of sight).
pub fn reveal(w: &impl IsA<gtk4::Widget>) {
    let frames = std::cell::Cell::new(0u8);
    w.add_tick_callback(move |w, _| {
        // The first frame lays the newly shown widget out; the second has
        // its place.
        frames.set(frames.get() + 1);
        if frames.get() < 2 {
            return gtk4::glib::ControlFlow::Continue;
        }
        let sw = w
            .ancestor(gtk4::ScrolledWindow::static_type())
            .and_downcast::<gtk4::ScrolledWindow>();
        let content = sw.as_ref().and_then(|s| s.child()).map(|c| {
            c.downcast_ref::<gtk4::Viewport>()
                .and_then(|v| v.child())
                .unwrap_or(c)
        });
        if let (Some(sw), Some(content)) = (sw, content)
            && let Some(b) = w.compute_bounds(&content)
        {
            let adj = sw.vadjustment();
            let (top, bottom) = (f64::from(b.y()), f64::from(b.y() + b.height()));
            if bottom > adj.value() + adj.page_size() {
                adj.set_value((bottom - adj.page_size()).min(top));
            } else if top < adj.value() {
                adj.set_value(top);
            }
        }
        gtk4::glib::ControlFlow::Break
    });
}

/// A labelled field: the label above, spoken as the field's name.
pub fn field(label: &str, entry: &(impl IsA<gtk4::Widget> + IsA<gtk4::Accessible>)) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(px(6))
        .build();
    let l = text(label, &["field-label"], false);
    l.set_mnemonic_widget(Some(entry));
    entry.update_relation(&[gtk4::accessible::Relation::LabelledBy(&[l.upcast_ref()])]);
    b.append(&l);
    b.append(entry);
    b
}

/// A large Cancel for a page that shows a slide to confirm (owner
/// 2026-12-12: such a page can always be cancelled, with a big button at
/// the bottom). `on` false gives the button back its Back look.
pub fn cancel_role(b: &gtk4::Button, on: bool, t: &alp_screen::i18n::Texts) {
    if on {
        set_button_icon_text(b, "window-close-symbolic", &t.t("common.cancel"));
        b.add_css_class("cancel-big");
    } else {
        set_button_icon_text(b, "go-previous-symbolic", &t.t("common.back"));
        b.remove_css_class("cancel-big");
    }
}

/// Whether Enter in a field may press a page's main button: only when the
/// button is there, enabled, and not one of the buttons the design guards
/// with a slide or hold (erase, format, start over, power off). Those keep
/// their slide.
pub fn enter_may_press(visible: bool, sensitive: bool, guarded: bool) -> bool {
    visible && sensitive && !guarded
}

/// Marks a button as guarded: Enter in a field never presses it.
pub fn mark_guarded(b: &gtk4::Button) {
    b.add_css_class("guarded");
}

/// Enter in a field presses the page's main button (the one shared place for
/// this); does nothing when the button is disabled or guarded.
pub fn press_main(b: &gtk4::Button) {
    if enter_may_press(b.is_visible(), b.is_sensitive(), b.has_css_class("guarded")) {
        b.emit_clicked();
    }
}

/// Enter in a field moves to the next field.
pub fn focus_next(w: &impl IsA<gtk4::Widget>) {
    w.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::{enter_may_press, scale_css};

    #[test]
    fn pixel_sizes_follow_the_scale() {
        assert_eq!(
            scale_css("a { min-height: 34px; margin: 0 8px; }", 1.5),
            "a { min-height: 51px; margin: 0 12px; }"
        );
        // Colours, points and names are left alone; a hairline stays one pixel.
        assert_eq!(
            scale_css(
                "x { color: #1d1d1f; font-size: 12pt; border: 1px solid; }",
                1.0
            ),
            "x { color: #1d1d1f; font-size: 12pt; border: 1px solid; }"
        );
        assert_eq!(scale_css("b { border: 1px; }", 0.5), "b { border: 1px; }");
        assert_eq!(
            scale_css("c { letter-spacing: -0.2px; }", 1.5),
            "c { letter-spacing: -0.3px; }"
        );
    }

    /// `css` with every `open ... close` left out.
    fn without(css: &str, open: &str, close: &str) -> String {
        let mut parts = css.split(open);
        let mut out = parts.next().unwrap_or("").to_string();
        for p in parts {
            out.push_str(p.split_once(close).map_or("", |x| x.1));
        }
        out
    }

    /// A coloured main button has white words everywhere: no rule gives it
    /// another colour, and one rule keeps the text colour of the bar, card
    /// or page it stands on out of it.
    #[test]
    fn a_coloured_button_never_has_dark_words() {
        let css = without(super::CSS, "/*", "*/");
        let mut seen = 0;
        for rule in css.split('}') {
            let Some((names, body)) = rule.rsplit_once('{') else {
                continue;
            };
            let own = without(names, ":not(", ")");
            if !own.contains(".suggested-action") && !own.contains(".destructive-action") {
                continue;
            }
            for v in body
                .split(';')
                .filter_map(|d| d.trim().strip_prefix("color:"))
            {
                let v = v.trim();
                seen += 1;
                assert!(
                    ["@a_acc_fg", "@a_dis_fg", "#ffffff"]
                        .iter()
                        .any(|w| v == *w || v == format!("alpha({w}, 0.75)")),
                    "{} has the text colour {v}",
                    names.trim()
                );
            }
        }
        assert!(seen >= 6, "the rules were not found: {seen}");
        // The words of a button that cannot be pressed yet are the same
        // white, only weaker.
        for look in [super::DARK, super::LIGHT] {
            assert!(look.contains("@define-color a_dis_fg alpha(@a_acc_fg,"));
        }
        for kind in ["suggested-action", "destructive-action"] {
            assert!(css.contains(&format!(".alp button.{kind}.{kind} label,")));
        }
    }

    #[test]
    fn the_whole_sheet_scales() {
        for look in [super::Look::Dark, super::Look::Light] {
            let s = super::sheet(look, super::Colours::DEFAULT, 2.0);
            assert!(s.contains("min-height: 84px"));
            assert!(!s.contains("min-height: 42px"));
        }
    }

    /// A page colour the sheet uses has a value in both looks, so nothing
    /// is left without a colour in one of them.
    #[test]
    fn both_looks_name_every_colour() {
        let names = |css: &str| -> std::collections::BTreeSet<String> {
            css.split("@define-color ")
                .skip(1)
                .filter_map(|l| l.split(' ').next().map(str::to_string))
                .collect()
        };
        // And those the person chooses.
        let own = |dark| super::Colours::DEFAULT.css(dark);
        let dark = names(&format!("{}{}", super::DARK, own(true)));
        let light = names(&format!("{}{}", super::LIGHT, own(false)));
        assert_eq!(dark, light);
        let mut used = std::collections::BTreeSet::new();
        for part in super::CSS.split('@').skip(1) {
            let name: String = part
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if ["a_", "h_", "i_"].iter().any(|p| name.starts_with(p)) {
                used.insert(name);
            }
        }
        assert!(used.len() > 30);
        let missing: Vec<_> = used.difference(&dark).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    /// Text on its own background: at least 4.5:1 in both looks.
    #[test]
    fn texts_are_readable_in_both_looks() {
        let value = |css: &str, name: &str| -> [f64; 3] {
            let at = css.find(&format!("@define-color {name} #")).expect(name);
            let hex = &css[at + 14 + name.len() + 2..][..6];
            [0, 2, 4].map(|i| f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap()) / 255.0)
        };
        let light = |c: [f64; 3]| {
            let l = c.map(|v| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]
        };
        for (which, css) in [("dark", super::DARK), ("light", super::LIGHT)] {
            for (ink, ground) in [
                ("a_txt", "a_bg"),
                ("a_txt", "a_surf2"),
                ("a_sub", "a_bg"),
                ("a_sub", "a_surf"),
                ("a_sub", "a_surf2"),
                ("a_mut", "a_bg"),
                ("a_cgt", "a_cg"),
                ("a_cat", "a_ca"),
                ("a_crt", "a_cr"),
                ("a_cbt", "a_cb"),
                ("a_cbt", "a_bg"),
            ] {
                let (a, b) = (light(value(css, ink)), light(value(css, ground)));
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(ratio >= 4.5, "{which}: {ink} on {ground}: {ratio:.2}");
            }
        }
    }

    #[test]
    fn enter_never_reaches_guarded_or_disabled_buttons() {
        assert!(enter_may_press(true, true, false));
        assert!(!enter_may_press(true, false, false));
        assert!(!enter_may_press(false, true, false));
        assert!(!enter_may_press(true, true, true));
    }
}
