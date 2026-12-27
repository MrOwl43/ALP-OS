// SPDX-License-Identifier: AGPL-3.0-or-later
//! `alpctl`: CLI talking to `alpd` (placeholder until the `alpd` skeleton),
//! plus the ALP-OS Live commands (logic in the `alp-live` crate).

use alp_live::{archive, immich, index, live};

fn main() {
    alp_live::hide::quiet_panics();
    // An argument that is not text is an unknown one, not a crash.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let code = match args.as_slice() {
        ["live", "report"] => live::report(),
        ["live", "screen"] => live::screen(),
        ["live", "screen-back"] => live::screen_back(),
        ["live", "splash"] => live::splash(),
        ["live", "protect-disks"] => live::protect_disks(),
        ["live", "diag"] => live::diag(),
        ["live", "bootlog"] => live::boot_log(),
        ["live", "term-logs"] => live::term_logs(),
        ["live", "archive", rest @ ..] => archive::cli(rest),
        ["live", "index", rest @ ..] => index::cli(rest),
        ["live", "immich", rest @ ..] => immich::cli(rest),
        ["live", "pair", rest @ ..] => alp_live::pairing::cli(rest),
        ["live", "update", rest @ ..] => alp_live::update::cli(rest),
        // The scheduled restart's timer (ADR 0053).
        ["live", "power", rest @ ..] => alp_live::reboot_schedule::cli(rest),
        // Setup v3 (ADR 0034): only alpd starts it, in its own mount namespace.
        ["live", "target", rest @ ..] => alp_live::target::cli(rest),
        // Settings > Network at start (alp-network-config.service, ADR 0045).
        ["network", "write"] => network_write(),
        _ => {
            eprintln!(
                "usage: alpctl live report | screen | screen-back | splash | protect-disks | diag | bootlog | term-logs | archive … | index … | immich … | update … | power scheduled | target … | alpctl network write"
            );
            2
        }
    };
    std::process::exit(code);
}

/// Writes the stored network settings as systemd-networkd runtime files.
/// A stored file that cannot be read or is refused counts as the defaults
/// (automatic), so the computer still gets an address from the router.
fn network_write() -> i32 {
    use std::path::Path;
    let s = alp_network::load(Path::new(alp_network::STORED)).unwrap_or_else(|e| {
        eprintln!("alpctl: network settings not used (automatic instead): {e}");
        alp_network::Settings::default()
    });
    match alp_network::write(Path::new(alp_network::RUN_DIR), &s) {
        Ok(_) => 0,
        Err(e) => {
            eprintln!("alpctl: network settings not written: {e}");
            1
        }
    }
}
