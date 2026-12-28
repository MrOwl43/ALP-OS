// SPDX-License-Identifier: AGPL-3.0-or-later
//! `alpd`: the ALP-OS daemon. For ALP-OS Live it serves the console API
//! (`/api/v1/live/...`, docs/plans/live-alpha-api.md) on two Unix sockets
//! under `/run/alp/api/` (`sockets.rs`, ADR 0040); loopback TCP only when
//! `ALP_CONSOLE_TCP` asks for it. The rest of the alpd API follows with
//! the installed system (spec Section 9, step 6).

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;

use alp_core::console::{Server, Surface};
use alp_core::live_api::Live;
use alp_core::sockets;

const UI_DIR: &str = "/usr/share/alp/ui";

fn main() {
    alp_live::hide::quiet_panics();
    // The unit's last word, after an alpd that ended in any way.
    if std::env::args_os().nth(1).is_some_and(|a| a == "go-on") {
        return alp_live::breather::let_go_of_old();
    }
    // Before the sockets: a second alpd would take them from the one that
    // runs (audit K010-06). Held until this one ends.
    let _only = sockets::only_one(std::path::Path::new(sockets::LOCK)).unwrap_or_else(|e| {
        eprintln!("alpd: another alpd runs, or its lock cannot be taken: {e}");
        std::process::exit(1);
    });
    let bind = |path: &str, group: &str| {
        sockets::bind_group(path, group).unwrap_or_else(|e| {
            eprintln!("alpd: cannot listen on {path}: {e}");
            std::process::exit(1);
        })
    };
    let console = bind(sockets::CONSOLE_SOCKET, sockets::CONSOLE_GROUP);
    let phone = bind(sockets::PHONE_SOCKET, sockets::PHONE_GROUP);
    let env_tcp = std::env::var("ALP_CONSOLE_TCP").ok();
    let tcp = env_tcp
        .as_deref()
        .map(|v| match sockets::tcp_addr(Some(v)) {
            Some(a) => TcpListener::bind(a).unwrap_or_else(|e| {
                eprintln!("alpd: cannot listen on {a}: {e}");
                std::process::exit(1);
            }),
            None => {
                eprintln!("alpd: ALP_CONSOLE_TCP must be a loopback address");
                std::process::exit(1);
            }
        });
    // A maintenance terminal of an earlier alpd ends before anything is
    // served (ADR 0043, review B1).
    alp_core::live_admin_shell::end_leftover();
    // So does a Terminal session of the limited user (ADR 0047).
    alp_core::live_user_shell::end_leftover();
    alp_core::live_terminal::end_leftover();
    alp_core::live_fileman::end_leftover();
    // Nobody has typed the Secret folder's password to this alpd (ADR 0037).
    // Beside the start: a folder that something still uses can take long, and
    // the screen must not wait (T28). Until then nobody opens it.
    let shut = alp_live::secret::keep_shut();
    std::thread::spawn(move || {
        let _shut = shut;
        if let Err(e) = alp_live::secret::shut() {
            eprintln!("alpd: the Secret folder is still open from before: {e}");
        }
    });
    let live = Live::new(alp_live::chain::Store::live());
    // Everything slow (hardware check, battery, TPM unlock) runs in the
    // background: the console answers at once (T28).
    // First: certificates and tokens made later carry the corrected time.
    live.clock_start();
    // The last known time, for a start with an empty clock (ADR 0024).
    std::thread::spawn(alp_live::clock::keep_saving);
    // Settings > Network: the kept settings, also after a change that was
    // not kept before a restart (ADR 0045).
    live.restore_network();
    // An installed Wi-Fi driver whose firmware was not mounted yet when the
    // kernel looked for it (ADR 0042).
    std::thread::spawn(alp_live::wifidriver::start_installed);
    live.watch_hardware();
    live.watch_space();
    live.watch_status();
    live.watch_display();
    live.watch_certificate();
    live.watch_immich();
    live.watch_tunnel();
    live.auto_unlock();
    // Settings > Advanced > Scheduled restart (ADR 0053): a transient timer,
    // whose alpctl proves it runs as root with this token.
    if let Err(e) = alp_live::reboot_schedule::root_token_init() {
        eprintln!("alpd: root token not made (scheduled restarts will ask for the password): {e}");
    }
    live.apply_reboot_schedule();
    live.watch_archive_disk();
    let server = Arc::new(Server {
        // ALP_UI_DIR: a UI checkout for development (`ui/`).
        ui_dir: std::env::var_os("ALP_UI_DIR").map_or_else(|| PathBuf::from(UI_DIR), PathBuf::from),
        api: Box::new(move |req| live.handle(req)),
    });
    eprintln!(
        "alpd {}: console on {}, phone on {}{}",
        env!("CARGO_PKG_VERSION"),
        sockets::CONSOLE_SOCKET,
        sockets::PHONE_SOCKET,
        env_tcp.map_or_else(String::new, |v| format!(", development TCP on {v}"))
    );
    let phone_server = Arc::clone(&server);
    std::thread::spawn(move || phone_server.run_unix(phone, Surface::Phone));
    if let Some(t) = tcp {
        let tcp_server = Arc::clone(&server);
        std::thread::spawn(move || tcp_server.run(t));
    }
    server.run_unix(console, Surface::Console);
}
