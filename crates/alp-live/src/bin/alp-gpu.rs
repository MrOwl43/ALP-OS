// SPDX-License-Identifier: AGPL-3.0-or-later
//! `alp-gpu boot`: gives an NVIDIA card its kernel driver at every start;
//! `alp-gpu stop`: notes that the computer was switched off properly
//! (ADR 0060; `alp-gpu-boot.service`). A program of its own, so that the
//! start needs nothing else of ALP-OS for a picture.

fn main() {
    // An argument that is not text is an unknown one, not a crash.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if args == ["boot"] {
        std::process::exit(alp_live::gpu::boot::main());
    }
    if args == ["stop"] {
        std::process::exit(alp_live::gpu::boot::stop());
    }
    eprintln!("usage: alp-gpu boot|stop");
    std::process::exit(2);
}
