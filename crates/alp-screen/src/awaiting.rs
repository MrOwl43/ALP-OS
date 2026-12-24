// SPDX-License-Identifier: AGPL-3.0-or-later
//! Finished work whose screens the owner has not approved in the clickable
//! demo yet. The code and its tests are in; the screen shows none of it
//! until its switch here is turned on.

/// "Replace a hard disk" and "Go on with one hard disk for now" (ADR 0068).
/// Off, a broken disk is only named, as before.
pub const REPLACE_DISK: bool = false;

/// Setup and Settings without a mouse: a focus on every page, Escape for
/// Back and Cancel (`keynav.rs`).
pub const KEYBOARD_WALK: bool = false;
