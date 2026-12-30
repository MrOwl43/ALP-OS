// SPDX-License-Identifier: AGPL-3.0-or-later
//! The screen's look: the owner's clickable demo 0.28, in dark and light.
//!
//! Pages stand on a plain background (no floating window, no wallpaper):
//! a 92 px icon tile, the title and one line in the middle, then rows that
//! are cards of their own; one blue main button. Home and the lock screen
//! have the colour the person chose or their own photo, and tiles with a border in their own
//! colour. The two colour sets are the demo's `#frame` variables, as named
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
mod wrap;
pub use wrap::wrap;

/// The demo's two appearances (Welcome and Settings > Display).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Look {
    #[default]
    Dark,
    Light,
}

/// What [`install`] starts with, until alpd says what was chosen
/// (`prefs.ui_dark`).
pub struct Theme {
    pub look: Look,
}

impl Theme {
    /// The demo starts dark.
    pub const DEFAULT: Theme = Theme { look: Look::Dark };
}

/// The demo's dark colours (`#frame`): `a_*` surfaces and texts, `h_*` the
/// icon tile at the top of a page, `i_*` icons.
const DARK: &str = "
@define-color a_bg #242424; @define-color a_surf #303030; @define-color a_surf2 #3a3a3a;
@define-color a_hov #464646; @define-color a_top #1c1c1c; @define-color a_txt #ffffff;
@define-color a_sub #c4c6cc; @define-color a_mut #9aa0aa; @define-color a_inp #1c1c1c;
@define-color a_line #4a4a4a; @define-color a_sel #2c3a4d; @define-color a_hb #2b2f38;
@define-color a_cg #17402b; @define-color a_cgt #8ff0b3; @define-color a_ca #4d3a10;
@define-color a_cat #ffd166; @define-color a_cr #4d1d1f; @define-color a_crt #ff9a8a;
@define-color a_cb #17314f; @define-color a_cbt #9cc4f5; @define-color a_vio #dc8add;
@define-color a_tea #5ff5e6; @define-color a_hero #303030;
@define-color a_veil rgba(10,15,24,0.48);
@define-color a_step #83baff; @define-color a_rule #424242; @define-color a_tile #404040;
@define-color h_gr #173a28; @define-color h_or #4a3318; @define-color h_bl #17314f;
@define-color h_go #473814; @define-color h_pu #33204a; @define-color h_lm #2b3410;
@define-color i_ok #57e389; @define-color i_warn #f5c211; @define-color i_or #ff9a3d;
@define-color i_bad #ff7b63; @define-color i_blue #62a0ea; @define-color i_vio #dc8add;
@define-color i_tea #33d1c9; @define-color i_lime #bbdb4d;
@define-color a_dis alpha(@a_acc, 0.42); @define-color a_dis_fg alpha(@a_acc_fg, 0.6);
";

/// The demo's light colours (`#frame.light`). Icons are darker here, as in
/// the demo (`brightness(.72)`).
const LIGHT: &str = "
@define-color a_bg #f3f3f1; @define-color a_surf #ffffff; @define-color a_surf2 #e4e4e1;
@define-color a_hov #d8d8d4; @define-color a_top #e9e9e6; @define-color a_txt #1d1d1f;
@define-color a_sub #4a4a52; @define-color a_mut #6b6b74; @define-color a_inp #ffffff;
@define-color a_line #bdbdb8; @define-color a_sel #dfeafb; @define-color a_hb #eaf1fb;
@define-color a_cg #d7f3e1; @define-color a_cgt #0d6b36; @define-color a_ca #fff0c4;
@define-color a_cat #7a5200; @define-color a_cr #fde0dd; @define-color a_crt #a3191b;
@define-color a_cb #dcebff; @define-color a_cbt #134f9e; @define-color a_vio #7b3fc4;
@define-color a_tea #006666; @define-color a_hero #e4e4e1;
@define-color a_veil rgba(255,255,255,0.5);
@define-color a_step #185fae; @define-color a_rule #e2e2e2; @define-color a_tile #ffffff;
@define-color h_gr #d3f1df; @define-color h_or #fbe5cc; @define-color h_bl #d8e6fa;
@define-color h_go #fff2c9; @define-color h_pu #ead9f3; @define-color h_lm #eaf2c0;
@define-color i_ok #1f8a4c; @define-color i_warn #9a6700; @define-color i_or #b85c00;
@define-color i_bad #c4351c; @define-color i_blue #1a5fb4; @define-color i_vio #8a3fb0;
@define-color i_tea #0b7a75; @define-color i_lime #5c7300;
@define-color a_dis alpha(@a_acc, 0.62); @define-color a_dis_fg alpha(@a_acc_fg, 0.9);
";

const CSS: &str = r#"
@define-color accent_bg_color @a_acc;
@define-color accent_fg_color @a_acc_fg;
@define-color accent_color @a_cbt;
@define-color window_bg_color @a_bg;
@define-color window_fg_color @a_txt;
@define-color view_bg_color @a_inp;
@define-color view_fg_color @a_txt;
@define-color card_bg_color @a_surf;
@define-color card_fg_color @a_txt;
@define-color dialog_bg_color @a_bg;
@define-color dialog_fg_color @a_txt;
@define-color popover_bg_color @a_surf;
@define-color popover_fg_color @a_txt;
@define-color destructive_bg_color #c01c28;
@define-color destructive_fg_color #ffffff;
@define-color destructive_color @a_crt;
@define-color error_color @a_crt;
@define-color warning_color @a_cat;
@define-color success_color @a_cgt;

window.alp { background-color: @a_bg; background-image: none; color: @a_txt; font-size: 12pt; }

/* Icons without a size of their own follow the screen scale (this sheet's
   pixel sizes are multiplied by it). */
image { -gtk-icon-size: 16px; }

/* Text */
.dim-label { opacity: 1; color: @a_sub; }
/* Row captions: libadwaita dims them; the demo's grey (4.5:1) is needed. */
row .subtitle, expander row .subtitle { opacity: 1; color: @a_sub; }
/* Greyed rows (a disk that cannot be used) stay readable: 3:1 at least. */
.alp row:disabled { opacity: 0.8; }
.alp row:disabled .title, .alp row:disabled .subtitle { color: @a_sub; }
.alp .title-1 { font-size: 21pt; font-weight: 700; }
.alp .title-2 { font-size: 17pt; font-weight: 700; }
.alp .title-set { font-size: 18pt; font-weight: 700; }
.alp .title-3 { font-size: 14pt; font-weight: 600; }
/* ALL SET UP, WELCOME HOME! */
.alp .title-big { font-size: 26.4pt; font-weight: 700; }
.lead { font-size: 12pt; color: @a_sub; }
.caption-up { font-size: 10pt; font-weight: 600; color: @a_mut; }
.error { color: @a_crt; }
.warning { color: @a_cat; }
.success { color: @a_cgt; }

/* Home and the lock screen: the colour the person chose, or their photos
   behind Home with a veil over them, so that every word can be read. */
.home-scroll { background-color: @a_home; }
.lock-page { background-color: @a_lock; }
.home-scroll.photo, .lock-page.photo { background-color: transparent; }
.home-scroll.photo .glass .dim-label, .home-scroll.photo .glass .caption-up { color: @a_txt; }
.home-scroll.photo .sect { color: @a_txt; font-weight: 700; }

/* Top bar (demo 0.28): one solid line, 52 px; power on the left, the
   setup's progress or the clock in the middle, the switches on the right. */
.topbar { background-color: @a_top; min-height: 52px; padding: 0 14px; color: @a_txt;
  border-bottom: 1px solid rgba(0,0,0,0.2); }
.topbar label { color: @a_txt; }
.topbar .brand { font-weight: 800; letter-spacing: 0.3px; }
.topbar .tag { background-color: @a_ca; color: @a_cat; border-radius: 99px;
  padding: 1px 10px; font-size: 9.5pt; font-weight: 700; }
.topbar .ip { font-family: monospace; font-size: 11pt; }
.topbar .stat { padding: 0 4px; color: @a_txt; }
.topbar .stat.tone-warn { color: @a_cat; }
.topbar .stat.tone-bad { color: @a_crt; }
.bar-logo { margin: -4px; }
.topbar button { min-height: 40px; min-width: 40px; padding: 0; border-radius: 8px;
  background: transparent; color: @a_txt; box-shadow: none; border: none; }
.topbar button:hover { background-color: @a_surf2; }
.topbar .home-btn { background-color: @a_surf2; padding-left: 12px; padding-right: 12px; }
.topbar .tone-ok { color: @a_txt; }
.topbar .tone-warn { color: @a_cat; }
.topbar .tone-bad { color: @a_crt; }
.topbar .act-name { font-size: 10.5pt; font-weight: 600; color: @a_sub; }
.topbar .stat { font-size: 12.6pt; font-weight: 600; }
.act-bar { min-width: 34px; min-height: 5px; border-radius: 3px; background-color: @a_surf2; }
.act-bar.done { background-color: #3584e4; }
.act-bar.now { min-width: 44px; background-color: @a_txt; }
.topbar .bat-text { font-size: 9.6pt; font-weight: 400; }
.topbar .kbd-text { font-size: 10pt; font-weight: 700; }

/* Bottom bar (demo 0.28): 76 px, the top bar's colour; Back on the left,
   the page's "why" line in the middle, the page's buttons on the right. */
.footbar { background-color: @a_top; min-height: 76px; padding: 0 22px; color: @a_txt;
  border-top: 1px solid rgba(0,0,0,0.2); }
.footbar label { color: @a_txt; }
.footbar button.suggested-action label { color: @a_acc_fg; }
.footbar button.destructive-action label { color: #ffffff; }
/* A message over the page (`with_messages`). */
.over { box-shadow: 0 4px 18px rgba(0,0,0,0.38); }
label.over { background-color: @a_surf2; color: @a_txt; border-radius: 10px; padding: 8px 14px; }
/* The bar keeps its height, whatever is told in it (ADR 0083). */
.footbar .note.in-bar { padding: 6px 12px; }
.footbar .heat-note label { font-size: 11.5pt; font-weight: 600; }
.footbar .stick-note button { min-width: 40px; min-height: 40px; padding: 0; color: @a_txt; }
.over-bar { background-color: @a_cr; border: 1px solid @a_line; border-radius: 12px; padding: 3px 8px 3px 14px; }
.over-bar label { font-size: 11.5pt; font-weight: 600; color: @a_crt; }
.over-bar button { min-width: 40px; min-height: 40px; padding: 0; color: @a_crt; }
.footbar .error { color: @a_crt; }
.footbar .dim-label { color: @a_sub; font-size: 11pt; font-weight: normal; }
.footbar .dim-label.strong { color: @a_txt; font-weight: 600; }
/* 46 px and 166 px with the padding, as the demo counts them. */
.alp .footbar button.pill { padding: 5px 24px; min-height: 36px; }
.alp .footbar button.suggested-action { min-width: 118px; }
.alp .footbar button.pill:not(.suggested-action):not(.destructive-action) { min-width: 72px; }

/* Settings > Display: the colours to choose from */
.alp button.swatch:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn) { min-width: 28px; min-height: 28px; padding: 0; border-radius: 99px; border: none; box-shadow: none; outline-offset: 2px; }
.alp button.swatch.paper:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn) { min-width: 24px; min-height: 24px; border: 2px solid @a_line; }
.alp button.swatch:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):checked { box-shadow: inset 0 0 0 3px @a_txt; }
.alp button.swatch.paper:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):checked { box-shadow: none; outline: 2px solid @a_acc; }
.alp button.swatch:focus-visible { outline: 3px solid @a_cbt; }
.wall-veil { background-color: @a_veil; }

/* Status colours (text and glyphs) */
.tone-ok { color: @a_cgt; }
.tone-warn { color: @a_cat; }
.tone-bad { color: @a_crt; }
.tone-blue { color: @a_cbt; }
.tone-violet { color: @a_vio; }
.tone-teal { color: @a_tea; }
.tone-grey { color: @a_sub; }

