// SPDX-License-Identifier: AGPL-3.0-or-later
//! The screen's look (0.2.8 design pass 3): calm, plain and modern, in
//! the spirit of the 0.2.6 console (owner, 2026-11-25): a deep blue
//! wallpaper; the home and sign-in pages sit right on it with frosted
//! glass tiles and white words; settings, install and setup open in white
//! windows with large round corners and a soft shadow; soft tinted icons
//! at the top of a page, filled colour icons in lists; one blue for the
//! main action. Inspiration only: no other system's images, icons or
//! names are used.
//!
//! Colours and the wallpaper are a [`Theme`], so a later version can offer
//! other colour sets and a picture of the user's own as the background
//! (owner, 2026-11-25). Everything else reads the theme's colours.
//!
//! Accessibility rules kept here:
//! - Dark text on white windows (contrast at least 4.5:1; grey text is
//!   #5c5c66 or darker); white text only on the deep blue wallpaper and
//!   its glass tiles (top bar, home, sign-in).
//! - A colour never stands alone: every status has an icon and words.
//! - Buttons and fields are at least 44 px high (main buttons 48); base
//!   text 12 pt.
//! - A clear 3 px focus ring for the keyboard.
//! - Icon-only controls carry a spoken name ([`name`]).
//!
//! Icons are the Adwaita symbolic set (package adwaita-icon-theme).

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// A colour set and background. Only [`Theme::DEFAULT`] exists in 0.2.8.
pub struct Theme {
    /// CSS `background-image` of the whole screen: a gradient now, later
    /// also `url("file:///...")` for the user's own picture.
    pub wallpaper: &'static str,
    /// The colour of main buttons, ticks and focus rings (white text on it
    /// must reach 4.5:1).
    pub accent: &'static str,
}

impl Theme {
    pub const DEFAULT: Theme = Theme {
        wallpaper: "radial-gradient(circle at 15% 8%, rgba(120,170,255,0.45), rgba(120,170,255,0) 45%), \
                    radial-gradient(circle at 90% 95%, rgba(90,70,200,0.40), rgba(90,70,200,0) 50%), \
                    linear-gradient(165deg, #2457e0 0%, #1a3fae 50%, #0f1f5c 100%)",
        accent: "#0a62d9",
    };
}

const CSS: &str = r#"
@define-color accent_bg_color @ACCENT@;
@define-color accent_fg_color #ffffff;
@define-color accent_color @ACCENT@;
@define-color window_bg_color #f2f2f5;
@define-color window_fg_color #1d1d1f;
@define-color view_bg_color #ffffff;
@define-color view_fg_color #1d1d1f;
@define-color card_bg_color #ffffff;
@define-color card_fg_color #1d1d1f;
@define-color dialog_bg_color #f6f6f8;
@define-color dialog_fg_color #1d1d1f;
@define-color popover_bg_color #ffffff;
@define-color popover_fg_color #1d1d1f;
@define-color destructive_bg_color #d70015;
@define-color destructive_fg_color #ffffff;
@define-color destructive_color #c4000f;
@define-color error_color #c4000f;
@define-color warning_color #9a4a00;
@define-color success_color #1a7f37;

window.alp {
  background-color: #1a3fae;
  background-image: @WALLPAPER@;
  color: #1d1d1f;
  font-size: 12pt;
}

/* Icons without a size of their own follow the screen scale (this sheet's
   pixel sizes are multiplied by it). */
image { -gtk-icon-size: 16px; }

