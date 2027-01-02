# Components

Every integrated component with its pinned version and license (spec Section 2.1).
Licenses are taken from each package's Debian copyright file or GitHub's license data.
"TBD" entries must be filled before the component ships in an image.

| Component | Version | Pinned how | License | Purpose |
|---|---|---|---|---|
| Debian | 13 "trixie" | snapshot.debian.org 20261016T023245Z | various (DFSG) | image base |
| Rust toolchain | 1.99.0 | `rust-toolchain.toml` | MIT / Apache-2.0 | build |
| mkosi | 26-3 (Ubuntu) | `tests/ci/build-tools.lock` | LGPL-2.1-or-later | image builder |
| cargo-deny | 0.20.2 | CI workflow | MIT / Apache-2.0 | CI dependency checks |
| cargo-audit | 0.22.2 | CI workflow | MIT / Apache-2.0 | CI advisory checks |
| ShellCheck | 0.11.0 | CI workflow; Ubuntu package on dev VM | GPL-3.0-or-later (Debian copyright) | shell script lint |
| systemd-repart, systemd-ukify | 259.5-0ubuntu3.4 | `tests/ci/build-tools.lock` | mainly LGPL-2.1-or-later, parts GPL-2.0-or-later (Debian copyright) | disk layout, UKI (build host) |
| erofs-utils | 1.9.1-1 | `tests/ci/build-tools.lock` | GPL-2.0-or-later / GPL-2.0-only; some files GPL-2.0 or Apache-2.0 (Debian copyright) | EROFS root (build host) |
| QEMU | 1:10.2.1+ds-1ubuntu3.2 | `tests/ci/build-tools.lock` | GPL-2.0 / LGPL-2 with additions (Debian copyright) | VM tests |
| OVMF (EDK II) | 2025.11-3ubuntu7.3 | `tests/ci/build-tools.lock` | BSD-2-Clause-Patent, BSD-3-Clause, OpenSSL and others (Debian copyright) | UEFI firmware for VM tests |
| actions/checkout | v7.0.1 | commit hash in workflows | MIT | CI |
| actions/upload-artifact | v7.0.2 | commit hash in workflows | MIT | CI |
| taiki-e/install-action | v2.87.28 | commit hash in workflows | Apache-2.0 (GitHub license data) | CI tool installs |
| zeroize (crate) | =1.9.1 | `Cargo.toml` workspace + `Cargo.lock` | Apache-2.0 OR MIT | zeroizing secrets (`alp-crypto`) |
| serde (crate) | =1.0.229 | `Cargo.toml` workspace + `Cargo.lock` | MIT OR Apache-2.0 | (de)serialization; test-only for now |
| toml (crate) | =1.1.8 | `Cargo.toml` workspace + `Cargo.lock` | MIT OR Apache-2.0 | test-only: error catalog check |
| python3-yaml | 6.0.3-1build1 | `tests/ci/build-tools.lock` | MIT (Debian copyright) | API contract check |
| iwd | 3.8-2 | snapshot.debian.org 20261016T023245Z | LGPL-2.1-or-later (Debian copyright) | Wi-Fi on Live (ADR 0008) |
| iw | 6.9-1 | snapshot | ISC (Debian copyright) | The report after a failed join: channel, signal, security (ADR 0093) |
| wireless-regdb | 2026.05.30-1~deb13u1 | snapshot | ISC (Debian copyright) | Wi-Fi regulatory channels |
| firmware-iwlwifi, -realtek, -mediatek, -atheros, -brcm80211 | 20250410-2 | snapshot (non-free-firmware) | redistributable non-free firmware (Debian copyright; not project code) | Wi-Fi and network chips (ADR 0008) |
| rEFInd | 0.14.2 | `tools/fetch-refind.sh` (SHA-256) | GPL-3.0-or-later with BSD parts (its `CREDITS` and `COPYING`, both in the image) | the boot menu (ADR 0065, 0108); changed by `tools/refind-label.py` |
| uefi (crate) | =0.42.0 | `crates/alp-start/Cargo.toml` + `Cargo.lock` | MIT OR Apache-2.0 | the two start programs (ADR 0090, 0108) |
| nftables, iproute2, systemd-timesyncd | 1.1.3-1, 6.15.0-1, 257.13-1~deb13u1 | snapshot | GPL-2.0 (nftables, iproute2), LGPL-2.1-or-later (systemd) | firewall, diagnostics, time |
| avahi-daemon, libavahi-core7, libavahi-common3, libdaemon0 | avahi 0.8-16, libdaemon0 0.14-7.1+b3 (CI build manifest, run 46550387340) | snapshot.debian.org 20261016T023245Z | avahi: LGPL-2.0-or-later; libdaemon: LGPL-2.1-or-later (copyright files of the Ubuntu 0.8 and 0.5 packages; check Debian's with the version) | mDNS: alparchive.local on the home network (ADR 0031) |
| Immich server | v3.3.3 (`ghcr.io/immich-app/immich-server`, index sha256:bae7664f…) | digest in `image/immich/images.lock` | AGPL-3.0 (GitHub license data) | photo service for phone backup (ADR 0015); the image bundles ffmpeg (GPL) and other packages: source offer via upstream, SBOM VERIFY |
| Immich Postgres | 14 with VectorChord 0.4.3 and pgvecto.rs 0.2.0 (`ghcr.io/immich-app/postgres`, index sha256:bcf63357…) | digest in `image/immich/images.lock` | PostgreSQL License; VectorChord AGPL-3.0 or ELv2 (VERIFY); pgvecto.rs Apache-2.0 (VERIFY) | Immich's database |
| valkey | 9.1.2 (`docker.io/valkey/valkey:9`, index sha256:c123e371…) | digest in `image/immich/images.lock` | BSD-3-Clause (VERIFY) | Immich's job queue ("redis") |
| podman, conmon, netavark, aardvark-dns | 5.4.2+ds1-2+b2, 2.1.12-4, 1.14.0-2, 1.14.0-3 | snapshot | Apache-2.0 (Debian copyright, VERIFY in the manifest) | rootless containers, Quadlet (ADR 0015) |
| crun, passt, catatonit | 1.21-1, 0.0~git20250503.587980c-2+deb13u1, 0.2.1-2+b14 | snapshot | crun GPL-2.0-or-later (libcrun LGPL-2.1-or-later); passt GPL-2.0-or-later AND BSD-3-Clause; catatonit GPL-2.0-or-later (all VERIFY, Debian copyright) | OCI runtime, pod network (pasta), pod init |
| uidmap, dbus-user-session | 1:4.17.4-2, Debian trixie (VERIFY) | snapshot | uidmap (shadow) BSD-3-Clause and GPL-2.0-or-later; dbus AFL-2.1 OR GPL-2.0-or-later (VERIFY) | rootless ID ranges, the immich user's D-Bus |
| nginx | 1.26.3-3+deb13u7 | snapshot | BSD-2-Clause (Debian copyright) | HTTPS proxy for the phone app, certificate page (ADR 0015) |
| openssl | 3.5.7 (Debian trixie, VERIFY in the manifest) | snapshot | Apache-2.0 | device CA and server certificate (`alp-live-tls`) |
| iroh, iroh-base, iroh-relay (crates) | =1.4.1 | `tunnel/Cargo.toml` + `tunnel/Cargo.lock` (own workspace) | MIT OR Apache-2.0; 11 dependencies under ISC, BSD-2/3-Clause, Zlib, CDLA-Permissive-2.0, each named in `tunnel/deny.toml` (owner decision 10, 2026-12-01) | remote access: alp-tunnel (ADR 0033); never linked into alpd |
| tokio (crate, tunnel workspace) | =1.54.1 | `tunnel/Cargo.toml` + lockfile | MIT | alp-tunnel's runtime (ADR 0033) |
| YuNet face detector | 2023mar (OpenCV Zoo) | size + SHA-256 in `image/faces/models.lock` (not in the image yet) | MIT (model card); training data WIDER FACE, CC BY-NC-ND 4.0 (VERIFY) | finds faces for People (ADR 0052) |
| AuraFace recognition model | v1, recognition file only (Hugging Face fal/AuraFace-v1) | size + SHA-256 in `image/faces/models.lock` (not in the image yet) | Apache-2.0 (model card); training set unnamed ("commercial dataset"); the repository's InsightFace files are research-only and not used | recognises faces for People (ADR 0052) |
| ONNX Runtime (libonnxruntime1.21) | 1.21.0+dfsg-1 (Debian trixie, VERIFY in the manifest) | snapshot | MIT | runs the face models (ADR 0052); not in the image yet |
| ort, ort-sys (crates) | =2.0.0-rc.13 | `Cargo.toml` workspace + `Cargo.lock` | MIT OR Apache-2.0; libloading ISC (deny.toml) | opens ONNX Runtime at run time (alp-faces, ADR 0052) |
| ONNX Runtime with WebGPU (`onnxruntime-webgpu`) | 1.27.0 | size + SHA-256 in `image/gpu/runtime.lock` | MIT; third-party notices in the image | runs smart search's picture model on a graphics card through Vulkan (ADR 0060) |
| NVIDIA open GPU kernel modules | 580.196.11 | git commit in `image/gpu/driver.lock` | MIT and GPL-2.0 (COPYING in the image) | kernel driver for NVIDIA cards, built into the installed image (ADR 0060) |
| NVIDIA driver package (**not in the image**) | 580.196.11 | SHA-256 in `image/gpu/driver.lock` | NVIDIA's licence for customer use; each computer downloads it after a person accepted | Vulkan libraries and firmware for NVIDIA cards (ADR 0060) |
| mesa-vulkan-drivers, libvulkan1 | Debian trixie (VERIFY in the manifest) | snapshot | MIT; libvulkan1 Apache-2.0 (Debian copyright, VERIFY) | Vulkan for AMD cards, and the loader (ADR 0060) |
| SigLIP2 picture models, 16-bit (**not in the image**) | onnx-community exports | size + SHA-256 in `crates/alp-ml/src/models.rs` | Apache-2.0 | smart search on a graphics card (ADR 0060) |
| zune-jpeg, zune-core (crates) | =0.5.17, 0.5.5 | `Cargo.toml` workspace + `Cargo.lock` | MIT OR Apache-2.0 OR Zlib | decodes photo previews for face detection (ADR 0052) |
| iroh-relay (program, tests only) | 1.4.1 | `cargo install --locked` in CI (T-REMOTE-01) | MIT OR Apache-2.0 | dev-mode relay for the remote-access test; not in the image |
| musl-tools | 1.2.5-3build1 | `tests/ci/build-tools.lock` | MIT | musl-gcc for alp-tunnel's static build (ring's C parts) |
| Inter (font) | 4.001 (git-66647c0bb), optical size fixed at 14 | `assets/fonts/Inter.ttf`, SHA-256 5dc65936f548f56a3c5d11bdeed2299730e3e6c03fee021140c1768bbd35466d; from `Inter[opsz,wght].ttf` of github.com/google/fonts, SHA-256 29160a80ff49ddcab2c97711247e08b1fab27a484a329ce8b813d820dc559031 | OFL-1.1 | text of the screen (ADR 0102); all 2849 characters |
| Fraunces (font) | 1.000 (b76b70a41), optical size 14, SOFT 0, WONK 0 | `assets/fonts/Fraunces.ttf`, SHA-256 63aaf5520872514093c1ee44697fd732ef2abbfe1176ae28154baa3fa84a15cf; from `Fraunces[SOFT,WONK,opsz,wght].ttf` of github.com/google/fonts, SHA-256 177ff6c0f14e5550a3c624247cd1189611d4eb65d000b14944c63d967958abbb | OFL-1.1 | titles of the screen (ADR 0102); all 624 characters |
