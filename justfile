# SPDX-License-Identifier: AGPL-3.0-or-later
# ALP-OS developer commands. Run `just` to list them.

out := justfile_directory() / "out"
image := out / "alp-os.raw"
# Immich images in the image build (ADR 0015): `ALP_IMMICH_IMPORT=0 just
# build-image` builds without them (no download; Immich cannot start).
export ALP_IMMICH_IMPORT := env_var_or_default("ALP_IMMICH_IMPORT", "1")
# Which image (image/mkosi.profiles): "live" (frozen at 0.2.7, Chromium kiosk)
# or "installed" (0.2.8, ADR 0028: native screen and the installer).
profile := env_var_or_default("ALP_PROFILE", "live")

default:
    @just --list

# Format check, lints and unit tests (same as CI)
check:
    cargo fmt --all --check
    tests/lib/locks.sh cargo cargo clippy --workspace --all-targets --locked -- -D warnings
    tests/lib/locks.sh cargo cargo test --workspace --locked
    shellcheck tests/vm/*.sh tests/ci/*.sh tests/contracts/*.sh tests/e2e/*.sh tests/lib/*.sh
    python3 -I tests/contracts/check-openapi.py api/*.openapi.yaml
    python3 -I tools/split-spec.py --check
    python3 -I tests/ui/check-i18n.py
    tests/contracts/check-install-layout.sh
    tests/contracts/check-update-version.sh
    tests/ci/check-refcell-if-let.sh
    tests/e2e/t-e2e-01.sh --self-test
    tests/ci/check-snapshot-epoch.sh image/mkosi.conf
    tests/ci/check-network.sh
    tests/ci/check-boot.sh
    python3 -I tests/lib/mdns-probe.py --self-test
    tools/refind-label.py --self-test
    ALP_LOCK_SKIP='^(qemu-system-x86(-hwe)?|qemu-utils(-hwe)?|ovmf|swtpm|socat|ffmpeg|libheif-examples|libheif-plugin-x265)$' tests/ci/check-build-tools.sh tests/ci/build-tools.lock

# Build the OS disk image into out/ and write out/SHA256SUMS
build-image: (_build out)
    @echo "Artifacts and hashes in {{out}}"

# Block 1 acceptance: two clean builds of this commit give identical hashes
repro-check:
    rm -rf {{out}}/repro-a {{out}}/repro-b
    just _build {{out}}/repro-a
    just _build {{out}}/repro-b
    diff -u {{out}}/repro-a/SHA256SUMS {{out}}/repro-b/SHA256SUMS
    @echo "PASS: two clean builds are identical"

_build dir: _stage
    mkdir -p {{dir}}
    # Each output directory has its own package cache, so repro builds start clean.
    # At most one image build at a time on this machine (tests/lib/locks.sh).
    tests/lib/locks.sh image-build mkosi -C image --profile={{profile}} --image-version="${ALP_IMAGE_VERSION:-$(tools/update-version.sh)}" --output-directory={{dir}} --package-cache-dir={{dir}}/pkgcache -f build
    tests/ci/check-start-file.sh {{dir}}/alp-os.raw
    # Hash only build artifacts (test results such as budget.json are not artifacts).
    cd {{dir}} && rm -f budget.json && find . -maxdepth 1 -type f ! -name SHA256SUMS -printf '%P\n' | LC_ALL=C sort | xargs sha256sum > SHA256SUMS

# Programs and data that go into the image (image/mkosi.conf.d/a-live.conf):
# alpctl and alpd as static musl binaries (ADR 0007), so they run on Debian
# trixie; the Live UI (ui/live, without the browser-only mock) for alpd.
_stage:
    CARGO_PROFILE_RELEASE_STRIP=symbols RUSTFLAGS="--remap-path-prefix={{justfile_directory()}}=/alp-os --remap-path-prefix=$HOME/.cargo=/cargo" \
        tests/lib/locks.sh cargo cargo build --release --locked --target x86_64-unknown-linux-musl -p alpctl -p alp-core -p alp-installer -p alp-live
    # The installed version's own programs (mkosi.profiles/installed): the
    # installer (static, like alpctl) and the native screen, built against
    # the image's own GTK in a pinned container (tools/build-screen.sh).
    rm -rf target/alp-installed-tree && mkdir -p target/alp-installed-tree
    if [ "{{profile}}" = installed ]; then \
        install -D -m 0755 target/x86_64-unknown-linux-musl/release/alp-installer target/alp-installed-tree/usr/bin/alp-installer && \
        mkdir -p target/alp-installed-tree/usr/lib/alp && cp -r --no-preserve=mode,ownership image/install-layout target/alp-installed-tree/usr/lib/alp/install-layout && \
        tools/build-screen.sh target/alp-screen && \
        install -D -m 0755 target/alp-screen/alp-screen target/alp-installed-tree/usr/lib/alp/alp-screen && \
        install -D -m 0644 target/alp-screen/libalp-scroll.so target/alp-installed-tree/usr/lib/alp/libalp-scroll.so && \
        install -D -m 0644 target/alp-screen/libalp-dialogs.so target/alp-installed-tree/usr/lib/alp/libalp-dialogs.so && \
        install -D -m 0644 target/alp-screen/libalp-files-end.so target/alp-installed-tree/usr/lib/alp/libalp-files-end.so && \
        {{just_executable()}} _stage-faces && \
        {{just_executable()}} _stage-ml && \
        {{just_executable()}} _stage-gpu; fi
    # The boot menu's rEFInd (ADR 0065; ALP_BOOT_MENU=classic: text menu).
    tools/fetch-refind.sh
    # What its ALP-OS icon starts: picks the way for this computer (ADR 0090).
    tools/build-start.sh
    rm -rf target/alp-image-tree
    install -D -m 0755 target/x86_64-unknown-linux-musl/release/alpctl target/alp-image-tree/usr/bin/alpctl
    install -D -m 0755 target/x86_64-unknown-linux-musl/release/alpd target/alp-image-tree/usr/bin/alpd
    # Remote access (ADR 0033): alp-tunnel from its own workspace (tunnel/,
    # own lockfile), static like alpd; never linked into alpd.
    cd tunnel && CARGO_PROFILE_RELEASE_STRIP=symbols RUSTFLAGS="--remap-path-prefix={{justfile_directory()}}=/alp-os --remap-path-prefix=$HOME/.cargo=/cargo" \
        ../tests/lib/locks.sh cargo cargo build --release --locked --target x86_64-unknown-linux-musl -p alp-tunnel
    install -D -m 0755 tunnel/target/x86_64-unknown-linux-musl/release/alp-tunnel target/alp-image-tree/usr/bin/alp-tunnel
    # Build number for About (owner, 2026-10-30): the commit and its date (not
    # the build time, so two builds of one commit stay identical).
    mkdir -p target/alp-image-tree/usr/lib/alp
    printf '%s %s\n' "$(git rev-parse --short=12 HEAD)$(git diff --quiet HEAD -- . ':!out' 2>/dev/null || echo -dirty)" "$(git log -1 --format=%cs)" >target/alp-image-tree/usr/lib/alp/build
    mkdir -p target/alp-image-tree/usr/share/alp/ui
    cp -r --no-preserve=mode,ownership ui/live target/alp-image-tree/usr/share/alp/ui/live
    rm -f target/alp-image-tree/usr/share/alp/ui/live/mock.js
    # The fonts of the screen (ADR 0102), with their licences; a missing one
    # stops the build.
    install -D -m 0644 -t target/alp-image-tree/usr/share/fonts/truetype/alp assets/fonts/Inter.ttf assets/fonts/Fraunces.ttf
    install -D -m 0644 -t target/alp-image-tree/usr/share/doc/alp/fonts assets/fonts/Inter-OFL.txt assets/fonts/Fraunces-OFL.txt
    install -D -m 0644 profiles/generic-x86_64.toml target/alp-image-tree/usr/share/alp/profiles/generic-x86_64.toml
    # The update key's public half (image/keys/README.md, ADR 0026) as the
    # keyring systemd-sysupdate checks signatures with; without the key an
    # empty keyring, which accepts nothing (and replaces the distribution
    # keys that systemd-container ships there).
    mkdir -p target/alp-image-tree/usr/lib/systemd
    if [ -f image/keys/update-signing.asc ]; then gpg --batch --no-options --dearmor <image/keys/update-signing.asc >target/alp-image-tree/usr/lib/systemd/import-pubring.gpg; else : >target/alp-image-tree/usr/lib/systemd/import-pubring.gpg; fi
    # ttyd for the Terminal (image/terminal/ttyd.lock): upstream's static
    # release, checksum-pinned (Debian trixie has no ttyd package).
    image/terminal/fetch.sh {{out}}/ttyd target/alp-image-tree
    # Immich's pinned container images (image/immich/images.lock, ADR 0015):
    # downloaded once into out/immich-images (every blob digest-checked; a
    # cache) and hard-linked into image/immich-images, where
    # image/immich/import.postinst reads them inside the mkosi build.
    rm -rf image/immich-images
    if [ "$ALP_IMMICH_IMPORT" != 0 ]; then image/immich/fetch.sh {{out}}/immich-images && { cp -al {{out}}/immich-images image/immich-images 2>/dev/null || { rm -rf image/immich-images && cp -r {{out}}/immich-images image/immich-images; }; }; fi

# Face recognition (ADR 0052; installed profile only, the native screen is
# its only page): alp-faces (built by tools/build-screen.sh for glibc), the
# two models checked against image/faces/models.lock (downloaded once into
# out/faces-models, a cache), its user and its units. Off on every box until
# the person turns it on; the timer has no [Install], alpd starts it.
_stage-faces:
    install -D -m 0755 target/alp-screen/alp-faces target/alp-installed-tree/usr/bin/alp-faces
    image/faces/fetch.sh {{out}}/faces-models
    install -d -m 0755 target/alp-installed-tree/usr/lib/alp/faces
    grep -v '^\s*#' image/faces/models.lock | while read -r f _; do if [ -n "$f" ]; then install -m 0644 "{{out}}/faces-models/$f" target/alp-installed-tree/usr/lib/alp/faces/; fi; done
    install -D -m 0644 image/faces/alp-faces.sysusers.conf target/alp-installed-tree/usr/lib/sysusers.d/alp-faces.conf
    install -D -m 0644 image/faces/alp-faces-sync.service target/alp-installed-tree/usr/lib/systemd/system/alp-faces-sync.service
    install -D -m 0644 image/faces/alp-faces-sync.timer target/alp-installed-tree/usr/lib/systemd/system/alp-faces-sync.timer

# Smart search (ADR 0056; installed profile only): alp-ml (built by
# tools/build-screen.sh for glibc), both models checked against
# image/ml/models.lock (cached in out/ml-models), its user and its unit (no
# [Install]: alpd starts it). The two models' tokenizer.json are the same
# file (pinned to one SHA-256): the medium one is a link to the small one's.
_stage-ml:
    install -D -m 0755 target/alp-screen/alp-ml target/alp-installed-tree/usr/bin/alp-ml
    image/ml/fetch.sh {{out}}/ml-models all
    rm -rf target/alp-installed-tree/usr/lib/alp/ml && install -d -m 0755 target/alp-installed-tree/usr/lib/alp/ml
    grep -v '^\s*#' image/ml/models.lock | while read -r _ f _; do if [ -n "$f" ]; then install -D -m 0644 "{{out}}/ml-models/$f" "target/alp-installed-tree/usr/lib/alp/ml/$f"; fi; done
    cd target/alp-installed-tree/usr/lib/alp/ml && if cmp -s siglip2-base-224/tokenizer.json siglip2-large-256/tokenizer.json; then ln -sf ../siglip2-base-224/tokenizer.json siglip2-large-256/tokenizer.json; fi
    install -D -m 0644 image/ml/alp-ml.sysusers.conf target/alp-installed-tree/usr/lib/sysusers.d/alp-ml.conf
    install -D -m 0644 image/ml/alp-ml.service target/alp-installed-tree/usr/lib/systemd/system/alp-ml.service

# Graphics cards for smart search (ADR 0060): the program that gives a card
# its driver at every start, NVIDIA's open kernel modules for the image's
# kernel (built once for each kernel and driver, kept in out/), and ONNX
# Runtime with Vulkan. The units and settings are in the profile's extra/.
_stage-gpu:
    #!/usr/bin/env bash
    set -euo pipefail
    install -D -m 0755 target/x86_64-unknown-linux-musl/release/alp-gpu target/alp-installed-tree/usr/bin/alp-gpu
    key=$(cat image/gpu/driver.lock image/gpu/build-modules.sh image/mkosi.conf | sha256sum | cut -c1-16)
    kept="{{out}}/gpu-modules/$key"
    if [[ ! -e $kept ]]; then
        mkdir -p "{{out}}/gpu-modules"
        image/gpu/build-modules.sh "$kept.$$"
        mv -T "$kept.$$" "$kept"
    fi
    cp -r --no-preserve=mode,ownership "$kept/." target/alp-installed-tree/
    image/gpu/fetch-runtime.sh "{{out}}/gpu-runtime" "{{out}}/gpu-runtime/files"
    for f in libonnxruntime.so.1.27.0 LICENSE ThirdPartyNotices.txt; do
        install -D -m 0644 "{{out}}/gpu-runtime/files/$f" "target/alp-installed-tree/usr/lib/alp/gpu/$f"
    done

# VM scenarios (docs/qa/live-alpha-test-plan.md): T-CORE (boot, verity, budget),
# T-BOOT-03 tampered root, T-LIVE-01 hardware report and read-only disks,
# T-LIVE-02 encrypted archive, T-BOOT-05 the "older Macs" boot entry
# (ADR 0030), T-API-01 console API, T-IMMICH-01 phone backup,
# T-UI-01 kiosk screen, T-UI-02 second start, T-PAIR-01 phone pairing, T-TERM-01 Terminal,
# T-NET-01 alparchive.local on the wire (mDNS from the home network only). ALP_QA_STRICT=1 turns skips into failures.
test-vm: test-vm-base test-vm-ui test-vm-immich test-vm-storage test-vm-update

# The same scenarios in three groups that each fit CI's hour (they run as
# parallel jobs there; owner, 2026-10-30).
test-vm-base:
    tests/vm/t-core.sh {{image}}
    tests/vm/t-boot-03.sh {{image}}
    tests/vm/t-live-01.sh {{image}}
    tests/vm/t-live-02.sh {{image}}
    tests/vm/t-wifi-01.sh {{image}}
    tests/vm/t-boot-05.sh {{image}}
    tests/vm/t-net-01.sh {{image}}

test-vm-ui:
    tests/vm/t-api-01.sh {{image}}
    tests/vm/t-ui-01.sh {{image}}
    tests/vm/t-ui-02.sh {{image}}
    tests/vm/t-pair-01.sh {{image}}
    tests/vm/t-term-01.sh {{image}}

# T-IMMICH-01 (with T-PAIR-02), T-IMMICH-02 (the gallery on a new stick),
# T-FORMAT-01 (the format test set) need the photo service; T-LIVE-03 does not.
test-vm-immich:
    tests/vm/t-immich-01.sh {{image}}
    tests/vm/t-immich-02.sh {{image}}
    tests/vm/t-format-01.sh {{image}}
    tests/vm/t-live-03.sh {{image}}

# Updates in place (ADR 0026): T-UPD-01 (the stick's layout) and T-UPD-02 (a
# full update: a second image of this commit with a higher version is built,
# offered as update files and started). Its own CI job: two image builds.
test-vm-update:
    tests/vm/t-upd-01.sh {{image}}
    ALP_IMAGE_VERSION=9.9.90 just _build {{out}}/next
    tests/vm/t-upd-02.sh {{image}} {{out}}/next/alp-os.raw 9.9.90

# The installed version (ALP_PROFILE=installed, 0.2.8): T-INST-01 installs
# onto a virtual disk next to a fake Windows disk that must stay untouched;
# T-INST-04: no encryption (Btrfs without LUKS, opened again on a new disk);
# T-BOOT-04: an older laptop's processor (SandyBridge);
# T-BOOT-05: the same through the "older Macs" boot entry (ADR 0030);
# T-BOOTMENU-02: the white menu on two screens, and its ALP-OS icon;
# T-SCREEN-02: Photos and Terminal three times each never take the screen
# down, and the text screen brings it back with s and Enter.
test-vm-installed:
    tests/vm/t-core.sh {{image}}
    tests/vm/t-bootmenu-02.sh {{image}}
    tests/vm/t-boot-04.sh {{image}}
    tests/vm/t-boot-05.sh {{image}}
    tests/vm/t-screen-01.sh {{image}}
    tests/vm/t-screen-02.sh {{image}}
    tests/vm/t-inst-01.sh {{image}}

# The rest of the installed version's scenarios on a runner of their own:
# with T-INST-01/02/04 passing, one group ran past the hour (CI 2026-12-01:
# 17 min build, 39 min of tests before T-IMMICH-03).
test-vm-installed-b:
    tests/vm/t-inst-02.sh {{image}}
    tests/vm/t-inst-04.sh {{image}}
    tests/vm/t-immich-03.sh {{image}}

# Setup v3 (ADR 0034) on a third runner (the two above are near the hour):
# T-INST-05 no password on one disk, a photos disk unplugged between plan
# and start; T-SCREEN-03 keeping the stick, open folder and encrypted pool;
# T-INST-06 the preparing helper killed in the middle, then resumed.
test-vm-installed-c:
    tests/vm/t-inst-05.sh {{image}}
    tests/vm/t-screen-03.sh {{image}}
    tests/vm/t-inst-06.sh {{image}}

# The first setup's second copy (owner 0.2.93): T-SCREEN-04, a two-disk
# mirror kept on the stick, on two runners of their own (installed-c is near
# the hour). installed-d: the encrypted half (A, A2, A3, C: restarted, a
# planned restart that opens the archive by itself (ADR 0053), Start over
# that erases; four boots).
test-vm-installed-d:
    tests/vm/t-screen-04.sh {{image}} enc

# installed-e: T-SCREEN-04's unencrypted half (B, B2, D: restarted, Start
# over that keeps the archive; three boots).
test-vm-installed-e:
    tests/vm/t-screen-04.sh {{image}} plain

# installed-f: T-MIRROR-01, a disk of a two-disk archive drops out and comes
# back (ADR 0067); three boots, on a runner of its own for the same reason.
test-vm-installed-f:
    tests/vm/t-mirror-01.sh {{image}}

# installed-g: T-MIRROR-02, a broken disk of a two-disk archive is replaced
# (ADR 0068), both are compared after a power cut, and a disk drops out while
# files are copied; six boots.
test-vm-installed-g:
    tests/vm/t-mirror-02.sh {{image}}

# installed-h: T-INST-07, ALP-OS is installed on the computer from a stick
# that has its archive open, and the archive comes along (ADR 0109); three boots.
test-vm-installed-h:
    tests/vm/t-inst-07.sh {{image}}

# T-LIVE-04 (reset, cancel, real wipe), T-LIVE-05 (T49 quick and secure
# format) and T-LIVE-06 (read-only Files): external disks, CI group `storage`.
test-vm-storage:
    tests/vm/t-live-04.sh {{image}}
    tests/vm/t-live-05.sh {{image}}
    tests/vm/t-live-06.sh {{image}}

# Remove image build output
clean-image:
    mkosi -C image --output-directory={{out}} clean

# T-E2E-01 beta gate (fails until the beta exists; not run on pull requests)
test-e2e image=(out / "alp-os.raw"):
    tests/e2e/t-e2e-01.sh {{image}}

# Live UI (docs/plans/live-ui-0.2.4.md): syntax, texts, and T-UI-SMOKE over the
# mock API in headless Chromium (needs the playwright package; CI job "ui").
# Remote access (ADR 0033): the tunnel's own workspace (tunnel/): format,
# lint, tests, licences and advisories (cargo-deny reads tunnel/deny.toml).
tunnel-check:
    cd tunnel && cargo fmt --all --check
    cd tunnel && ../tests/lib/locks.sh cargo cargo clippy --workspace --all-targets --locked -- -D warnings
    cd tunnel && ../tests/lib/locks.sh cargo cargo test --workspace --locked
    cd tunnel && cargo deny check

check-ui:
    for f in ui/live/*.js; do node --check "$f"; done
    python3 -I tests/ui/check-i18n.py
    node tests/ui/smoke.mjs