/* Text */
.dim-label { opacity: 1; color: #4a4a52; }
/* Row captions: libadwaita dims them to about 3:1 on white; 4.5:1 needed (UX gate 0.2.89). */
row .subtitle, expander row .subtitle { opacity: 1; color: #4a4a52; }
.glass row .subtitle { color: rgba(255,255,255,0.9); }
/* Greyed rows (a disk that cannot be used) stay readable: 3:1 at least. */
.alp row:disabled { opacity: 0.8; }
.alp row:disabled .title, .alp row:disabled .subtitle { color: #4a4a52; }
.alp .title-1 { font-size: 23pt; font-weight: 700; letter-spacing: -0.2px; }
.alp .title-2 { font-size: 17pt; font-weight: 700; }
.alp .title-3 { font-size: 14pt; font-weight: 600; }
.lead { font-size: 12.5pt; color: #3a3a42; }
.caption-up { font-size: 10pt; font-weight: 600; color: #5c5c66; }
.big-number { font-size: 46pt; font-weight: 700; letter-spacing: -1px; }
.error { color: #c4000f; }
.warning { color: #9a4a00; }
.on-wallpaper, .on-wallpaper label { color: #ffffff; }
.on-wallpaper .lead { color: rgba(255,255,255,0.88); }

/* Top bar: thin and see-through over the wallpaper, white icons */
.topbar { background-color: rgba(6,12,40,0.28); min-height: 40px; padding: 0 12px; color: #ffffff; }
.topbar label { color: #ffffff; }
.topbar .brand { font-weight: 700; }
.topbar .tag { background-color: #fff1d6; color: #8a4b00; border-radius: 99px;
  padding: 1px 10px; font-size: 9.5pt; font-weight: 700; }
.topbar .ip { font-family: monospace; font-size: 11pt; }
.topbar .stat { padding: 0 6px; color: #ffffff; }
.topbar .stat.tone-warn { color: #ffd479; }
.topbar .stat.tone-bad { color: #ff9b94; }
.topbar button { min-height: 40px; min-width: 40px; padding: 0 10px; border-radius: 10px;
  background: transparent; color: #ffffff; box-shadow: none; border: none; }
.topbar button:hover { background-color: rgba(255,255,255,0.18); }
.topbar .home-btn { background-color: rgba(255,255,255,0.18); }
.topbar *:focus:focus-visible { outline-color: #ffffff; }
.topbar .tone-ok { color: #ffffff; }
.topbar .tone-warn { color: #ffd479; }
.topbar .tone-bad { color: #ff9b94; }

/* Status colours (text and glyphs) */
.tone-ok { color: #1a7f37; }
.tone-warn { color: #9a4a00; }
.tone-bad { color: #c4000f; }
.tone-blue { color: @ACCENT@; }
.tone-violet { color: #7b3fc4; }
.tone-teal { color: #0b7a75; }

/* Filled rounded icons in lists and tiles, white glyph on colour */
.chip { border-radius: 11px; padding: 8px; color: #ffffff; }
.chip.tone-ok { background-color: #2a9d4b; color: #ffffff; }
.chip.tone-warn { background-color: #e08600; color: #ffffff; }
.chip.tone-bad { background-color: #e0262f; color: #ffffff; }
.chip.tone-blue { background-color: #1f7aeb; color: #ffffff; }
.chip.tone-violet { background-color: #8a4fd8; color: #ffffff; }
.chip.tone-teal { background-color: #109c96; color: #ffffff; }
.chip.tone-grey { background-color: #6e7380; color: #ffffff; }
.tone-grey { color: #55595f; }
.hero-badge.tone-grey { background-color: #eceef3; color: #55595f; }

/* The icon at the top of a page: soft tint, coloured glyph */
.hero-badge { border-radius: 24px; padding: 20px; }
.hero-badge.tone-ok { background-color: #e3f4e8; color: #1a7f37; }
.hero-badge.tone-warn { background-color: #fdf0d9; color: #9a4a00; }
.hero-badge.tone-bad { background-color: #fde6e4; color: #c4000f; }
.hero-badge.tone-blue { background-color: #e6f0fd; color: @ACCENT@; }
.hero-badge.tone-violet { background-color: #f0e8fc; color: #7b3fc4; }
.hero-badge.tone-teal { background-color: #e0f4f2; color: #0b7a75; }
/* On the wallpaper: a white disc with the coloured glyph */
.hero-badge.ring { border-radius: 999px; padding: 16px; background-color: #ffffff;
  box-shadow: 0 8px 24px rgba(0,0,0,0.25); }
.hero-badge.ring.tone-ok { background-color: #ffffff; color: #1a7f37; }
.hero-badge.ring.tone-warn { background-color: #ffffff; color: #b35c00; }
.hero-badge.ring.tone-bad { background-color: #ffffff; color: #c4000f; }

/* White windows: large round corners, a soft deep shadow, no frame */
.alp .card, .panel, .window-card { background-color: #ffffff; color: #1d1d1f; border-radius: 22px;
  border: none; box-shadow: 0 1px 2px rgba(0,0,0,0.06), 0 22px 56px rgba(8,16,60,0.35); }
.panel { padding: 32px 40px; min-height: 440px; }
.setup-list { min-height: 240px; }
/* Every slide screen: a large Cancel at the bottom (owner 2026-12-12). */
.cancel-big { min-height: 48px; min-width: 220px; font-weight: 700; }
/* 0.3 delete wizard: red-and-white striped frame on STOP and LAST CHANCE (owner, demo 0.28) */
.hazard-frame {
  padding: 12px;
  border-radius: 22px;
  background-image: repeating-linear-gradient(135deg, #d4202c 0px, #d4202c 14px, #ffffff 14px, #ffffff 28px);
}
.hazard-inner {
  padding: 36px 48px;
  border-radius: 12px;
  background-color: #150608;
  color: #ffffff;
}
.wiz-unsure { background-color: #f5d32a; color: #a3121c; font-weight: 700; border-radius: 6px; padding: 4px 10px; }
.wiz-backup { background-color: #d9d9d9; color: #2a1215; font-weight: 600; border-radius: 6px; padding: 4px 10px; }
.wiz-why { color: #ffb3a8; }
.wiz-btn { min-height: 44px; font-weight: 700; }
.hazard-inner label, .wiz-popup-inner label { color: #ffffff; }
.hazard-inner .lead, .hazard-inner .dim-label, .wiz-popup-inner .lead { color: #e8e8e8; }
.alp .hazard-inner button.wiz-cancel.cancel-big.pill:not(.flat):not(.suggested-action), .alp .wiz-popup-inner button.wiz-cancel.cancel-big.pill:not(.flat):not(.suggested-action) { background-color: #555555; color: #ffffff; }
.alp .hazard-inner button.wiz-cancel.cancel-big.pill:not(.flat):not(.suggested-action):hover, .alp .wiz-popup-inner button.wiz-cancel.cancel-big.pill:not(.flat):not(.suggested-action):hover { background-color: #666666; }
.hazard-inner button.wiz-cancel label, .wiz-popup-inner button.wiz-cancel label { color: #ffffff; }
.hazard-inner checkbutton label { color: #ffffff; }
/* The first popup and the Live notice: a dialog with a yellow top edge */
.wiz-popup { border-radius: 16px; border-top: 6px solid #f5c211; background-color: #26262b; }
.wiz-popup-inner { padding: 26px 36px; }
.disk-page label { color: #ffffff; }
.disk-page .dim-label { color: rgba(255,255,255,0.75); }
.disk-step { color: #99c1f1; font-weight: 700; }
.disk-section { margin-top: 12px; }
.disk-card { padding: 14px 18px; border-radius: 14px; background-color: #2a2a30; border-left: 6px solid #2a2a30; }
.disk-card-rec { border-left-color: #57e389; }
.disk-card-archive { border: 3px dashed #2ec27e; background-color: #ffffff; }
.disk-page .disk-card-archive > box > label, .disk-page .disk-card-archive > box > .dim-label { color: #1c1c1c; }
.disk-card-locked { opacity: 0.55; }
.disk-page .disk-icon { color: #ffffff; }
.disk-page button.restore-action label { color: #1c1c1c; }
.disk-page .disk-card-archive .disk-icon { color: #1c1c1c; }
.disk-chip { padding: 2px 10px; border-radius: 10px; font-weight: 700; font-size: 0.9em; }
.disk-page .chip-ok { background-color: rgba(46,194,126,0.2); color: #57e389; }
.disk-page .disk-card-archive .chip-ok { color: #1a7f4b; }
.disk-page .chip-plain { background-color: rgba(255,255,255,0.14); color: #ffffff; }
.disk-page .chip-warn { background-color: rgba(245,194,17,0.2); color: #f5c211; }
.alp .disk-page button.restore-action.pill:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn) { background-color: #f5c211; color: #1c1c1c; }
.alp .disk-page button.restore-action.pill:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):hover { background-color: #f8d34a; }
.wiz-shade { background-color: rgba(0,0,0,0.7); }
.window-card { padding: 0; background-color: #f7f7fa; }

/* Frosted glass tiles on the wallpaper (home, sign-in) */
.glass { background-color: rgba(255,255,255,0.14); border-radius: 20px;
  border: 1px solid rgba(255,255,255,0.20); color: #ffffff; }
.glass label { color: #ffffff; }
.glass .caption-up, .glass .dim-label { color: rgba(255,255,255,0.95); }
.glass .warning { color: #ffd479; }
.glass.tile-photos { background-color: rgba(255,255,255,0.20); }
/* 0.3 Home: small labels on a tile (OK, Encrypted, Disk disconnected) */
.glass button.light-btn label { color: @ACCENT@; }
/* A small coloured label at the end of a row (About: Not encrypted) */
label.pill-chip { border-radius: 999px; padding: 2px 10px; font-size: 10pt; font-weight: 600; color: #ffffff; }
label.pill-chip.tone-blue { background-color: #1f7aeb; }
label.pill-chip.tone-warn { background-color: #e08600; }
label.pill-chip.tone-grey { background-color: #6e7380; }
.glass label.home-chip { border-radius: 999px; padding: 2px 10px; font-size: 10pt; font-weight: 600; color: #ffffff; }
/* Home tiles are buttons (0.2.87): no frame of their own, the glass
   brightens on hover, a white ring on keyboard focus */
.alp button.tile-btn { background: none; border: none; box-shadow: none; padding: 0;
  border-radius: 20px; min-height: 0; font-weight: normal; outline-offset: 3px; }
.alp button.tile-btn:hover .glass { background-color: rgba(255,255,255,0.22); }
.alp button.tile-btn:active .glass { background-color: rgba(255,255,255,0.28); }
.alp button.tile-btn:focus-visible { outline: 3px solid #ffffff; }
.alp button.tile-btn:disabled { opacity: 1; filter: none; }
.alp button.tile-btn:disabled .glass { background-color: rgba(255,255,255,0.14); }

/* Notes: soft colour with a stripe in front */
.note { border-radius: 14px; padding: 12px 14px; background-color: #eef4fe; color: #1d1d1f;
  border-left: 4px solid #8db6f2; }
.note.warn { background-color: #fdf1dc; border-left: 4px solid #e08600; }
.note.bad { background-color: #fce8e6; border-left: 4px solid #e0262f; }
.on-wallpaper .note.bad, .login .note.bad { background-color: #ffffff; }

/* Buttons: round corners; one blue main button; soft grey others */
.alp button { min-height: 34px; padding-top: 5px; padding-bottom: 5px; border-radius: 12px; font-weight: 600; }
.alp button.pill { border-radius: 14px; padding: 8px 26px; min-height: 32px; }
.alp button:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn) {
  background-color: #eceef3; color: #1d1d1f; border: none; box-shadow: none; }
.alp button:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):not(.tile-btn):hover { background-color: #e1e4eb; }
.alp row button:not(.flat):not(.suggested-action):not(.destructive-action) { background-color: #e6f0fd; color: @ACCENT@; }
.alp row button:not(.flat):not(.suggested-action):not(.destructive-action):hover { background-color: #d6e6fb; }
.alp row button.destructive-action { background-color: #fde6e4; color: #c4000f; }
.alp row button.suggested-action { background-color: #e6f0fd; color: @ACCENT@; }
.alp button.suggested-action { background-color: @ACCENT@; color: #ffffff; box-shadow: none; }
.alp button.suggested-action:disabled { background-color: #b5cdf0; color: #ffffff; box-shadow: none; }
.alp button.destructive-action { background-color: #d70015; color: #ffffff; }
.alp button.destructive-action:disabled { background-color: #eba3a9; color: #ffffff; }
.alp button.flat { color: @ACCENT@; }
.alp .topbar button.flat { color: #ffffff; }
/* A quiet link ("Set up later", "Later"): plain weight, no frame */
.alp button.quiet-link { font-weight: normal; min-height: 0; padding: 2px 10px; }
.alp button.quiet-link:hover { text-decoration: underline; background: none; }
.alp .caption { font-size: 10pt; }
/* The page's main action inside a row ("Add a phone"): full blue */
.alp row button.suggested-action.row-main { background-color: @ACCENT@; color: #ffffff; }
/* A live tick list under a password field */
.alp .tick .success { color: #1f8a3b; }
/* Quiet row actions that remove something: grey text, red on hover */
.alp row button.quiet-remove { color: #5c5c66; font-weight: normal; background: none; }
.alp row button.quiet-remove:hover { color: #c01c28; background-color: #fbe9eb; }
/* On the wallpaper: the main button is white, the others are glass */
.alp button.suggested-action.light-btn { background-color: #ffffff; color: @ACCENT@;
  box-shadow: none; }
.on-wallpaper button.light-btn label, .on-wallpaper button.light-btn image { color: @ACCENT@; }
.alp button.glass-btn { background-color: rgba(255,255,255,0.16); color: #ffffff;
  border: 1px solid rgba(255,255,255,0.28); box-shadow: none; }
.alp button.glass-btn:hover { background-color: rgba(255,255,255,0.26); }

/* Fields */
.alp entry, .alp passwordentry { min-height: 46px; font-size: 13pt; background-color: #ffffff;
  color: #1d1d1f; border-radius: 12px; border: 2px solid #d9dce3; box-shadow: none; }
.alp entry:focus-within, .alp passwordentry:focus-within { border-color: @ACCENT@; }
.field-label { font-weight: 600; }
/* A row built by hand looks like a libadwaita row */
.row-title { font-size: 12pt; }
.row-sub { font-size: 10.5pt; color: #5c5c66; }

/* Keyboard focus */
.alp *:focus:focus-visible { outline: 3px solid alpha(@ACCENT@, 0.75); outline-offset: 2px; }
.alp text:focus:focus-visible { outline: none; }
.alp entry:focus-within, .alp passwordentry:focus-within { outline: 3px solid alpha(@ACCENT@, 0.45); outline-offset: 1px; }

/* Progress */
.alp progressbar trough { min-height: 10px; border-radius: 99px; background-color: #e2e4ea; }
.alp progressbar progress { min-height: 10px; border-radius: 99px; background-color: @ACCENT@; }
.alp progressbar text { color: #5c5c66; }
.alp progressbar.warn progress { background-color: #e08600; }
.alp progressbar.bad progress { background-color: #e0262f; }

/* Settings categories: a list on the left, as in the 0.2.6 console */
.cat-side { background-color: #eef0f4; border-right: 1px solid rgba(0,0,0,0.06); }
.cat-side viewport, .cat-list { background: transparent; }
.cat-list { padding: 14px 10px; }
.cat-list row { min-height: 40px; border-radius: 12px; padding: 0 10px; margin-bottom: 4px; }
.cat-list row label { font-size: 12.5pt; }
.cat-list row:hover { background-color: rgba(0,0,0,0.05); }
.cat-list row:selected { background-color: @ACCENT@; }
.cat-list row:selected label { color: #ffffff; }
.cat-list .chip { border-radius: 8px; padding: 6px; }
/* 0.3 group headings in the Settings list (System, ALP-OS, Disks, Advanced) */
.cat-list row.cat-head { min-height: 0; margin-bottom: 0; padding-top: 8px; }
.cat-list row.cat-head:hover { background: none; }
.cat-list row.cat-head label { font-size: 9.5pt; font-weight: 700; color: #6b6b75; }
.cat-list row { min-height: 36px; margin-bottom: 2px; }

.alp button.help-btn:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn) {
  min-width: 28px; min-height: 28px; padding: 0; border-radius: 99px;
  background-color: #e6f0fd; color: @ACCENT@; font-weight: 800; }
.alp button.help-btn:not(.flat):not(.suggested-action):not(.destructive-action):not(.glass-btn):hover { background-color: #d6e6fb; }
.advice { font-size: 10.5pt; font-weight: 600; }
.advice.tone-warn { color: #8a4300; }
.advice.tone-ok { color: #17672e; }

.alp popover.help-pop > contents { border-radius: 14px; background-color: #1d2742; color: #ffffff;
  border: none; padding: 6px; box-shadow: 0 6px 20px rgba(0,0,0,0.28); }
.alp popover.help-pop > arrow { background-color: #1d2742; border: none; }
.alp popover.help-pop label { color: #ffffff; font-weight: 400; }

/* Slide to confirm */
.alp scale trough { min-height: 10px; border-radius: 99px; background-color: #e2e4ea; }
.alp scale highlight { border-radius: 99px; background-color: @ACCENT@; }
.alp scale slider { min-width: 30px; min-height: 30px; margin: -10px; background-color: #ffffff;
  border-radius: 99px; box-shadow: 0 1px 4px rgba(0,0,0,0.30); }

/* Disk kinds: a badge before the name; hard disks are recommended */
.kind-badge { font-size: 9.5pt; font-weight: 800; letter-spacing: 0.5px; border-radius: 7px;
  padding: 3px 8px; min-width: 34px; }
.kind-badge.kind-hdd { background-color: #e3f4e8; color: #17672e; }
.kind-badge.kind-ssd { background-color: #e6f0fd; color: #0a4fb0; }
.kind-badge.kind-usb, .kind-badge.kind-card { background-color: #f0e8fc; color: #6a2fb4; }

/* Steps of the first start */
.step-dot { min-width: 8px; min-height: 8px; border-radius: 99px; background-color: #d5d7de; }
.step-dot.done { background-color: #8db6f2; }
.step-dot.now { background-color: @ACCENT@; min-width: 24px; }
/* A done step that can be opened again: a larger hit area round the dot */
.step-btn { padding: 8px; margin: -8px; min-width: 0; min-height: 0; background: none; border-radius: 99px; }
.step-btn:hover, .step-btn:focus-visible { background-color: alpha(@ACCENT@, 0.12); }
.step-btn:hover .step-dot.done, .step-btn:focus-visible .step-dot.done { background-color: @ACCENT@; }

/* The recovery words: a note sheet, dark on pale yellow */
.paper { background-color: #fffbe8; color: #1d1d1f; border-radius: 18px; padding: 22px 28px;
  border: 1px solid #f0e2a8; }
.paper .word-n { color: #6b6250; font-size: 12pt; font-weight: 600; }
.paper .word { font-family: monospace; font-size: 17pt; font-weight: 700; color: #111111; }
.paper entry.word-entry { font-family: monospace; font-size: 14pt; font-weight: 600; min-height: 38px;
  background-color: #ffffff; color: #111111; border-radius: 10px; border: 2px solid #eadfb4; }
.paper entry.word-entry:focus-within { border-color: @ACCENT@; }
.paper entry.word-entry.error { color: #c0141c; border-color: #e0262f; }
.paper.qr { background-color: #ffffff; border-color: #e2e4ea; padding: 12px; }
.paper .code-big { font-size: 32pt; letter-spacing: 4px; }
.step-num { background-color: alpha(@ACCENT@, 0.18); border-radius: 999px; min-width: 30px; min-height: 30px; padding: 2px; }
.word-n-chip { background-color: #eceef3; border-radius: 10px; padding: 6px 12px; font-weight: 700; }

/* Sign-in page: on the wallpaper, like a login screen */
.clock-big { font-size: 40pt; font-weight: 300; color: #ffffff; letter-spacing: -0.5px; }
.lock-status { font-size: 26pt; }
.lock-facts .title-3 { font-size: 18pt; }
.lock-facts .glass { min-height: 92px; }
.activity { padding: 14px 16px; }
.activity .chip-small { padding: 5px; border-radius: 7px; }
.activity .meter-title { font-weight: 600; }
.activity .meter-value { font-size: 10.5pt; font-feature-settings: "tnum"; color: rgba(255,255,255,0.9); }
.meter-graph { background-color: rgba(0,0,0,0.12); border-radius: 8px; }
.login-bar { background-color: rgba(255,255,255,0.14); border: 1px solid rgba(255,255,255,0.22);
  border-radius: 99px; padding: 8px 8px 8px 10px; }
.login-bar .avatar { padding: 10px; }
.login-bar .login-name { font-size: 13pt; margin-right: 6px; }
.date-line { font-size: 13pt; color: rgba(255,255,255,0.92); }
.avatar { border-radius: 999px; padding: 24px; background-color: rgba(255,255,255,0.22);
  color: #ffffff; border: 1px solid rgba(255,255,255,0.30); }
.login-name { font-size: 18pt; font-weight: 600; color: #ffffff; }
.login-status { color: rgba(255,255,255,0.92); }
.alp passwordentry.login-field { min-height: 44px; border-radius: 99px; background-color: rgba(255,255,255,0.92);
  border: 2px solid transparent; padding-left: 10px; }
.login-go { min-width: 46px; min-height: 46px; border-radius: 99px; padding: 0; }

/* Lists inside windows */
.alp preferencespage, .alp preferencespage > scrolledwindow, .alp preferencespage viewport { background: transparent; }
.alp .boxed-list { background-color: #ffffff; border-radius: 16px; border: none;
  box-shadow: 0 0 0 1px rgba(0,0,0,0.06), 0 2px 8px rgba(0,0,0,0.04); }
.alp row { min-height: 56px; }
.alp row.danger-row { background-color: #fff0ef; }
.footer-bar { background-color: #ffffff; padding: 14px 22px; border-top: 1px solid rgba(0,0,0,0.06);
  border-radius: 0 0 22px 22px; }
.window-title { padding: 20px 24px 6px 24px; }

/* Slide to confirm (warning pages) */
.slide-track { border-radius: 99px; background-color: #fde6e4; border: 2px solid #d70015; min-width: 320px; }
.slide-fill { border-radius: 99px; background-color: rgba(215,0,21,0.20); min-height: 52px; }
.slide-text { color: #8a000f; font-weight: 700; }
.slide-knob { min-width: 48px; min-height: 48px; border-radius: 99px; background-color: #d70015;
  color: #ffffff; padding: 13px; box-shadow: 0 1px 4px rgba(0,0,0,0.30); }
.slide-knob image { color: #ffffff; }
.slide-knob:focus-visible { outline: 3px solid alpha(@ACCENT@, 0.75); outline-offset: 2px; }
.slide-track.done { background-color: #d70015; }
.slide-track.done .slide-text { color: #ffffff; }
.danger-box { border-radius: 16px; padding: 14px 16px; border: 1px solid rgba(0,0,0,0.08); background-color: #ffffff; }
.danger-box.lose { background-color: #fff5f4; }
.danger-box.keep { background-color: #f3faf5; }
.msg-row.resolved label { color: #8a8d96; }
.errdot { min-width: 9px; min-height: 9px; border-radius: 999px; border: 1.5px solid #ffffff; }
.errdot.warn { background-color: #ff9f0a; }
.errdot.bad { background-color: #ff453a; }
.errdot.msg-tip { background-color: #0e7490; }
.errdot.msg-info { background-color: #0a2f5b; }
.errdot.msg-error { background-color: #c22c2c; }
.errdot.msg-approve { background-color: #a16207; }
.errdot.msg-change { background-color: #d35b0c; }
.msg-dot { min-width: 10px; min-height: 10px; border-radius: 999px; background-color: #8a8d96; }
.msg-dot.warn { background-color: #ff9f0a; }
.msg-dot.bad { background-color: #d70015; }
.msg-dot.info { background-color: #0a6cdc; }
.msg-tip { color: #0e7490; }
.msg-info { color: #0a2f5b; }
.msg-error { color: #c22c2c; }
.msg-approve { color: #a16207; }
.msg-change { color: #d35b0c; }
.msg-chip { border-radius: 999px; padding: 2px 10px 2px 6px; background-color: #ececf1; color: #1d1d1f; }
.msg-chip .msg-chip-dot { min-width: 10px; min-height: 10px; border-radius: 999px; }
.msg-chip.msg-tip .msg-chip-dot { background-color: #0e7490; }
.msg-chip.msg-info .msg-chip-dot { background-color: #0a2f5b; }
.msg-chip.msg-error .msg-chip-dot { background-color: #c22c2c; }
.msg-chip.msg-approve .msg-chip-dot { background-color: #a16207; }
.msg-chip.msg-change .msg-chip-dot { background-color: #d35b0c; }
.need-row { border-radius: 14px; padding: 10px 12px; background-color: #fff7e8; border: 1px solid rgba(179,92,0,0.25); }
.reminders { border-radius: 18px; padding: 6px 4px; background-color: rgba(255,255,255,0.94); }
.open-banner { padding: 12px 18px; color: #1d1d22; }
.open-banner image { color: #b35c00; }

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
.alp button.files-side { min-height: 26px; padding: 3px 8px; border-radius: 8px;
  color: #1d1d1f; font-weight: 400; }
.alp button.files-side:hover { background-color: #e6e8ee; }
.alp button.files-side.on { background-color: #d5e4fc; font-weight: 700; }
.alp button.files-side-title { font-size: 10pt; font-weight: 700; color: #4a4a52; }
.alp button.files-secret { border: 1.5px dashed #7b3fc4; color: #6a33ab; font-weight: 600; margin-top: 2px; }
.alp button.files-tool { min-height: 26px; padding: 4px 12px; background-color: #e6e8ee; color: #1d1d1f; }
.alp button.files-tool:hover { background-color: #dadde5; }
.alp button.files-tool:checked { background-color: @ACCENT@; color: #ffffff; }
.alp .files-tools dropdown > button { min-height: 26px; padding: 4px 10px; }
.alp .files-tools dropdown > button row { min-height: 0; padding: 0; }
.files-tools entry { min-height: 34px; }
.alp button.files-crumb { min-height: 24px; padding: 0 6px; }
.files-grid, .files-list { background: transparent; }
.files-grid > child { border-radius: 10px; }
.alp .files-list > row { min-height: 0; padding: 7px 8px; }
"#;

/// Opens a done setup step again (main.rs), with the words for its
/// tooltip ("Back to step {n}").
pub type StepJump = Rc<dyn Fn(usize)>;

thread_local! {
    /// A click on a done step's dot (owner, 2026-12-01): set by main.rs;
    /// `None` (or [`set_steps_open`] false) leaves the dots as pictures.
    static STEP_JUMP: RefCell<Option<(StepJump, String)>> = const { RefCell::new(None) };
    /// Done steps can be opened again only while nothing is saved yet.
    static STEPS_OPEN: Cell<bool> = const { Cell::new(false) };
    /// The text and control size chosen for this screen (1.0 = 96 dpi).
    static SCALE: Cell<f64> = const { Cell::new(1.0) };
    static PROVIDER: RefCell<Option<gtk4::CssProvider>> = const { RefCell::new(None) };
    static THEME_ACCENT: Cell<&'static str> = const { Cell::new("#0a62d9") };
    static THEME_WALL: Cell<&'static str> = const { Cell::new("") };
    /// Widgets whose pixel size follows the scale, with their size at 1.0.
    static ICONS: RefCell<Vec<(glib::WeakRef<gtk4::Image>, i32)>> = const { RefCell::new(Vec::new()) };
    static CLAMPS: RefCell<Vec<(glib::WeakRef<adw::Clamp>, i32)>> = const { RefCell::new(Vec::new()) };
}

/// The current screen scale (1.0 = 96 dpi; a 14 inch full HD laptop is
/// about 1.5). Text follows it through the font resolution; every size in
/// pixels follows it through [`px`] and the style sheet, so icons, buttons
/// and windows keep their proportions to the text.
pub fn scale() -> f64 {
    SCALE.with(Cell::get)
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

fn load_css() {
    let css = scale_css(
        &CSS.replace("@ACCENT@", THEME_ACCENT.with(Cell::get))
            .replace("@WALLPAPER@", THEME_WALL.with(Cell::get)),
        scale(),
    );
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
    let s = s.clamp(0.5, 4.0);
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

/// Loads the look for the whole screen (once, at start).
pub fn install(theme: &Theme) {
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceLight);
    THEME_ACCENT.with(|c| c.set(theme.accent));
    THEME_WALL.with(|c| c.set(theme.wallpaper));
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
    CLAMPS.with(|v| v.borrow_mut().push((c.downgrade(), width)));
    c
}

/// A light window over the wallpaper holding `child` (settings, install),
/// at most `width` wide, filling the height.
/// The width of every first-start card (UX review 0.2.86, P1 setup 3:
/// one card shape on every setup page; owner 0.2.87: not a wide strip).
pub const SETUP_W: i32 = 640;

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

/// The tone classes, in one place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Ok,
    Warn,
    Bad,
    Blue,
    Violet,
    Teal,
    Grey,
}

impl Tone {
    /// The tone's ink on a light badge (the `.hero-badge.tone-*` colours).
    pub fn ink(self) -> &'static str {
        match self {
            Tone::Ok => "#1a7f37",
            Tone::Warn => "#9a4a00",
            Tone::Bad => "#c4000f",
            Tone::Blue => THEME_ACCENT.with(Cell::get),
            Tone::Violet => "#7b3fc4",
            Tone::Teal => "#0b7a75",
            Tone::Grey => "#55595f",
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
            Tone::Grey => "tone-grey",
        }
    }

    pub const ALL: [Tone; 7] = [
        Tone::Ok,
        Tone::Warn,
        Tone::Bad,
        Tone::Blue,
        Tone::Violet,
        Tone::Teal,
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

/// Keyboard path for a slide (review U6): hold Enter or Space for two
/// seconds and the slide fills; releasing early empties it. The slide's own
/// `value_changed` handlers then run exactly as for a drag.
pub fn hold_to_confirm(slide: &gtk4::Scale) {
    use alp_screen::holdkey;
    let key = gtk4::EventControllerKey::new();
    let started: Rc<Cell<Option<std::time::Instant>>> = Rc::new(Cell::new(None));
    {
        let s = slide.clone();
        let started = started.clone();
        key.connect_key_pressed(move |_, k, _, _| {
            if !matches!(
                k,
                gtk4::gdk::Key::Return | gtk4::gdk::Key::KP_Enter | gtk4::gdk::Key::space
            ) {
                return glib::Propagation::Proceed;
            }
            if started.get().is_none() {
                started.set(Some(std::time::Instant::now()));
                let s = s.clone();
                let started = started.clone();
                glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                    let Some(t) = started.get() else {
                        return glib::ControlFlow::Break;
                    };
                    let ms = t.elapsed().as_millis() as u64;
                    s.set_value(holdkey::value_after(ms));
                    if holdkey::confirmed(ms) {
                        glib::ControlFlow::Break
                    } else {
                        glib::ControlFlow::Continue
                    }
                });
            }
            glib::Propagation::Stop
        });
    }
    {
        let s = slide.clone();
        key.connect_key_released(move |_, _, _, _| {
            let early = started
                .take()
                .is_some_and(|t| !holdkey::confirmed(t.elapsed().as_millis() as u64));
            if early {
                s.set_value(0.0);
            }
        });
    }
    slide.add_controller(key);
    slide.update_property(&[gtk4::accessible::Property::Description(
        "Or hold Enter for two seconds",
    )]);
}

pub fn icon(name: &str, size: i32) -> gtk4::Image {
    let i = gtk4::Image::from_icon_name(name);
    i.set_pixel_size(px(size));
    ICONS.with(|v| v.borrow_mut().push((i.downgrade(), size)));
    i.set_accessible_role(gtk4::AccessibleRole::Presentation);
    i
}

/// An icon on a tinted rounded square (tiles, rows); `alp:<id>` as in
/// [`hero`], white like the theme's.
pub fn chip(name: &str, tone: Tone, px: i32) -> gtk4::Image {
    let i = match name.strip_prefix("alp:") {
        Some(id) => demo_icon(id, px, "#ffffff"),
        None => icon(name, px),
    };
    i.add_css_class("chip");
    i.add_css_class(tone.class());
    i.set_halign(gtk4::Align::Start);
    i.set_valign(gtk4::Align::Center);
    i
}

/// One of the 0.3 demo's own icons (`alp_screen::icons`, built in), drawn
/// in `color` at `size` (scale 1.0). Drawn at three times the size, so it
/// stays sharp when the scale grows later.
pub fn demo_icon(id: &str, size: i32, color: &str) -> gtk4::Image {
    let i = gtk4::Image::new();
    i.set_pixel_size(px(size));
    ICONS.with(|v| v.borrow_mut().push((i.downgrade(), size)));
    i.set_accessible_role(gtk4::AccessibleRole::Presentation);
    if let Some(svg) = alp_screen::icons::svg(id, false) {
        let drawn = alp_screen::icons::tinted(svg, color, (px(size) * 3).max(1) as u32);
        let bytes = glib::Bytes::from_owned(drawn.into_bytes());
        match gtk4::gdk::Texture::from_bytes(&bytes) {
            Ok(t) => i.set_paintable(Some(&t)),
            Err(e) => eprintln!("alp-screen: icon {id}: {e}"),
        }
    }
    i
}

/// The big round icon at the top of a page. A name `alp:<id>` is one of
/// the demo's icons ([`demo_icon`]) in the tone's colour; any other name
/// a theme icon.
pub fn hero(name: &str, tone: Tone) -> gtk4::Image {
    let i = match name.strip_prefix("alp:") {
        Some(id) => demo_icon(id, 36, tone.ink()),
        None => icon(name, 36),
    };
    i.add_css_class("hero-badge");
    i.add_css_class(tone.class());
    i.set_halign(gtk4::Align::Center);
    i
}

/// A button with an icon before its words.
pub fn button(icon_name: &str, text: &str, classes: &[&str]) -> gtk4::Button {
    let content = adw::ButtonContent::builder()
        .icon_name(icon_name)
        .label(text)
        .use_underline(false)
        .build();
    gtk4::Button::builder()
        .child(&content)
        .css_classes(classes.to_vec())
        .build()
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
        }
        None => b.set_label(text),
    }
}

/// A text label; `center` for headings, left for reading text.
pub fn text(s: &str, classes: &[&str], center: bool) -> gtk4::Label {
    gtk4::Label::builder()
        .label(s)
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

/// A note with an icon in front: `kind` is "", "warn" or "bad".
pub struct Note {
    pub root: gtk4::Box,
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

    /// Shows `s` (hidden when empty).
    pub fn set(&self, s: &str) {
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
            button.connect_clicked(move |_| {
                if p.is_visible() && p.opacity() >= 1.0 {
                    p.popdown();
                    return;
                }
                fade_in(&p);
                let p = p.clone();
                gtk4::glib::timeout_add_seconds_local_once(12, move || p.popdown());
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

    /// New words in the bubble; `spoken` is the "?"'s name for screen
    /// readers (no tooltip: it would cover the bubble).
    pub fn set(&self, more: &str, spoken: &str) {
        self.words.set_label(more);
        self.button
            .update_property(&[gtk4::accessible::Property::Label(spoken)]);
    }
}

/// "Step 2 of 4" with dots, for the first-start pages.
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

/// A centred card, at most `width` wide, that holds a page's content.
pub fn panel(children: &[&gtk4::Widget], width: i32) -> adw::Clamp {
    let col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(px(16))
        .css_classes(["panel"])
        .build();
    for c in children {
        col.append(*c);
    }
    let c = clamp(width);
    c.set_child(Some(&col));
    c.set_valign(gtk4::Align::Center);
    c.set_margin_top(px(20));
    c.set_margin_bottom(px(20));
    c.set_margin_start(px(24));
    c.set_margin_end(px(24));
    c
}

/// Like [`panel`], but the card scrolls only `children`; `footer` (the main
/// button or the buttons row) stays at the bottom of the card, in view.
pub fn panel_pinned(children: &[&gtk4::Widget], footer: &gtk4::Widget, width: i32) -> adw::Clamp {
    let content = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(px(16))
        .build();
    for c in children {
        content.append(*c);
    }
    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .propagate_natural_height(true)
        // A bar that is always drawn: a cut page must show that it goes on
        // (UX gate pass 8), not only on hover.
        .overlay_scrolling(false)
        .child(&content)
        .vexpand(true)
        .build();
    let card = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(px(16))
        .css_classes(["panel"])
        .build();
    card.append(&scrolled);
    card.append(footer);
    let c = clamp(width);
    c.set_child(Some(&card));
    c.set_valign(gtk4::Align::Center);
    c.set_margin_top(px(20));
    c.set_margin_bottom(px(20));
    c.set_margin_start(px(24));
    c.set_margin_end(px(24));
    c
}

/// Lets a page scroll when the screen is small (1366 x 768 laptops,
/// large text).
pub fn scroll(child: &impl IsA<gtk4::Widget>) -> gtk4::ScrolledWindow {
    gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .child(child)
        .vexpand(true)
        .build()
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

    #[test]
    fn the_whole_sheet_scales() {
        let s = scale_css(super::CSS, 2.0);
        assert!(s.contains("min-height: 68px"));
        assert!(!s.contains("34px"));
    }

    #[test]
    fn enter_never_reaches_guarded_or_disabled_buttons() {
        assert!(enter_may_press(true, true, false));
        assert!(!enter_may_press(true, false, false));
        assert!(!enter_may_press(false, true, false));
        assert!(!enter_may_press(true, true, true));
    }
}
