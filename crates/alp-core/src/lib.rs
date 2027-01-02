// SPDX-License-Identifier: AGPL-3.0-or-later
//! ALP-OS daemon (alpd): event loop, API server, orchestration glue.
//!
//! Today: the contracts in [`state`] (ADR 0004) and, for ALP-OS Live, the
//! console listener ([`console`]) with the live API ([`live_api`]).

/// No secret in a log (ADR 0062), for the installer too.
pub use alp_live::hide;

mod board;
pub mod console;
pub mod firstboot;
pub mod live_admin_shell;
pub mod live_api;
pub mod live_faces;
pub mod live_fileman;
pub mod live_files;
pub mod live_finder;
pub mod live_heat;
pub mod live_install;
pub mod live_media;
pub mod live_ml;
pub mod live_pty;
mod live_room;
pub mod live_secret;
pub mod live_target;
pub mod live_terminal;
pub mod live_tunnel;
pub mod live_user_shell;
pub mod live_wall;
pub mod sockets;
pub mod state;
