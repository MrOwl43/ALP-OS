// SPDX-License-Identifier: AGPL-3.0-or-later
//! The native local screen's logic-free core (ADR 0028 #5): alpd client,
//! state model and texts. The GTK app (`src/main.rs`, feature `gui`) only
//! draws what these give and sends the user's actions back to alpd.

pub mod about;
pub mod about_view;
pub mod api;
pub mod backup_status;
pub mod bootpage;
pub mod delete_wizard;
pub mod disk_cards;
pub mod diskadvice;
pub mod displaymodes;
pub mod export_view;
pub mod files_view;
pub mod firstscreen;
pub mod holdkey;
pub mod home_status;
pub mod home_view;
pub mod i18n;
pub mod icons;
pub mod import_view;
pub mod lock_view;
pub mod lockminimal;
pub mod meter;
pub mod model;
pub mod msgkind;
pub mod netset;
pub mod notes_view;
pub mod overload;
pub mod paging;
pub mod password_rules;
pub mod phones_tile;
pub mod privacy;
pub mod resetplan;
pub mod restore_view;
pub mod secretfolder;
pub mod set;
pub mod settings_privacy;
pub mod settings_tabs;
pub mod setupflow;
pub mod slide_alt;
pub mod start;
pub mod termwindow;
pub mod topbar_layout;
pub mod updatecheck;
pub mod webview;
