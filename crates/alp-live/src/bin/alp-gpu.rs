// SPDX-License-Identifier: AGPL-3.0-or-later
//! `alp-gpu boot`: gives an NVIDIA card its kernel driver at every start
//! (ADR 0060; `alp-gpu-boot.service`). A program of its own, so that the
//! start needs nothing else of ALP-OS for a picture.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["boot"] {
        std::process::exit(alp_live::gpu::boot::main());
    }
    eprintln!("usage: alp-gpu boot");
    std::process::exit(2);
}