/* The icon before a row or a tile's name: the demo's colour on a tint of itself */
.chip { border-radius: 11px; padding: 8px; }
.pg-welcome .chip { border-radius: 13px; padding: 10px; }
.pg-welcome .boxed-list > row { min-height: 62px; }
.alp .pg-welcome .title-1 { font-size: 24pt; }
.chip.tone-ok { background-color: alpha(#57e389, 0.15); color: @i_ok; }
.chip.tone-warn { background-color: alpha(#f5c211, 0.15); color: @i_warn; }
.chip.tone-bad { background-color: alpha(#ff7b63, 0.15); color: @i_bad; }
.chip.tone-blue { background-color: alpha(#62a0ea, 0.15); color: @i_blue; }
.chip.tone-violet { background-color: alpha(#dc8add, 0.15); color: @i_vio; }
.chip.tone-teal { background-color: alpha(#33d1c9, 0.15); color: @i_tea; }
.chip.tone-orange { background-color: alpha(#ffa348, 0.15); }
.chip.tone-lime { background-color: @h_lm; color: @i_lime; }
.chip.tone-grey { background-color: @a_surf2; color: @a_sub; }

/* The icon at the top of a page: a 92 px tile */
.hero-badge { border-radius: 24px; padding: 18px; background-color: @a_hero; }
.hero-badge.small { padding: 24px; }
.hero-badge.w100 { padding: 20px; }
.hero-badge.w110 { padding: 22px; }
.hero-badge.w120 { padding: 24px; }
.hero-badge.tone-ok { background-color: @h_gr; color: @i_ok; }
.hero-badge.tone-warn { background-color: @h_or; color: @i_or; }
.hero-badge.tone-bad { background-color: @a_cr; color: @i_bad; }
.hero-badge.tone-blue { background-color: @h_bl; color: @i_blue; }
.hero-badge.tone-violet { background-color: @h_pu; color: @i_vio; }
.hero-badge.tone-teal { background-color: alpha(#33d1c9, 0.18); color: @i_tea; }
.hero-badge.tone-warn.gold { background-color: @h_go; color: #f5c211; }
.hero-badge.tone-lime { background-color: @h_lm; color: @i_lime; }
.hero-badge.plain { background-color: @a_hero; }
/* Welcome: the computer itself, without a tile */
.hero-badge.tone-grey { background: none; padding: 0; color: @i_blue; }
/* Home and lock screen: the status on a white disc */
.hero-badge.ring { border-radius: 999px; padding: 11px; background-color: #ffffff; }
.hero-badge.ring.tone-ok { background-color: #ffffff; color: #1c7c3c; }
.hero-badge.ring.tone-warn { background-color: #ffffff; color: #b36b00; }
.hero-badge.ring.tone-bad { background-color: #ffffff; color: #c4000f; }

/* Pages stand on the background itself: no floating window */
.alp .card, .panel, .window-card { background-color: transparent; color: @a_txt; border: none; box-shadow: none; }
.panel { padding: 0; }
.window-card { padding: 0; }
/* Every slide screen: a large Cancel at the bottom (owner 2026-12-12). */
.cancel-big { min-height: 48px; min-width: 220px; font-weight: 700; }
/* Delete screens: red-and-white striped frame on STOP and LAST CHANCE */
.hazard-frame { padding: 13px; border-radius: 16px;
  background-image: repeating-linear-gradient(45deg, #ffffff 0px, #ffffff 22px, #d4202c 22px, #d4202c 44px); }
.hazard-inner { padding: 12px 22px; border-radius: 12px; background-color: #16080a; color: #ffffff; }
.wiz-unsure { background-color: #ffe23d; color: #b10c1b; font-weight: 800; font-size: 15.8pt; border-radius: 7px; padding: 3px 12px; }
.wiz-what { font-size: 15.8pt; font-weight: 600; }
.wiz-last { font-size: 13.2pt; }
.wiz-last.small { font-size: 11.6pt; }
.alp .hazard-inner checkbutton.wiz-card { padding: 10px 14px; border: 3px solid #6b6b70; border-radius: 14px; background-color: #2b2b2e; }
.alp .hazard-inner checkbutton.wiz-card:checked { border-color: #ffffff; background-color: #3a3a3f; }
.hazard-inner .wiz-card radio { margin-right: 10px; min-width: 16px; min-height: 16px; border-radius: 99px; background-color: transparent; border: 3px solid #bbbbbb; box-shadow: none; }
.hazard-inner .wiz-card radio:checked { color: #ffffff; border-color: #ffffff; }
.hazard-inner .wiz-way { font-size: 13.2pt; font-weight: 700; }
.hazard-inner checkbutton label.wiz-time { color: #ffd3cc; font-weight: 700; }
.wiz-backup { background-color: #d2ced0; color: #34151a; font-weight: 700; font-size: 13.7pt; border-radius: 10px; padding: 9px 18px; }
.hazard-inner label.wiz-why { color: #ffb3a8; font-size: 13.2pt; }
.stage-words { font-size: 10.5pt; font-weight: 600; color: @a_txt; margin-top: 4px; }

.scene-card { background-color: @a_surf; border: 1px solid @a_rule; border-radius: 16px; padding: 24px 32px 26px 32px; }
.scene-disk { font-size: 10.6pt; font-weight: 600; color: @a_sub; }
.scene-no { min-width: 22px; min-height: 22px; border-radius: 99px; background-color: @a_cb; color: @a_cbt; font-size: 9.75pt; font-weight: 700; }
.scene-next { border-left: 1px solid @a_rule; padding-left: 22px; }
.scene-words { font-size: 12.7pt; font-weight: 600; }
.scene-head { border-bottom: 1px solid @a_rule; padding-bottom: 20px; }
.step-no { min-width: 26px; min-height: 26px; border-radius: 99px; background-color: @a_cb; color: @a_cbt; font-weight: 700; }
.boot-stage { background-color: @a_bg; border: 1px solid @a_rule; border-radius: 16px; padding: 9px 14px 12px 14px; }
.boot-stage.dark { background-color: #242424; border-color: #424242; }

/* What comes in with a page (demo 0.28 `enterStep`). GTK leaves all of this
   out for a person who asked for less motion. */
@keyframes lift-in { from { opacity: 0.15; transform: translateY(9px); } to { opacity: 1; transform: none; } }
@keyframes arrive { 0% { transform: scale(0.88); opacity: 0.2; } 66% { transform: scale(1.035); } 100% { transform: none; opacity: 1; } }
@keyframes dialog-in { from { opacity: 0.15; transform: translateY(7px) scale(0.988); } to { opacity: 1; transform: none; } }
.comes-in .boxed-list > row, .comes-in > flowboxchild, .comes-in .fact-row { animation: lift-in 310ms cubic-bezier(0.2, 0.8, 0.2, 1) backwards; }
.comes-in .boxed-list > row:nth-child(2), .comes-in > flowboxchild:nth-child(2), .comes-in .fact-row:nth-child(2) { animation-delay: 35ms; }
.comes-in .boxed-list > row:nth-child(3), .comes-in > flowboxchild:nth-child(3), .comes-in .fact-row:nth-child(3) { animation-delay: 70ms; }
.comes-in .boxed-list > row:nth-child(4), .comes-in > flowboxchild:nth-child(4), .comes-in .fact-row:nth-child(4) { animation-delay: 105ms; }
.comes-in .boxed-list > row:nth-child(5), .comes-in > flowboxchild:nth-child(5), .comes-in .fact-row:nth-child(5) { animation-delay: 140ms; }
.comes-in .boxed-list > row:nth-child(n+6), .comes-in > flowboxchild:nth-child(n+6), .comes-in .fact-row:nth-child(n+6) { animation-delay: 175ms; }
.wiz-popup { animation: dialog-in 240ms cubic-bezier(0.2, 0.8, 0.2, 1); }
.alp button.wiz-btn.pill { min-height: 30px; min-width: 82px; padding: 10px 34px; font-size: 13.8pt; font-weight: 600; }
.alp .hazard-inner > button.wiz-btn.pill { min-width: 56px; padding: 9px 28px; font-size: 12.6pt; }
.hazard-inner label, .wiz-popup-inner button.destructive-action label { color: #ffffff; }
.hazard-inner .wiz-unsure label, .hazard-inner label.wiz-unsure { color: #b10c1b; }
.hazard-inner .wiz-backup label, .hazard-inner label.wiz-backup { color: #34151a; }
.hazard-inner .lead, .hazard-inner .dim-label { color: #d9d9d9; }
.wiz-popup-inner .lead { color: @a_sub; }
.alp .hazard-inner button.wiz-cancel.cancel-big.pill:not(.flat):not(.suggested-action) { background-color: #5a5355; color: #ffffff; }
.alp .hazard-inner button.wiz-cancel.cancel-big.pill:not(.flat):not(.suggested-action):hover { background-color: #444444; }
.hazard-inner button.wiz-cancel label { color: #ffffff; }
.hazard-inner checkbutton label { color: #ffffff; }
.alp .hazard-inner button.help-btn:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn) { background-color: #442329; color: #ffffff; }
/* One ring round the whole line, not a second one round its box. */
.alp checkbutton:focus:focus-visible > check, .alp checkbutton:focus:focus-visible > radio { outline: none; }
.alp .hazard-inner button.destructive-action { background-color: #d4202c; }
.hazard-inner check { margin-right: 6px; min-width: 20px; min-height: 20px; border-radius: 5px; background-color: #ffffff; border: none; box-shadow: none; }
.hazard-inner check:checked { color: #d4202c; }
/* The first popup and the Live notice: a dialog with a yellow top edge */
.wiz-popup { border-radius: 16px; border-top: 6px solid #f5c211; background-color: @a_surf; }
.wiz-popup-inner { padding: 22px; }
.wiz-popup-inner .wiz-title { font-size: 18pt; font-weight: 700; }
.alp .wiz-popup-inner button.wiz-btn.pill { min-width: 56px; min-height: 28px; padding: 10px 28px; font-size: 12.6pt; }
.wiz-shade { background-color: rgba(0,0,0,0.7); }
.wiz-page { background-color: @a_bg; }

/* The setup's questions: less air between the title, its line and what
   follows than a libadwaita page has */
preferencespage.ask > scrolledwindow > viewport > clamp > box { margin: 8px 12px 18px 12px; border-spacing: 16px; }
label.pick-hint { font-size: 11pt; color: @a_sub; }

/* The disk pages */
.disk-page label { color: @a_txt; }
.disk-page .dim-label { color: @a_sub; }
.disk-page label.disk-step { color: @a_step; font-size: 11pt; font-weight: 700; letter-spacing: 0.3px; }
.disk-section { margin-top: 4px; }
.disk-section label { font-size: 11.6pt; font-weight: 600; }
.disk-title { font-size: 20.75pt; font-weight: 700; }
.pair-bar { min-width: 19px; min-height: 6px; border-radius: 99px; background-color: alpha(@a_txt, 0.13); }
.pair-bar.now { background-color: @a_step; }
.pair-bar.was { background-color: alpha(@a_step, 0.46); }
.disk-name { font-size: 12.7pt; font-weight: 700; }
.disk-kind { font-size: 10pt; font-weight: 500; }
.disk-card-big .disk-name { font-size: 15.6pt; }
.disk-card-big .disk-kind { font-size: 12pt; }
.disk-art { padding: 8px; }
.disk-art-row { padding: 2px; }
.disk-free { font-size: 10.3pt; }
.disk-card-big .disk-free { font-size: 12pt; }
.disk-ring { min-width: 20px; min-height: 20px; border: 6px solid alpha(@a_txt, 0.13); border-radius: 99px; }
.disk-ring.big { min-width: 26px; min-height: 26px; border-width: 8px; }
.disk-bar { min-height: 5px; border-radius: 9px; background-color: alpha(@a_txt, 0.13); }
.disk-bar.big { min-height: 7px; }
.disk-page flowboxchild { padding: 0; }
.pair-steps { background-color: @a_surf; border-radius: 14px; border-left: 6px solid #3584e4; padding: 14px 18px; }
.qr-of { color: #444444; font-size: 9.6pt; margin-top: 4px; }
.alp button.app-tile.tile-btn { background-color: @a_surf; border: 1px solid @a_rule; border-radius: 18px; padding: 30px 18px; }
.alp button.app-tile.tile-btn:hover, .alp button.app-tile.tile-btn:focus-visible { border-color: @a_acc; background-color: @a_sel; }
.alp button.app-tile label { color: @a_txt; font-weight: 400; }
.alp button.app-tile label.app-name { font-size: 14.5pt; font-weight: 700; }
.alp button.app-tile label.dim-label { color: @a_sub; }
.app-brand { min-width: 62px; min-height: 62px; border-radius: 16px; background-color: @a_cb; margin-bottom: 8px; }
.app-brand.other { background-color: #ffffff; }
.os-line { padding: 8px 18px 8px 24px; min-height: 25px; border-radius: 11px; background-color: @a_surf;
  background-repeat: no-repeat; background-size: 9px 100%; background-position: left center;
  background-image: repeating-linear-gradient(45deg, #ffffff 0px, #ffffff 6px, #2a6fdb 6px, #2a6fdb 12px); }
.disk-page .os-line label { font-size: 10.8pt; }
.disk-page .os-line label.os-name { font-weight: 600; }
.disk-fold { border-top: 1px solid @a_line; padding-top: 10px; margin-top: 2px; }
.alp .disk-page button.disk-fold-head { min-height: 32px; padding: 0 2px; background: none; box-shadow: none; }
.disk-page .disk-fold-head image { color: @a_sub; }
.disk-page .disk-fold-head label { color: @a_sub; font-size: 11.6pt; font-weight: 600; }
.disk-page .disk-count { background-color: @a_surf2; border-radius: 7px; padding: 2px 6px; font-size: 9.75pt; font-weight: 700; }
.alp .disk-page button.disk-do { min-height: 26px; padding: 8px 13px; border-radius: 10px; font-size: 10.5pt; font-weight: 600; }
.disk-card { padding: 10px 16px 10px 23px; border-radius: 14px; background-color: @a_surf; border: 1px solid @a_rule;
  background-repeat: no-repeat; background-size: 9px 100%; background-position: left center;
  background-image: linear-gradient(@a_surf2, @a_surf2); }
.disk-card:hover { background-color: @a_surf2; }
.disk-card-big { padding: 22px 24px 22px 23px; border-radius: 19px; min-width: 290px; }
.disk-card-rec { background-image: linear-gradient(#57e389, #57e389); }
.disk-card-system { background-image: repeating-linear-gradient(45deg, #ffffff 0px, #ffffff 6px, #d4202c 6px, #d4202c 12px); }
.disk-card-archive { background-image: none; background-color: #ffffff; border-radius: 0; padding: 7px 12px 7px 18px;
  border: 5px solid transparent; border-image: repeating-linear-gradient(45deg, #2fbf71 0px, #2fbf71 9px, #d6dad7 9px, #d6dad7 18px) 5; }
.disk-card-archive:hover { background-color: #f1faf4; }
.disk-page .disk-card-archive label { color: #111111; }
.disk-page .disk-card-archive .dim-label { color: #555555; }
.disk-page .disk-card-archive .chip-enc { background-color: #dbe8fb; }
.disk-page .disk-card-archive .chip-enc label { color: #1b4f9c; }
.disk-page .disk-card-archive .chip-open { background-color: #bbdb4d; }
.disk-page .disk-card-archive .chip-open label { color: #233300; }
.disk-legend { margin-top: 12px; padding: 10px 0; border-top: 1px solid @a_line; }
.leg { min-width: 20px; min-height: 12px; border-radius: 3px; background-color: @a_surf2; }
.leg-rec { background-color: #57e389; }
.leg-old { background-image: repeating-linear-gradient(45deg, #2fbf71 0px, #2fbf71 4px, #d6dad7 4px, #d6dad7 8px); }
.leg-sys { background-image: repeating-linear-gradient(45deg, #ffffff 0px, #ffffff 4px, #d4202c 4px, #d4202c 8px); }
.leg-os { background-image: repeating-linear-gradient(45deg, #ffffff 0px, #ffffff 4px, #2a6fdb 4px, #2a6fdb 8px); }
.leg-off { background-color: #555555; }
.path-map { background-color: @a_surf; border: 1px solid @a_rule; border-radius: 17px; padding: 3px 13px; min-width: 286px; }
.path-line { min-height: 54px; }
.path-line + .path-line { border-top: 1px solid @a_rule; }
.disk-page .path-done { background-color: #1a8752; color: #ffffff; border-radius: 99px; min-width: 15px; min-height: 15px; font-size: 7.5pt; font-weight: 700; margin: 12px -6px -3px 15px; }
.path-arrow { min-height: 1px; background-color: @a_rule; }
.path-point { color: @a_step; margin-left: -8px; }
.path-no { min-width: 24px; min-height: 24px; border-radius: 99px; background-color: @a_cb; font-size: 9.8pt; font-weight: 700; }
.disk-page label.path-no { color: @a_cbt; }
.disk-page label.path-word { color: @a_step; font-size: 9.75pt; font-weight: 700; }
.disk-card-locked { opacity: 0.55; }
.disk-page button label, .disk-page .disk-card-archive button label { color: inherit; }
.glass button.suggested-action label, .disk-page button.suggested-action label { color: @a_acc_fg; }
.disk-page button.destructive-action label { color: #ffffff; }
.disk-page button.restore-action label, .disk-page button.restore-action image { color: #111111; }
.disk-page .disk-card-archive button.help-btn > label { color: #333333; }
.alp .disk-page .disk-card-archive button.help-btn:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn) { background-color: #e4e4e1; }
.disk-chip { padding: 4px 9px; min-height: 18px; border-radius: 999px; font-weight: 600; font-size: 9.6pt; }
.disk-card-big .disk-chip { font-size: 10.6pt; }
.disk-page .chip-ok { background-color: @a_cg; }
.disk-page .chip-ok label { color: @a_cgt; }
.disk-page .disk-card-archive .chip-ok { background-color: #e6f6ec; }
.disk-page .disk-card-archive .chip-ok label { color: #0b5a2a; }
.disk-page .chip-plain { background-color: @a_surf2; }
.disk-page .chip-plain label { color: @a_sub; }
.disk-page .chip-warn { background-color: @a_ca; }
.disk-page .chip-warn label { color: @a_cat; }
.alp .disk-page button.restore-action.pill:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn) { background-color: #f5c211; color: #111111; }
.alp .disk-page button.restore-action.pill:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):hover { background-color: #f8d34a; }

/* Tiles (Home, lock screen): a dark card with a border in the tile's colour */
.glass { background-color: @a_tile; border-radius: 16px; border: 2px solid #3584e4; color: @a_txt; }
.glass label { color: @a_txt; }
.glass .caption-up, .glass .dim-label { color: @a_sub; }
.glass .warning { color: @a_cat; }
.glass .tile-name { font-size: 12.6pt; font-weight: 700; }
.glass .tile-line { font-size: 10.8pt; }
.glass .tile-line.small { font-size: 10.2pt; }
.glass box.pill-chip label { font-size: 8.85pt; }
.home-tiles > flowboxchild { padding: 0; }
.lock-facts .glass { background-color: @a_surf; }
.glass.edge-ok { border-color: #57e389; }
.glass.edge-files { border-color: #dc8add; }
.glass.edge-phones { border-color: #3584e4; }
.glass.edge-system { border-color: #62a0ea; }
.glass.edge-network { border-color: #33d1c9; }
.glass.edge-warn { border-color: #f5c211; }
/* "System information": small capitals over a thin line */
.sect { font-size: 9.6pt; letter-spacing: 1px; text-transform: uppercase; color: @a_mut; border-top: 1px solid @a_line; padding-top: 10px; }
/* The same line over a group of rows in Settings */
.settings-pane preferencespage > scrolledwindow > viewport > clamp > box { margin: 0 4px 12px 0; border-spacing: 16px; }
.alp .settings-pane .boxed-list > row { border: none; min-height: 58px; }
.alp .settings-pane .boxed-list > row.card-title { min-height: 72px; }
.alp .settings-pane .boxed-list > row.activatable:hover { background-color: @a_surf2; }
/* A card with a large first line (demo: About): one surface, lines between */
.alp .title-card .boxed-list { background-color: @a_surf; border: 1px solid @a_line; border-radius: 16px; padding: 0 17px; }
.alp .title-card .boxed-list > row { background: none; border: none; border-top: 1px solid @a_line; border-radius: 0; margin: 0; }
.alp .title-card .boxed-list > row:first-child { border-top: none; }
.alp .title-card .boxed-list > row > box.header { margin-left: 0; margin-right: 0; padding-left: 0; padding-right: 0; }
.title-card .boxed-list > row.card-title label.title { font-size: 14pt; font-weight: 700; }
.title-card .boxed-list > row.card-title label.subtitle { font-size: 10.8pt; }
/* Backup Disk: everything about the disk on one card */
.one-card { background-color: @a_surf; border-radius: 12px; padding: 12px 14px; }
.alp .one-card .boxed-list > row { background: none; border: none; min-height: 0; margin: 0; }
.one-card .boxed-list > row > box.header { margin: 0; padding: 0; min-height: 40px; }
.one-card progressbar trough, .one-card progressbar progress { min-height: 10px; border-radius: 5px; }
.alp .one-card progressbar:not(.warn):not(.bad) progress { background-color: #57e389; }
.one-card .spark-card { background: none; }
.alp .one-card button.pill { padding: 5px 16px; font-size: 11pt; }
.fact-table label { font-size: 10.8pt; }
.alp row button.restart:not(.flat):not(.suggested-action):not(.destructive-action):not(.help-btn) { background-color: #c35004; color: #ffffff; }
.alp row button.restart:not(.flat):not(.suggested-action):not(.destructive-action):not(.help-btn):hover { background-color: #d55f12; }
.alp button.restart label { color: #ffffff; }
.settings-pane preferencesgroup > box > box.header { border-top: 1px solid @a_line; padding-top: 10px; margin-bottom: 2px; }
.settings-pane preferencesgroup > box > box.header .heading { font-size: 9.6pt; font-weight: 400; letter-spacing: 1px; text-transform: uppercase; color: @a_mut; }
/* A small coloured label at the end of a row (About: Not encrypted) and on a tile */
label.pill-chip, box.pill-chip, .glass label.home-chip { border-radius: 999px; padding: 2px 10px; font-size: 9.8pt; font-weight: 600;
  background-color: @a_surf2; color: @a_sub; }
label.pill-chip.tone-ok, box.pill-chip.tone-ok, .glass label.home-chip.tone-ok { background-color: @a_cg; color: @a_cgt; }
label.pill-chip.tone-blue, box.pill-chip.tone-blue, .glass label.home-chip.tone-blue { background-color: @a_cb; color: @a_cbt; }
label.pill-chip.tone-warn, box.pill-chip.tone-warn, .glass label.home-chip.tone-warn { background-color: @a_ca; color: @a_cat; }
label.pill-chip.tone-bad, box.pill-chip.tone-bad, .glass label.home-chip.tone-bad { background-color: @a_cr; color: @a_crt; }
label.pill-chip.tone-lime, box.pill-chip.tone-lime, .glass label.home-chip.tone-lime { background-color: #bbdb4d; color: #233300; }
box.pill-chip.archive-chip { background-color: #2165bf; color: #ffffff; }
box.pill-chip label, .glass box.pill-chip label { color: inherit; }
/* Home tiles are buttons (0.2.87): no frame of their own, the tile
   brightens on hover, a ring on keyboard focus */
.alp button.tile-btn { background: none; border: none; box-shadow: none; padding: 0;
  border-radius: 16px; min-height: 0; font-weight: normal; outline-offset: 3px; }
.alp button.tile-btn:hover .glass { background-color: @a_surf2; }
.alp button.tile-btn:active .glass { background-color: @a_surf2; }
.alp button.tile-btn:focus-visible { outline: 3px solid #62a0ea; }
.alp button.tile-btn:disabled { opacity: 1; filter: none; }
.alp button.tile-btn:disabled .glass { background-color: @a_tile; }
/* The status card of Home */
/* Every window of Home looks like the status window (owner 2026-12-24).
   What needs a look keeps its yellow edge. */
.home-scroll .glass { border-radius: 16px; background-color: alpha(@a_surf, 0.58);
  border: 1px solid alpha(@a_txt, 0.16); box-shadow: 0 6px 22px rgba(0,0,0,0.33); }
.home-scroll .glass.edge-warn { border-color: #f5c211; }
.home-scroll button.tile-btn:hover .glass, .home-scroll button.tile-btn:active .glass { background-color: alpha(@a_surf2, 0.8); }

/* The bar of a centred page stands in its margin (`scroll`). */
scrolledwindow.centred > scrollbar.vertical { margin-left: -20px; }
/* Notes: a soft colour with a stripe in front */
.note { border-radius: 10px; padding: 9px 12px; background-color: @a_hb; color: @a_txt;
  border-left: 4px solid #3584e4; }
.note.warn { background-color: @a_ca; border-left: 4px solid #f5c211; color: @a_cat; }
.note.bad { background-color: @a_cr; border-left: 4px solid #d4202c; color: @a_crt; }

/* Buttons: round corners; one blue main button; grey others */
.alp button { min-height: 30px; padding-top: 5px; padding-bottom: 5px; border-radius: 10px; font-weight: 600; }
.alp button.pill { border-radius: 10px; padding: 9px 24px; min-height: 30px; }
.alp button:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) {
  background-color: @a_surf2; color: @a_txt; border: none; box-shadow: none; }
.alp button:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):hover { background-color: @a_hov; }
.alp row button:not(.flat):not(.suggested-action):not(.destructive-action) { background-color: @a_surf2; color: @a_txt; }
.alp row button:not(.flat):not(.suggested-action):not(.destructive-action):hover { background-color: @a_hov; }
.alp button.suggested-action, .alp row button.suggested-action { background-color: @a_acc; color: @a_acc_fg; box-shadow: none; font-weight: 600; }
/* The one chosen of a row of buttons (demo: the same blue as a main button). */
.alp button.pill:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):checked { background-color: @a_acc; }
.alp button.pill:not(.flat):checked label, .alp button.pill:not(.flat):checked image { color: @a_acc_fg; }
.alp button.suggested-action:hover, .alp row button.suggested-action:hover { background-color: #4a93ec; }
/* A coloured button has white words, on whatever bar, card or page it is. */
.alp button.suggested-action.suggested-action label, .alp button.suggested-action.suggested-action image { color: @a_acc_fg; }
.alp button.destructive-action.destructive-action label, .alp button.destructive-action.destructive-action image { color: #ffffff; }
.alp button.suggested-action.suggested-action:disabled label, .alp button.suggested-action.suggested-action:disabled image { color: @a_dis_fg; }
/* No arrow while there is nowhere to go (demo). */
.alp button.suggested-action:disabled .goes-on image { -gtk-icon-size: 1px; opacity: 0; margin: 0 -3px; }
.alp button.destructive-action.destructive-action:disabled label, .alp button.destructive-action.destructive-action:disabled image { color: alpha(#ffffff, 0.75); }
/* The demo fades the whole button, and only once (libadwaita fades it too). */
.alp button.suggested-action:disabled { background-color: @a_dis; color: @a_dis_fg; opacity: 1; filter: none; }
.alp button.destructive-action, .alp row button.destructive-action { background-color: #c01c28; color: #ffffff; }
.alp button.destructive-action:hover, .alp row button.destructive-action:hover { background-color: #d22a37; }
.alp button.destructive-action:disabled { background-color: alpha(#c01c28, 0.42); color: alpha(#ffffff, 0.75); opacity: 1; filter: none; }
.alp button.flat { color: @a_cbt; }
.alp .topbar button.flat { color: @a_txt; }
/* A quiet link ("Set up later", "Later"): plain weight, no frame */
.alp button.quiet-link { font-weight: normal; min-height: 0; padding: 2px 10px; }
.alp button.quiet-link:hover { text-decoration: underline; background: none; }
.alp .caption { font-size: 10.5pt; }
/* A live tick list under a password field */
.alp .tick .success { color: @a_cgt; }
/* Quiet row actions that remove something: grey text, red on hover */
.alp row button.quiet-remove { color: @a_sub; font-weight: normal; background: none; }
.alp row button.quiet-remove:hover { color: @a_crt; background-color: @a_cr; }
.alp button.glass-btn { background-color: @a_surf2; color: @a_txt; border: none; box-shadow: none; }
.alp button.glass-btn:hover { background-color: @a_hov; }

.alp row button:not(.help-btn):not(.swatch):not(.flat) { min-height: 24px; padding: 5px 12px; font-size: 10.2pt; }

/* Fields */
.alp entry, .alp passwordentry { min-height: 42px; font-size: 12pt; background-color: @a_inp;
  color: @a_txt; border-radius: 10px; border: 1px solid @a_line; box-shadow: none; }
.alp dropdown > button, .alp row dropdown > button { background-color: @a_inp; border: 1px solid @a_line; }
/* A choice at the end of a row: the same box as a field (demo: select) */
.alp row.combo > box.header > box.suffixes, .select-look { background-color: @a_inp; border: 1px solid @a_line; border-radius: 8px; padding: 5px 10px; min-width: 148px; min-height: 26px; }
.select-look label { color: @a_txt; }
.field-label { font-size: 10.5pt; color: @a_sub; }
/* A row built by hand looks like a libadwaita row */
.row-title { font-size: 12pt; font-weight: 600; }
.row-sub { font-size: 10.5pt; color: @a_sub; }

/* Keyboard focus */
.alp *:focus:focus-visible { outline: 3px solid #62a0ea; outline-offset: 2px; }
.alp text:focus:focus-visible { outline: none; }
/* A page that only scrolls has nothing to press in it: no ring round it all. */
.alp scrolledwindow:focus:focus-visible, .alp viewport:focus:focus-visible { outline: none; }
.alp entry:focus-within, .alp passwordentry:focus-within { outline: 2px solid #62a0ea; outline-offset: 1px; }

/* Progress */
.alp progressbar trough { min-height: 8px; border-radius: 4px; background-color: @a_surf2; }
.alp progressbar progress { min-height: 8px; border-radius: 4px; background-color: #3584e4; }
.alp progressbar text { color: @a_sub; }
.alp progressbar.warn progress { background-color: #f5c211; }
.alp progressbar.bad progress { background-color: #d4202c; }
/* Smart search (demo 0.45): blue while it goes on, grey while it stands, green when done */
.alp progressbar.scan-bar.stands progress { background-color: #9a9a9a; }
.alp progressbar.scan-bar.done progress { background-color: #2ec27e; }
.row-name { font-weight: 700; }
.row-line { font-size: 0.93em; }
.alp row.detail-row { min-height: 0; }
label.row-name.tone-bad { color: @a_crt; }
.alp levelbar trough { min-height: 8px; border-radius: 4px; background-color: @a_surf2; border: none; padding: 0; }
.alp levelbar block { min-height: 8px; border-radius: 4px; border: none; }
.alp levelbar block.filled { background-color: #57e389; }
.alp .edge-phones levelbar block.filled { background-color: #3584e4; }
.alp .edge-warn levelbar block.filled { background-color: #f5c211; }
.alp levelbar block.empty { background: none; }

/* Settings: the list of pages on the left */
.cat-side { background: transparent; border: none; }
.cat-side viewport, .cat-list { background: transparent; }
.cat-list { padding: 0; }
.alp .cat-list row { min-height: 34px; border-radius: 10px; padding: 0 10px; margin-bottom: 0; background: none; }
.cat-list row label { font-size: 11pt; }
.cat-list row:hover { background-color: @a_surf; }
.cat-list row:selected { background-color: @a_surf2; }
.cat-list row:selected label { color: @a_txt; }
.alp .cat-list .chip { border-radius: 0; padding: 0; background: none; }
/* Group headings in the Settings list (System, ALP-OS, Disks, Advanced) */
.alp .cat-list row.cat-head { min-height: 0; margin-bottom: 0; padding-top: 6px; }
.alp .cat-list row.cat-head:first-child { padding-top: 0; }
.cat-list row.cat-head:hover { background: none; }
.cat-list row.cat-head label { font-size: 8.7pt; font-weight: 700; letter-spacing: 0.7px; text-transform: uppercase; color: @a_mut; }

.alp button.help-btn:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn) {
  min-width: 24px; min-height: 24px; padding: 0; border-radius: 99px;
  background-color: @a_surf2; color: @a_txt; font-weight: 700; }
.alp button.help-btn:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):hover { background-color: @a_acc; color: @a_acc_fg; }
.advice { font-size: 10.5pt; font-weight: 600; }
.advice.tone-warn { color: @a_cat; }
.advice.tone-ok { color: @a_cgt; }

.alp popover.help-pop > contents { border-radius: 10px; background-color: @a_hb; color: @a_txt;
  border: 1px solid @a_line; padding: 6px; box-shadow: 0 8px 28px rgba(0,0,0,0.5); }
.alp popover.help-pop > arrow { background-color: @a_hb; border: none; }
.alp popover.help-pop label { color: @a_txt; font-weight: 400; }

/* Slide to confirm */
.alp scale trough { min-height: 10px; border-radius: 99px; background-color: @a_surf2; }
.alp scale highlight { border-radius: 99px; background-color: @a_acc; }
.alp scale slider { min-width: 30px; min-height: 30px; margin: -10px; background-color: #ffffff;
  border-radius: 99px; box-shadow: 0 1px 4px rgba(0,0,0,0.30); }

/* Disk kinds: a badge before the name; hard disks are recommended */
.kind-badge { font-size: 9.5pt; font-weight: 800; letter-spacing: 0.5px; border-radius: 7px;
  padding: 3px 8px; min-width: 34px; }
.kind-badge.kind-hdd { background-color: @a_cg; color: @a_cgt; }
.kind-badge.kind-ssd { background-color: @a_cb; color: @a_cbt; }
.kind-badge.kind-usb, .kind-badge.kind-card { background-color: @h_pu; color: @a_vio; }

/* Steps of the first start: the demo's bars, one per step */
.step-dot { min-width: 22px; min-height: 6px; border-radius: 3px; background-color: @a_surf2; }
.step-dot.done { background-color: #3584e4; }
.step-dot.now { background-color: @a_txt; }
/* A done step that can be opened again: a larger hit area round the bar */
.alp .step-btn { padding: 8px; margin: -8px; min-width: 0; min-height: 0; background: none; border-radius: 99px; }
.alp .step-btn:hover, .alp .step-btn:focus-visible { background-color: alpha(#3584e4, 0.2); }
.step-btn:hover .step-dot.done, .step-btn:focus-visible .step-dot.done { background-color: #62a0ea; }

/* The recovery words: one card per word, its number on a blue disc */
.paper { background: none; color: @a_txt; border: none; padding: 0; }
.word-cell { background-color: @a_surf; border-radius: 10px; padding: 9px 12px; }
box.pill-chip.words-keep { margin-top: 4px; }
box.pill-chip.words-keep label { font-size: 11.4pt; }
.panel label.home-more { font-size: 12pt; margin-top: -19px; }
.paper .word-n { background-color: #3584e4; color: #ffffff; font-size: 9.6pt; font-weight: 700; border-radius: 99px;
  min-width: 24px; min-height: 24px; }
.paper .word { font-size: 12pt; font-weight: 600; color: @a_txt; }
.paper entry.word-entry { font-size: 12pt; font-weight: 600; min-height: 34px; }
.paper entry.word-entry.error { color: @a_crt; border-color: #d4202c; }
.paper.qr { background-color: #ffffff; color: #111111; padding: 10px; border-radius: 12px; }
.paper .code-big { font-size: 32pt; letter-spacing: 4px; }
.step-num { background-color: #3584e4; color: #ffffff; border-radius: 999px; min-width: 26px; min-height: 26px; padding: 2px; }
.word-n-chip { background-color: @a_surf2; border-radius: 10px; padding: 6px 12px; font-weight: 700; }

/* Lock screen */
.clock-big { font-size: 53pt; font-weight: 300; color: @a_txt; letter-spacing: -0.5px; }
.lock-status { font-size: 18pt; }
.lock-facts .title-3 { font-size: 12.6pt; font-weight: 700; }
.lock-facts label.tile-value { font-size: 10.8pt; font-weight: 700; color: @a_sub; }
.activity { padding: 14px 16px; }
.activity .chip-small { padding: 5px; border-radius: 7px; }
.activity .meter-title { font-weight: 600; }
.activity .meter-value { font-size: 10.5pt; font-feature-settings: "tnum"; color: @a_sub; }
.meter-graph { background-color: rgba(0,0,0,0.12); border-radius: 8px; }
.login-bar { background-color: @a_surf; border: none; border-radius: 40px; padding: 8px 10px; }
.login-bar .avatar { padding: 9px; color: @a_txt; }
.login-bar .login-name { font-size: 12pt; margin-right: 6px; }
.date-line { font-size: 12pt; color: @a_sub; }
.avatar { border-radius: 999px; padding: 24px; background-color: alpha(@a_txt, 0.13); color: @i_blue; border: none; }
.login-name { font-size: 18pt; font-weight: 700; color: @a_txt; }
.login-status { color: @a_sub; }
.alp passwordentry.login-field { min-height: 39px; }
.login-go { min-width: 38px; min-height: 40px; padding: 0; }

/* Lists: one card per row with a gap, as in the demo */
.alp preferencespage, .alp preferencespage > scrolledwindow, .alp preferencespage viewport { background: transparent; }
.alp .boxed-list { background: none; border: none; border-radius: 0; box-shadow: none; }
.alp .boxed-list > row { background-color: @a_surf; border: 1px solid @a_rule; border-radius: 12px; margin-bottom: 8px; min-height: 56px; }
.alp .boxed-list > row:last-child { margin-bottom: 0; }
.alp .boxed-list > row.activatable:hover { background-color: @a_surf2; }
.alp .boxed-list > row.expander { background-color: transparent; border: none; }
.alp .boxed-list > row.expander > box > list > row { background-color: @a_surf; border-radius: 12px; border: 1px solid @a_rule; }
.alp .boxed-list > row.expander:checked > box > list > row { border-radius: 0; }
.alp .boxed-list > row.expander:checked > box > list:first-child > row { border-radius: 12px 12px 0 0; }
.alp .boxed-list > row.expander:checked > box > revealer > list > row:last-child { border-radius: 0 0 12px 12px; }
.alp .boxed-list row label.title { font-weight: 600; }
.alp row { min-height: 56px; }
/* The list inside a choice row has rows of its own */
.alp row.combo row, .alp popover row { min-height: 0; }
.alp row.danger-row { background-color: @a_cr; }
.footer-bar { background-color: transparent; padding: 14px 0; border-top: 1px solid @a_line; }
.window-title { padding: 18px 24px 6px 24px; }

/* Time and language: one card with the time, the list opens under it */
.alp button.zone-card:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) {
  background-color: @a_surf; border: 1px solid @a_line; border-radius: 15px; padding: 14px 21px; font-weight: normal; }
.alp button.zone-card:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):hover,
.alp button.zone-card:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):checked { border-color: #62a0ea; }
.zone-time { color: @a_cbt; font-size: 22pt; font-weight: 700; font-feature-settings: "tnum"; }
.zone-off { border-radius: 8px; padding: 5px 11px; background-color: @a_cb; color: @a_cbt; font-weight: 600; }
.zone-menu { background-color: @a_surf; border: 1px solid @a_line; border-radius: 15px; padding: 5px; }
.zone-list { background: none; }
.alp .zone-list row { min-height: 40px; border-radius: 9px; }
.zone-list row:hover { background-color: @a_surf2; }
.zone-list row:selected { background-color: @a_sel; color: @a_cbt; }

/* How to set up: solid tiles in the way's own colour */
.alp button.way-best:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) {
  background-color: @a_surf; border: 2px solid @a_line; border-radius: 15px; padding: 14px 20px; min-height: 66px; font-weight: normal; }
.alp button.way-best:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):hover { background-color: @a_sel; border-color: #62a0ea; }
.way-best-name { font-size: 15pt; font-weight: 700; }
.way-best-icon { background-color: #2969bd; border-radius: 15px; padding: 12px; }
.way-best-d { font-size: 11.6pt; }
.way-lead { font-size: 12.75pt; color: @a_sub; }
.way-or { font-size: 10.5pt; color: @a_sub; }
.way-pic { padding: 7px; }
.way-down { font-size: 13.5pt; color: #ffffff; }
.way-down.way-restore { color: #06201f; }
.alp button.way-tile:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) {
  border-radius: 14px; padding: 13px 12px 9px 12px; min-height: 126px; color: #ffffff; font-weight: normal; border: 3px solid transparent; }
.alp button.way-tile.way-full:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: #2969bd; }
.alp button.way-tile.way-live:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: #187452; }
.alp button.way-tile.way-restore:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: #f4c84f; color: #06201f; }
.alp button.way-tile.way-internal:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: #ae4d1d; }
.alp button.way-tile.way-portable:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: #944a99; }
.alp button.way-tile.sel:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { outline: 2px solid #2969bd; outline-offset: 2px; }
.way-kind { font-size: 8.7pt; font-weight: 600; margin-bottom: 15px; }
.way-name { font-size: 12.75pt; font-weight: 700; min-height: 42px; margin-bottom: 6px; }
.way-sub { font-size: 10.5pt; }
.way-chosen { background-color: #ffffff; color: #202022; border-radius: 99px; padding: 3px 10px; font-size: 9.8pt; font-weight: 700; }
.alp button.help-btn.way-help:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn) { min-width: 25px; min-height: 25px; background: none; color: #ffffff; border: 1.5px solid rgba(255,255,255,0.55); }
.alp overlay > button.way-restore + button.help-btn.way-help:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn) { color: #06201f; border-color: rgba(6,32,31,0.55); }
.alp button.way-tile.way-live.sel:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { outline-color: #187452; }
.alp button.way-tile.way-restore.sel:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { outline-color: #f4c84f; }
.alp button.way-tile.way-internal.sel:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { outline-color: #ae4d1d; }
.alp button.way-tile.way-portable.sel:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { outline-color: #944a99; }
.alp button.way-tile.sel:focus-visible:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { border-color: @a_txt; }
.way-details { background-color: @a_surf; border: 2px solid #2969bd; border-radius: 14px; padding: 14px 16px; }
.way-details.way-live { border-color: #187452; }
.way-details.way-restore { border-color: #f4c84f; }
.way-details.way-internal { border-color: #ae4d1d; }
.way-details.way-portable { border-color: #944a99; }
.way-dot { padding: 6px; border-radius: 99px; background-color: alpha(#2969bd, 0.18); }
.way-live .way-dot { background-color: alpha(#187452, 0.18); }
.way-restore .way-dot { background-color: alpha(#f4c84f, 0.18); }
.way-internal .way-dot { background-color: alpha(#ae4d1d, 0.18); }
.way-portable .way-dot { background-color: alpha(#944a99, 0.18); }
.way-details .way-dot.tone-warn { background-color: @a_ca; }
.way-point { font-size: 11.25pt; }
.alp button.way-go:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { min-height: 26px; padding: 9px 20px; border-radius: 10px; font-size: 12pt; font-weight: 700; background-color: #2969bd; color: #ffffff; }
.alp .way-live button.way-go:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: #187452; }
.alp .way-restore button.way-go:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: #f4c84f; color: #06201f; }
.alp .way-internal button.way-go:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: #ae4d1d; }
.alp .way-portable button.way-go:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: #944a99; }
.way-more { background-color: @a_surf; border: 1px solid @a_line; border-radius: 14px; padding: 9px 16px; }
.way-more title { min-height: 30px; font-weight: 600; }
.way-more title > expander { -gtk-icon-source: -gtk-icontheme("go-next-symbolic"); -gtk-icon-size: 14px; min-width: 14px; min-height: 14px; margin-right: 8px; color: @a_sub; }
.way-more title > expander:checked { -gtk-icon-transform: rotate(90deg); }

/* Choices as two cards side by side (encrypt or not, one disk or two) */
.alp button.opt:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: @a_surf; border: 2px solid transparent; border-radius: 16px; padding: 18px 14px; font-weight: normal; }
.alp button.opt:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):hover { background-color: @a_surf2; }
.alp button.opt:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):checked { border-color: @a_acc; background-color: @a_sel; }
.alp row.pick-row { border: 1px solid @a_rule; }
.alp row.pick-row.sel { border-color: @a_acc; background-color: @a_sel; }
.alp button.sum-row:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: @a_surf; border: 1px solid @a_rule; border-radius: 12px; padding: 5px 14px; min-height: 40px; font-weight: normal; }
.alp button.sum-row:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):hover { background-color: @a_surf2; }
box.pill-chip.ready-big { padding: 5px 16px; }
box.pill-chip.ready-big label { font-size: 12pt; }
.panel .lead.hl { background-color: alpha(@a_txt, 0.15); border-radius: 8px; padding: 5px 14px; margin-top: -4px; margin-bottom: 0; }
.sum-row label.heading { font-size: 12pt; font-weight: 650; }
.sum-row label.sum-value { font-size: 10.6pt; color: @a_sub; }
.sum-row .pill-chip, .sum-row .pill-chip label { font-size: 9.25pt; }
.tick label { font-size: 11pt; }
.alp button.tab-btn.pill { min-height: 22px; padding: 6px 12px; font-size: 10.2pt; }

.alp .infobox button.help-btn:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn) { background-color: #3584e4; color: #ffffff; }
.infobox label.heading, .opt label.heading, .next-box label.heading { font-size: 12pt; }
.opt label.heading { font-size: 12.6pt; }
.opt label.dim-label { font-size: 10.6pt; }
.infobox { background-color: mix(@a_surf, @a_txt, 0.12); border-radius: 12px; padding: 8px 16px; }
.fact-row { background-color: @a_surf; border: 1px solid @a_rule; border-radius: 12px; padding: 12px 14px; }
.fact-row label.heading { font-size: 12pt; font-weight: 650; }
.fact-row label.row-line { font-size: 10.6pt; color: @a_sub; }
.next-dot { padding: 5px; border-radius: 99px; background-color: alpha(#62a0ea, 0.2); }
.next-box.open .next-dot { background-color: alpha(#bbdb4d, 0.22); }
/* The gap between a page's title and its line, as the demo has it. */
.panel .lead { margin-top: -5px; margin-bottom: 7px; }
/* With a "?" after it: the two stand on one line. */
.panel .lead-line { margin-top: -5px; margin-bottom: 7px; }
.panel .lead-line .lead { margin-top: 0; margin-bottom: 0; }
.alp button.big-btn.pill { min-height: 26px; padding: 11px 28px; font-size: 12.6pt; }
/* "What happens next": a card with a stripe in the choice's colour */
.next-box { background-color: @a_surf; border-radius: 14px; padding: 12px 18px; border-left: 6px solid #3584e4; }
.next-box.open { border-left-color: #bbdb4d; }

/* The steps of a long job */
.ms-dot { min-width: 28px; min-height: 28px; border-radius: 99px; border: 2px solid @a_line; }
.milestones > box { color: @a_mut; }
.milestones .cur { color: @a_txt; font-weight: 600; }
.milestones .done { color: @a_txt; }
.milestones .cur .ms-dot { border-color: alpha(#3584e4, 0.35); color: #3584e4; }
.milestones .done .ms-dot { border-color: #26a269; background-color: #208957; color: #ffffff; }
.alp progressbar.ms-bar trough, .alp progressbar.ms-bar progress { min-height: 12px; border-radius: 6px; }
.alp progressbar.ms-bar progress { background-color: #2ec27e; }
/* The round picture and the large words of the last pages */
.hero-badge.round { border-radius: 999px; }
label.title-1.welcome-big { font-size: 42pt; font-weight: 800; }

/* Slide to confirm (warning pages) */
.slide-track { border-radius: 99px; background-color: @a_surf2; border: none; min-width: 320px; }
.slide-fill { border-radius: 99px; background-color: alpha(#d4202c, 0.35); min-height: 56px; }
.slide-text { color: @a_sub; font-weight: 600; }
.hazard-inner .slide-track { background-color: #2b2b2b; }
.hazard-inner .slide-text { color: #dddddd; }
.slide-knob { min-width: 48px; min-height: 48px; border-radius: 99px; background-color: #d4202c;
  color: #ffffff; padding: 0; box-shadow: 0 1px 4px rgba(0,0,0,0.30); }
.slide-knob image { color: #ffffff; }
/* The ring is inside the knob: outside it, the edge of the bar cut it off. */
.alp .slide-knob:focus:focus-visible { outline: 3px solid #ffffff; outline-offset: -6px; }
.slide-track:disabled { opacity: 0.55; }
.slide-track.done { background-color: #d4202c; }
.slide-track.done .slide-text { color: #ffffff; }
.danger-box { border-radius: 12px; padding: 12px 14px; border: none; background-color: @a_surf; }
.danger-box.lose { background-color: @a_cr; }
.danger-box.keep { background-color: @a_cg; }
.msg-row.resolved label { color: @a_mut; }
.errdot { min-width: 9px; min-height: 9px; border-radius: 999px; border: 1.5px solid @a_top; }
.errdot.warn { background-color: #ff9f0a; }
.errdot.bad { background-color: #e01b24; }
.errdot.msg-tip { background-color: #0e7490; }
.errdot.msg-info { background-color: #3584e4; }
.errdot.msg-error { background-color: #e01b24; }
.errdot.msg-approve { background-color: #f5c211; }
.errdot.msg-change { background-color: #ffa348; }
.msg-dot { min-width: 10px; min-height: 10px; border-radius: 999px; background-color: @a_mut; }
.msg-dot.warn { background-color: #ff9f0a; }
.msg-dot.bad { background-color: #e01b24; }
.msg-dot.info { background-color: #3584e4; }
.msg-tip { color: @a_tea; }
.msg-info { color: @a_cbt; }
.msg-error { color: @a_crt; }
.msg-approve { color: @a_cat; }
.msg-change { color: @a_cat; }
.msg-chip { border-radius: 999px; padding: 2px 10px 2px 6px; background-color: @a_surf2; color: @a_txt; }
.msg-chip .msg-chip-dot { min-width: 10px; min-height: 10px; border-radius: 999px; }
.msg-chip.msg-tip .msg-chip-dot { background-color: #33d1c9; }
.msg-chip.msg-info .msg-chip-dot { background-color: #3584e4; }
.msg-chip.msg-error .msg-chip-dot { background-color: #e01b24; }
.msg-chip.msg-approve .msg-chip-dot { background-color: #f5c211; }
.msg-chip.msg-change .msg-chip-dot { background-color: #ffa348; }
.need-row { border-radius: 12px; padding: 10px 12px; background-color: @a_ca; border: none; }
.need-row label { color: @a_cat; }
/* What Home asks of the person: one quiet card */
.reminders { border-radius: 12px; padding: 0; background-color: @a_surf; }
.alp .reminders.boxed-list { border-radius: 12px; background-color: @a_surf; }
.open-banner { padding: 8px 14px; color: @a_txt; }
.open-banner image { color: @i_lime; }

/* The photo frame */
.saver { background-color: #000000; }
.saver-clock { color: #ffffff; font-size: 44pt; font-weight: 300; text-shadow: 0 2px 12px rgba(0,0,0,0.5); }
.saver-note { color: rgba(255,255,255,0.85); font-size: 13pt; text-shadow: 0 1px 6px rgba(0,0,0,0.5); }

/* The terminal window over the screen (ADR 0047) */
.term-window { background-color: #1e1e22; border-radius: 14px; border: 1px solid rgba(0,0,0,0.35); box-shadow: 0 10px 40px rgba(0,0,0,0.45); }
.term-window.term-admin { border: 2px solid #d35b0c; }
.term-head { padding: 6px 8px 6px 16px; background-color: #2c2c32; border-radius: 14px 14px 0 0; }
.term-head label { color: #f2f2f5; font-weight: 600; }
.term-head button { color: #f2f2f5; min-height: 32px; }
.term-body { padding: 6px; }

/* Files (demo 0.28): the side list, its Secret folder, the tool row.
   All of them are also "flat", which leaves out the grey of other buttons. */
.alp button.files-side { min-height: 19px; padding: 7px 10px; font-size: 11pt; border-radius: 8px;
  color: @a_txt; font-weight: 400; }
.alp button.files-side:hover { background-color: @a_surf2; }
.alp button.files-side.on { background-color: @a_surf2; }
.alp button.files-side.on > box > label:not(.files-pill) { font-weight: 700; }
.files-pill { font-size: 0.72em; font-weight: 700; color: #ffffff; background-color: #3584e4; border-radius: 8px; padding: 1px 7px; }
.alp button.files-side-title { font-size: 9pt; font-weight: 700; color: @a_sub; min-height: 15px; margin-top: 10px; letter-spacing: 0.7px; }
.files-side-head { font-size: 8.3pt; font-weight: 700; letter-spacing: 0.9px; color: @a_mut; }
/* The Secret folder's own colour, used nowhere else (ADR 0037): neon purple
   with black diagonal stripes. No words stand on the stripes. */
.alp button.files-secret, .alp button.files-secret:hover { padding: 2px;
  background-image: repeating-linear-gradient(45deg, #111111 0px, #111111 6px, #9d4edd 6px, #9d4edd 12px); }
.files-secret > box { background-color: #1b0f26; border-radius: 6px; padding: 5px 8px; }
.files-thumb { border-radius: 8px; }
/* Demo 0.29: Settings > Advanced in roomy cards. */
.alp preferencespage.adv-page preferencesgroup { margin-bottom: 10px; }
.alp preferencesgroup.advg > box { background-color: @a_surf; border-radius: 16px; }
.alp .settings-pane preferencesgroup.advg > box > box.header, .alp preferencesgroup.advg > box > box:first-child { padding: 14px 22px; border-top: none; border-bottom: 1px solid @a_rule; margin-bottom: 0; }
.alp preferencesgroup.advg > box > box:first-child label.title { font-size: 0.82em; font-weight: 700; letter-spacing: 1px; }
.alp preferencesgroup.advg .advh-sign { margin-right: 10px; }
.alp preferencesgroup.advg > box > box:last-child > button { margin: 0 16px 14px 0; }
.alp preferencesgroup.advg .boxed-list { background-color: transparent; box-shadow: none; border-radius: 0 0 16px 16px; }
.alp preferencesgroup.advg .boxed-list > row { min-height: 84px; padding: 6px 10px; border-bottom: 1px solid alpha(@a_rule, 0.55); }
.alp preferencesgroup.advg .boxed-list > row:last-child { border-bottom: none; border-radius: 0 0 16px 16px; }
.alp preferencesgroup.advg button.adv-act { min-width: 190px; min-height: 40px; margin-left: 8px; font-weight: 700; }
/* Demo 0.29-0.32: bold row names, roomy icon squares, the yellow Reset. */
.alp preferencesgroup.advg .boxed-list > row label.title { font-weight: 700; font-size: 1.04em; }
.alp preferencesgroup.advg .boxed-list > row .chip { padding: 9px; border-radius: 12px; margin-right: 6px; }
.alp preferencesgroup.advg row button.adv-warn.adv-act:not(.flat):not(.suggested-action):not(.destructive-action) { background-color: #f5c211; background-image: none; color: #241f00; box-shadow: none; }
.alp preferencesgroup.advg row button.adv-warn.adv-act:not(.flat):not(.suggested-action):not(.destructive-action):hover { background-color: #f8d43a; }
.alp preferencesgroup.advg row button.adv-warn.adv-act label, .alp preferencesgroup.advg row button.adv-warn.adv-act image { color: #241f00; }
.alp preferencesgroup.advg.danger > box { box-shadow: inset 0 0 0 1.5px alpha(#d4202c, 0.55); }
.alp .settings-pane preferencesgroup.advg.danger > box > box.header, .alp preferencesgroup.advg.danger > box > box:first-child { border-bottom-color: alpha(#d4202c, 0.4); }
.alp preferencesgroup.advg > box > box:first-child label { color: @a_txt; opacity: 1; }
.alp preferencesgroup.advg.danger > box > box:first-child label { color: @a_crt; }
.files-secret:hover > box, .files-secret.on > box { background-color: #3a1f52; }
.files-secret label { color: #e0aaff; }
.secret-tape { min-height: 12px; border-radius: 6px;
  background-image: repeating-linear-gradient(135deg, #b026ff 0px, #b026ff 14px, #0b0b0d 14px, #0b0b0d 28px); }
.secret-band { border: 2px solid #b026ff; border-radius: 12px; padding: 10px; }
.alp button.files-tool { min-height: 22px; padding: 6px 12px; font-size: 10.2pt; border-radius: 10px; background-color: @a_surf2; color: @a_txt; }
.alp button.files-tool.files-pill { min-height: 16px; padding: 3px 11px; font-size: 8.8pt; border-radius: 999px; }
.alp button.files-tool:hover { background-color: @a_hov; }
.alp button.files-tool:checked { background-color: @a_acc; color: @a_acc_fg; }
.alp .files-tools dropdown > button:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn), .alp row .files-tools dropdown > button:not(.help-btn):not(.swatch):not(.flat) { min-height: 22px; padding: 5px 10px; font-weight: 400; font-size: 10.6pt; border-radius: 8px;
  background-color: @a_inp; border: 1px solid @a_line; }
.alp .files-tools dropdown > button label { font-weight: 400; }
.alp .files-tools dropdown > button row { min-height: 0; padding: 0; }
.alp .files-tools entry { min-height: 34px; }
.alp button.files-crumb { min-height: 18px; padding: 2px 4px; border-radius: 5px; font-size: 11pt; font-weight: 400; color: @a_cbt; }
/* Files 0.36: the control panel, the crumbs' box, the preview pane and
   Columns (demo 0.35 fpanel, fcrumb, fpane, fcols) */
.files-panel { background-color: mix(@a_surf, white, 0.12); border: 1px solid alpha(@a_txt, 0.14); border-radius: 16px;
  padding: 10px 14px 8px 14px; box-shadow: 0 4px 16px alpha(black, 0.4); }
.alp .files-size scale { padding: 0 6px; min-height: 0; }
.alp .syslog-tools dropdown > button row { min-height: 0; padding: 0; }
.alp .syslog-tools dropdown > button { min-height: 24px; padding: 0 10px; font-size: 10.5pt; }
.syslog { background-color: @a_surf; border-radius: 12px; }
.alp .syslog > row { min-height: 0; padding: 1px 14px; }
.syslog-line { font-family: monospace; font-size: 11.5pt; }
.syslog-line.bad { color: @a_crt; font-weight: 600; }
.syslog-title { font-size: 13pt; font-weight: 700; padding-top: 10px; }
.files-crumbs { background-color: @a_surf; border: 1px solid alpha(@a_txt, 0.14); border-radius: 12px; padding: 3px 10px; }
.files-pane-box { background-color: @a_surf; border-radius: 12px; }
.files-pane-box.in-cols { border-radius: 0; background-color: @a_surf2; }
.files-pane { padding: 12px; }
.files-pane-pic { border-radius: 8px; }
.alp .files-pane-title { font-weight: 700; font-size: 11pt; }
.alp .files-pane-sub { color: @a_sub; font-size: 9.6pt; margin-bottom: 4px; }
.alp .files-sec { font-size: 8pt; letter-spacing: 1px; font-weight: 700; color: @a_sub; margin-top: 10px; margin-bottom: 4px; }
.alp .files-key { color: @a_sub; }
.files-pane label { font-size: 9.6pt; }
.alp .files-none { color: @a_sub; font-style: italic; }
.alp button.files-play, .alp button.files-play:hover { min-width: 56px; min-height: 56px; padding: 0; border-radius: 999px;
  background: alpha(black, 0.65); color: #ffffff; font-size: 18pt; }
.files-cols { border: 1px solid @a_line; border-radius: 10px; background-color: @a_surf; }
.files-col-box { border-right: 1px solid @a_line; }
.files-col { background: transparent; padding: 4px; }
.alp .files-col > row { min-height: 0; padding: 5px 8px; border-radius: 7px; }
.alp .files-col > row:hover { background-color: @a_surf2; }
.alp .files-col > row:selected { background-color: #3584e4; color: #ffffff; }
.alp .files-col.up > row:selected { background-color: alpha(#3584e4, 0.35); color: @a_txt; }
/* The column the arrow keys are in, as in the Finder. */
.alp .files-col.up:focus-within > row:selected, .alp .files-col.up:focus-within > row:selected .files-ch { background-color: #3584e4; color: #ffffff; }
.alp .files-keys:focus:focus-visible { outline: none; box-shadow: none; }
.files-col .files-th { border-radius: 4px; box-shadow: none; background-color: @a_surf2; }
.alp .files-ch { color: @a_sub; }
.alp .files-col > row:selected .files-ch { color: #ffffff; }
/* Files 0.37: Show info, Edit list, the floating preview */
.alp button.files-tool.on { background-color: @a_acc; color: @a_acc_fg; }
.alp button.files-edit { font-size: 9.6pt; padding: 5px 12px; }
.alp button.files-off { opacity: 0.5; }
/* Files 0.40: Icons, List, Columns in one box */
.files-seg { background-color: alpha(black, 0.25); border-radius: 9px; padding: 2px; }
.alp .files-seg button.files-tool { min-height: 22px; padding: 3px 12px; border-radius: 7px; background-color: transparent; }
.alp .files-seg button.files-tool:checked { background-color: #3584e4; color: #ffffff; }
/* Files 0.38: the recycle bin */
.files-bin-head { background-color: @a_surf; border-radius: 10px; padding: 12px 14px; }
.alp .files-bin-title { font-weight: 700; font-size: 11pt; }
.alp .files-bin-sub { font-size: 9.6pt; }
.files-bin-row { background-color: @a_surf; border-radius: 8px; padding: 8px 12px; }
.files-bin-thumb { background-color: @a_surf2; border-radius: 5px; }
.alp .files-bin-meta { font-size: 9.6pt; min-width: 150px; }
.alp .files-bin-left { font-size: 9.6pt; min-width: 90px; }
.alp .files-bin-left.files-bin-low { color: #ffb454; opacity: 1; }
.alp .files-bin-n { font-size: 9pt; }
.alp button.files-bin-empty { background-color: #c01c28; color: #ffffff; font-size: 9.6pt; padding: 5px 12px; }
.alp button.files-side checkbutton { min-height: 0; padding: 0; }
.alp .ql button.ql-info-btn.on:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: #3584e4; }
.alp .ql button.ql-side-close:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { min-width: 26px; min-height: 26px; padding: 0; border-radius: 999px; background-color: alpha(white, 0.12); color: #ffffff; font-size: 13pt; font-weight: 400; }
/* The small moving graphs (demo 0.28 spark) */
.spark-card { padding: 12px 14px; border-radius: 12px; background-color: @a_surf; }
.spark-blue { color: @i_blue; }
.spark-teal { color: @i_tea; }
.spark-green { color: @i_ok; }
.spark-orange { color: @i_or; }
.files-grid, .files-list { background: transparent; }
.files-grid > child { background-color: transparent; border-radius: 12px; padding: 8px 8px 10px; margin: 0 6px 6px 0; }
.files-grid > child:hover { background-color: @a_surf; }
/* Demo 0.29: Finder-like choice and the large preview. */
.files-th { background-color: @a_surf; border-radius: 8px; box-shadow: 0 0 0 1px alpha(black, 0.16), 0 2px 6px alpha(black, 0.14); }
.files-list .files-th { border-radius: 5px; box-shadow: none; background-color: @a_surf2; }
.files-grid > child:selected { background-color: @a_surf2; }
.files-grid > child:selected .files-th { box-shadow: 0 0 0 3px #3584e4; }
.files-grid > child:selected label { background-color: #3584e4; color: #ffffff; border-radius: 6px; padding: 1px 8px; }
/* Photos chosen to be moved or tagged (demo 0.42). */
.files-marked { background-color: alpha(#3584e4, 0.28); border-radius: 8px; box-shadow: 0 0 0 5px alpha(#3584e4, 0.28); outline: 2px solid #3584e4; outline-offset: 4px; }
.files-list .files-marked, .files-col .files-marked { border-radius: 6px; box-shadow: 0 0 0 3px alpha(#3584e4, 0.28); outline: none; }
.files-grid.marking > child:selected { background-color: transparent; }
.files-grid.marking > child:selected .files-th { box-shadow: 0 0 0 1px alpha(black, 0.16); }
.files-grid.marking > child:selected label { background-color: transparent; color: inherit; }
.alp .files-list.marking > row:selected, .files-col.marking > row:selected { background-color: @a_surf2; color: @a_txt; }
.alp .files-list.marking > row:selected .dim-label { color: @a_sub; }
.alp checkbutton.files-ck { min-height: 0; min-width: 0; padding: 0; }
.alp checkbutton.files-ck check { min-width: 18px; min-height: 18px; border-radius: 999px; border: 2px solid @a_mut; background-color: transparent; box-shadow: none; }
.alp checkbutton.files-ck.over { margin: 6px; }
.alp checkbutton.files-ck.over check { border-color: #ffffff; background-color: rgba(0,0,0,0.5); color: #ffffff; }
.alp checkbutton.files-ck check:checked, .alp checkbutton.files-ck.over check:checked { background-color: #3584e4; border-color: #ffffff; color: #ffffff; }
.alp checkbutton.files-ck:focus-visible check { outline: 2px solid #62a0ea; outline-offset: 2px; }
.files-tag, .files-grid > child label.files-tag, .files-grid.marking > child:selected label.files-tag { font-size: 8.6pt; background-color: @h_pu; color: @a_txt; border-radius: 999px; padding: 1px 8px; }
.files-info { background-color: @a_hb; border-radius: 10px; padding: 10px 14px; }
.files-info.warn { background-color: @h_or; border: 1px solid @i_or; }
.files-info label { font-size: 10.4pt; }
.files-act-count, .files-opt-name { font-weight: 700; }
.files-act { background-color: @a_top; border-radius: 10px; padding: 7px 12px; }
.alp .files-act button.files-act-go { min-height: 26px; padding: 4px 14px; font-size: 10.6pt; }
.alp button.files-undo label { color: @a_cbt; }
.alp button.files-opt { padding: 10px 14px; border-radius: 10px; background-color: @a_surf2; border: 2px solid transparent; }
.alp button.files-opt label, .alp button.files-chip label { color: @a_txt; }
.alp button.files-opt:checked, .alp button.files-chip:checked { border-color: #3584e4; background-color: alpha(#3584e4, 0.28); color: @a_txt; }
.alp button.files-chip { min-height: 22px; padding: 5px 14px; border-radius: 999px; background-color: @a_surf2; border: 2px solid transparent; font-weight: 400; }
.files-grid > child:focus-visible .files-th { box-shadow: 0 0 0 3px #62a0ea; }
.alp .files-list > row:selected { background-color: #3584e4; color: #ffffff; }
.alp .files-list > row:selected .dim-label { color: alpha(white, 0.85); opacity: 1; }
.files-status { font-size: 0.9em; }
.ql { background-color: #1e1f22; color: #ffffff; }
.ql-bar, .ql-foot { background-color: #2a2b2f; padding: 10px 14px; }
.ql-close, .alp button.ql-close:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn), .alp button.ql-close:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):hover { min-width: 30px; min-height: 30px; padding: 0; border-radius: 999px; background: #ff5f57; color: #4a0b08; font-size: 17pt; font-weight: 700; }
.ql-title { font-weight: 700; color: #ffffff; }
.ql-count { color: #b9bcc4; font-size: 0.9em; }
.ql-stage { padding: 18px 70px; }
.ql-picture { border-radius: 8px; }
.ql-text { color: #e6e6e6; padding: 8px; }
.ql-nav, .alp button.ql-nav:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { min-width: 46px; min-height: 46px; padding: 0; margin: 0 14px; border-radius: 999px; background: alpha(white, 0.15); color: #ffffff; font-size: 20pt; }
.ql-nav:hover, .alp button.ql-nav:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):hover { background: alpha(white, 0.25); }
.ql-nav:disabled { opacity: 0.25; }
.ql-info { color: #d6d8de; }
.ql-side { background-color: #26272b; border-left: 1px solid alpha(white, 0.08); padding: 12px 16px; }
.ql-side label { color: #ffffff; font-size: 0.92em; }
.alp .ql-side .files-key, .alp .ql-side .files-none { color: #9da0aa; }
.alp .ql-side .files-sec { color: #b9bcc4; }
.alp .ql button.ql-info-btn:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { min-height: 0; padding: 5px 12px; border-radius: 8px; background-color: alpha(white, 0.12); color: #ffffff; font-weight: 400; }
.alp .ql button.ql-info-btn:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):hover { background-color: alpha(white, 0.22); }
.ql-hint { color: #8d909a; font-size: 0.85em; }
.alp .ql .ql-more > button:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { min-width: 30px; min-height: 30px; padding: 0; border-radius: 8px; background-color: alpha(white, 0.12); color: #ffffff; }
.alp .ql .ql-more > button:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):hover { background-color: alpha(white, 0.22); }
.ql.full, .ql.full .ql-stage { background-color: #000000; }
.ql.full .ql-stage { padding: 0; }
.ql.full .ql-picture { border-radius: 0; }
.ql.full .ql-text { padding: 90px 80px 24px 80px; }
.ql.full .ql-bar { background-color: alpha(#1e1f22, 0.78); }
.ql.full .ql-hint { color: #ffffff; background-color: alpha(#1e1f22, 0.78); padding: 0 14px 8px 14px; }
.ql.full .ql-nav, .ql.full box { transition: opacity 200ms; }
.ql.full .calm { opacity: 0; }
.ql .files-tool { color: #ffffff; }
.alp .ql button.ql-act:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) { background-color: alpha(white, 0.14); color: #ffffff; }
.alp .ql button.ql-act:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):hover { background-color: alpha(white, 0.24); }
.files-grid > child label { font-size: 10.2pt; }
/* The Disk manager (demo: .mgr) */
.disk-list { background: none; }
.alp .disk-list > row { background-color: @a_surf; border: 2px solid transparent; border-radius: 12px; padding: 10px 12px; margin-bottom: 6px; min-height: 36px; }
.alp .disk-list > row:hover { background-color: @a_surf2; }
.alp .disk-list > row:selected { background-color: @a_sel; border-color: #3584e4; color: @a_txt; }
.disk-name { font-size: 12pt; font-weight: 700; }
.disk-small { font-size: 10.2pt; color: @a_sub; }
.disk-sub { font-size: 12pt; color: @a_sub; }
.disk-pane-card { background-color: @a_surf; border-radius: 14px; }
.disk-pane { padding: 16px; }
.disk-used { background-color: @a_cb; border-radius: 12px; padding: 6px 12px; }
.disk-used label { color: @a_cbt; font-size: 10.2pt; font-weight: 600; }
.disk-bar { border-radius: 8px; font-size: 9pt; font-weight: 700; }
.disk-bar label { font-size: 9pt; font-weight: 700; color: #000000; }
.disk-bar .on-57e389 { background-color: #57e389; }
.disk-bar .on-62a0ea { background-color: #62a0ea; }
.disk-bar .on-c061cb { background-color: #c061cb; }
.disk-bar .on-8ff0b3 { background-color: #8ff0b3; }
.disk-bar .on-f5c211 { background-color: #f5c211; }
.disk-bar .on-555555 { background-color: #555555; color: #ffffff; }
.disk-table { padding: 6px 14px 12px 14px; }
.disk-key, .disk-value { font-size: 10.8pt; }
.disk-key { color: @a_sub; }
/* Notifications and logs (demo: .notice25) */
.title-notes { font-size: 18.6pt; font-weight: 700; letter-spacing: -0.6px; }
.alp entry.notes-search { background-color: @a_surf; border-radius: 11px; min-height: 39px; padding: 0 14px; }
.alp button.small-btn:not(.flat):not(.destructive-action):not(.glass-btn):not(.tile-btn) { min-height: 22px; padding: 6px 12px; font-size: 10.2pt; border-radius: 10px; }
.count { font-size: 9pt; font-weight: 600; border-radius: 7px; min-width: 13px; padding: 1px 4px; background-color: rgba(128,128,128,0.15); }
button:checked .count { background-color: rgba(255,255,255,0.21); }
.notes-day { padding: 10px 4px; }
.notes-day label { font-size: 11.2pt; font-weight: 700; color: @a_sub; }
.notes-day label.count { font-size: 9.7pt; font-weight: 600; }
.notes-list { background-color: @a_surf; border: 1px solid @a_line; border-radius: 14px; padding: 0 16px; }
.alp .notes-list > row { background: none; padding: 11px 0; min-height: 38px; }
.alp .notes-list > row:not(:first-child) { border-top: 1px solid @a_line; }
.note-small { font-size: 10.55pt; color: @a_sub; }
/* A quiet line about the page (demo: .fnote) */
.files-note { background-color: @a_hb; border-radius: 10px; padding: 8px 12px; }
.alp .files-note label { font-size: 10.2pt; color: @a_sub; }
.alp .files-note.large label { font-size: 11.4pt; }
/* The card's folders in one card with the search over them (demo: .impl) */
.pack { background-color: @a_surf; border-radius: 12px; padding: 10px 12px; }
.alp .pack .boxed-list > row { background: none; border: none; border-radius: 8px; margin: 0; min-height: 46px; }
.alp .pack .boxed-list > row.activatable:hover { background-color: @a_surf2; }
.alp .pack .boxed-list > row > box.header { margin: 0 4px; padding: 0; min-height: 46px; }
.pack .boxed-list > row > box.header > box.title { margin: 0; padding: 0; }
.pack checkbutton check { min-width: 18px; min-height: 18px; }
.alp .pack entry { min-height: 34px; }
.alp .pack button.pill { min-height: 22px; padding: 6px 12px; font-size: 10.2pt; border-radius: 10px; }
.alp button.two-ways { min-height: 20px; padding: 14px; font-size: 10.2pt; border-radius: 10px; }
.hero-badge.grass { background-color: #a5e856; color: #184418; }
.alp .files-list > row { min-height: 0; padding: 7px 8px; }

/* Choosing single files (demo 0.28 picker24) */
.pick-grid { background: transparent; }
.pick-grid > child { border-radius: 14px; padding: 5px; background: none; }
.pick-cell { padding: 8px; border-radius: 12px; border: 2px solid transparent; background-color: @a_surf; }
.pick-grid > child:hover .pick-cell:not(.on) { border-color: @a_line; }
.pick-cell.on { border-color: @a_acc; background-color: mix(@a_surf, @a_acc, 0.13); }
.pick-picture { border-radius: 6px; background-color: @a_surf2; }
.pick-tick { min-width: 20px; min-height: 20px; border-radius: 999px; border: 1px solid #ffffff;
  background-color: rgba(24,25,29,0.47); color: #ffffff; margin: 5px; }
.pick-cell.on .pick-tick { background-color: #2165bf; }
.pick-tick image { color: #ffffff; }
.pick-play { min-width: 30px; min-height: 30px; border-radius: 999px; background-color: rgba(0,0,0,0.6); }
.pick-play image { color: #ffffff; }
.pick-side { border-radius: 16px; padding: 14px; background-color: @a_surf; }
.pick-side listview { background: transparent; }
.pick-side listview > row { border-radius: 10px; padding: 7px 6px; min-height: 0; }
.pick-side listview > row:hover { background-color: @a_surf2; }
.pick-frame { border: 1px solid @a_acc; border-radius: 4px; background-color: alpha(@a_acc, 0.15); }

/* The status window on Home (demo 0.36 .sbub): half-transparent, left */
.status-win { padding: 14px 12px 12px 12px; border-radius: 16px; font-size: 0.8em;
  background-color: alpha(@a_surf, 0.58); border: 1px solid alpha(@a_txt, 0.16);
  box-shadow: 0 6px 22px rgba(0,0,0,0.33); color: @a_txt; }
.status-win label { color: @a_txt; }
.status-win .status-head { font-weight: 700; font-size: 1.08em; }
.status-win .status-why { margin: 0 2px 6px 2px; }
.status-dot { min-width: 10px; min-height: 10px; border-radius: 999px; background-color: #57e389;
  box-shadow: 0 0 0 3px alpha(#57e389, 0.22); }
.status-dot.warn { background-color: #ffa348; box-shadow: 0 0 0 3px alpha(#ffa348, 0.22); }
.alp button.status-min { min-width: 24px; min-height: 24px; padding: 0; border-radius: 8px; font-size: 1.1em;
  background-color: alpha(@a_txt, 0.14); color: @a_txt; }
.alp button.status-item { padding: 6px 4px; border-radius: 8px; background: none; min-height: 0; }
.alp button.status-item:hover { background-color: alpha(@a_txt, 0.1); }
.status-ask { padding: 8px; border-radius: 10px; background-color: alpha(@a_txt, 0.08); }
.status-ask .status-ask-title { font-weight: 700; }
.status-ask .status-sub { font-size: 0.95em; color: @a_sub; }
.alp .status-ask button { padding: 4px 8px; min-height: 26px; border-radius: 8px; }
.status-search { padding: 2px 4px; }
.status-search .status-ask-title { font-weight: 700; }
.status-search .status-sub { font-size: 0.95em; color: @a_sub; }
.status-win .status-search label.tone-ok { color: @a_cgt; }
.status-win .status-search label.tone-warn { color: @a_cat; }
.status-win .status-search label.tone-bad { color: @a_crt; }
.alp .status-search button { padding: 4px 8px; min-height: 26px; border-radius: 8px; }
.alp .status-search button.status-link { padding: 2px 0; background: none; min-height: 0; }
.alp .status-search button.status-link label { color: @a_cbt; text-decoration: underline; font-weight: 400; }
.alp .status-search progressbar.scan-bar trough, .alp .status-search progressbar.scan-bar progress { min-height: 6px; }
.status-win.lock-alert { padding: 12px; }
.status-item .status-sub { font-size: 0.9em; opacity: 0.85; color: @a_sub; font-weight: 400; }
.status-item .status-bell { color: #f5c211; }
.status-running { padding-bottom: 8px; border-bottom: 1px solid alpha(@a_txt, 0.14); }
.status-running .status-key { color: @a_sub; }
.status-work .status-sub { font-size: 0.9em; color: @a_sub; }
.alp .status-work levelbar block.filled { background-color: #3584e4; }
.status-info { border-top: 1px solid alpha(@a_txt, 0.14); padding-top: 4px; }
.status-info .status-key { color: @a_sub; }
.status-info .status-val { font-weight: 600; font-size: 1.1em; }
.status-info image { color: @a_sub; }
.green-dot { min-width: 10px; min-height: 10px; border-radius: 999px; background-color: #33d17a;
  box-shadow: 0 0 0 3px alpha(#33d17a, 0.25); }
.alp button.status-pill { min-width: 46px; min-height: 46px; padding: 0; border-radius: 22px;
  background-color: alpha(@a_surf, 0.58); border: 1px solid alpha(@a_txt, 0.16);
  box-shadow: 0 6px 22px rgba(0,0,0,0.33); color: @a_txt; }
.status-pill .green-dot { margin: 7px; }
.green-dot.warn { background-color: #ffa348; box-shadow: 0 0 0 3px alpha(#ffa348, 0.25); }

/* Settings > Display, where an information item stands (demo .locg) */
.alp button.place-btn { padding: 7px 12px; min-height: 0; }
.alp button.place-btn:checked { background-color: #3584e4; color: #ffffff; }
.alp button.place-btn:not(:checked) label, .alp button.plain-txt label { color: @a_txt; }

/* Settings > Mouse and touchpad: the "Try it" box (demo .scrolltry) */
.scroll-try { background-color: @a_surf; border-radius: 12px; border: 1px solid @a_line; }
.scroll-try label { margin: 4px 16px; }

/* The disk window's "Live use" (demo .dlive) */
.disk-live { margin-top: 12px; padding: 14px 16px; border-radius: 14px; background-color: @a_surf; }
.disk-live-num { font-size: 1.25em; font-weight: 700; min-width: 4.5em; }
.disk-live-graph { background-color: alpha(@a_txt, 0.06); border-radius: 8px; }

/* Ctrl+Alt+R: the veil over the whole screen and the short message */
.refresh-veil { background-color: rgba(0,0,0,0.8); }
.refresh-box { min-width: 480px; background-color: @a_surf; border-radius: 16px; padding: 26px; }
.refresh-box .dim-label { color: @a_sub; }
.refresh-toast { background-color: @a_surf2; color: @a_txt; border-radius: 12px; padding: 12px 18px;
  margin-bottom: 96px; box-shadow: 0 6px 22px rgba(0,0,0,0.33); }
"#;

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
    static LOOK: Cell<Look> = const { Cell::new(Look::Dark) };
    static COLOURS: Cell<Colours> = const { Cell::new(Colours::DEFAULT) };
    /// The demo icons drawn so far (image, id, size at 1.0, colour), drawn
    /// again when the look or the scale changes.
    static DRAWN: RefCell<Vec<Drawn>> = const { RefCell::new(Vec::new()) };
    /// Widgets whose pixel size follows the scale, with their size at 1.0.
    static ICONS: RefCell<Vec<(glib::WeakRef<gtk4::Image>, i32)>> = const { RefCell::new(Vec::new()) };
    /// Widgets whose width follows the scale; the width at 1.0.
    static WIDTHS: RefCell<Vec<(glib::WeakRef<gtk4::Widget>, i32)>> = const { RefCell::new(Vec::new()) };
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
            Tone::Ok => ("#57e389", "#1f8a4c"),
            Tone::Warn => ("#f5c211", "#9a6700"),
            Tone::Bad => ("#ff7b63", "#c4351c"),
            Tone::Blue => ("#62a0ea", "#1a5fb4"),
            Tone::Violet => ("#dc8add", "#8a3fb0"),
            Tone::Teal => ("#33d1c9", "#0b7a75"),
            Tone::Lime => ("#bbdb4d", "#5c7300"),
            Tone::Orange => ("#ffa348", "#b05000"),
            Tone::Grey => ("#c4c6cc", "#4a4a52"),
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
        _ if i.has_css_class("in-words") && LOOK.get() == Look::Dark => ("#ffffff", true),
        _ if i.has_css_class("in-words") => ("#1d1d1f", false),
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
        // The disks of the setup are one blue in both looks.
        _ if i.has_css_class("disk-blue") => ("#3584e4", LOOK.get() == Look::Dark),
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
#[allow(dead_code)] // for main.rs: docs/plans/0.3-demo-same-main.patch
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
    gtk4::Button::builder()
        .child(&content)
        .css_classes(classes.to_vec())
        .build()
}

/// The bottom bar's main button with a drawing before its words and the
/// arrow after them (demo 0.28: Lock on Home).
#[allow(dead_code)] // for main.rs: docs/plans/0.3-demo-same-main.patch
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

/// The bottom bar (demo 0.28 `.foot`): the page's buttons, Back and "why"
/// line on one full-width strip in the top bar's colour, always in view.
pub fn foot_bar(footer: &gtk4::Widget) -> gtk4::Box {
    footer.set_valign(gtk4::Align::Center);
    words_may_wrap(footer);
    let bar = gtk4::Box::builder()
        .css_classes(["footbar"])
        .valign(gtk4::Align::End)
        .build();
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
