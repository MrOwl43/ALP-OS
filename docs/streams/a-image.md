<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Stream A — Image and updates

## Plan: "ALP-OS (older Macs)" boot entry (field bug, 2026-11-30, ADR 0030)

- Research: `docs/research/macbook-uki-initrd-corrupt.md`.
- `image/older-macs/add-entry.py` (mkosi post-output script, set in
  `image/mkosi.conf.d/a-older-macs.conf`): UKI `.linux`/`.initrd`/`.cmdline`
  onto the ESP plus a Type #1 `efi` entry with `initrd=`; mtools (already
  pinned), `SOURCE_DATE_EPOCH` for reproducible file times.
- Tests: `tests/vm/check-uki.py older-macs` in T-BOOT-01 (byte-for-byte);
  new VM test T-BOOT-05 (boots the entry, initrd below 2 GB), in
  `test-vm-base` and `test-vm-installed`.
- Not refreshed by updates, not copied by the installer (ADR 0030,
  follow-up T-MAC-1 after the Mac test).

## Plan: ALP-OS Live hardware-test image (first deliverable, ADR 0006/0007)

- `crates/alp-hw/src/inspect.rs`: hardware detection and checks (std only).
- `crates/alpctl/src/live.rs`: `alpctl live report` (screen + file on the
  stick) and `alpctl live protect-disks`. New runtime dependency: `toml`
  (already pinned in the workspace) to read the hardware profile.
- Image: `image/mkosi.conf.d/a-live.conf`, `image/repart.d/30-live-report.conf`,
  units `alp-live-protect.service`, `alp-live-report.service`, udev rule
  `90-alp-live-protect.rules`; `just _stage` builds alpctl (musl) into
  `target/alp-image-tree`.
- Tests: unit tests (fake sysfs tree), VM scenario T-LIVE-01.
- VERIFY: kernel font and efifb in Debian's kernel config (done, ADR 0007);
  GPT basic-data type (done); `SecureBoot` efivar name (checked in the VM).

## Status

See `docs/PROGRESS.md`.

## Next

1. Owner tests the image on real laptops (`docs/LIVE_HWTEST.md`).
2. Fix what the reports show (drivers, detection gaps).
3. Then the full Live beta (kiosk, data pool on the stick, T-LIVE-01 grows).

## Open problems

- Cross-machine reproducibility (CI vs dev VM hashes differ): pinned tools tree.
