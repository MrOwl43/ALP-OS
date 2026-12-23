<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Stream A — Image and updates

## Plan: update files per product (2026-12-23, audit finding 11, ADR 0067)

- `ImageId=alp-os-live` in the Live profile; transfer definitions use `%M` for address and file name;
  `tools/update-files.sh` names the files after the image's own `IMAGE_ID`; the release job has
  `release_product` (installed or live); each profile has its own release name (`usr/lib/alp/release`).
- Tests: `tests/contracts/check-update-product.sh` (runs the publish job's own steps with stand-ins; `just check`
  and CI); CI group `installed-update` (T-UPD-01 to 05 with the installed version on a stick); T-UPD-02 offers a newer
  version of the other product in the same signed list (CI).
- Updates for installed computers: only planned, `docs/plans/installed-updates.md`.

## Plan: terminals in a window, Settings terminal as a limited user (2026-12-17, ADR 0047)

- Image: `alp-admin-shell@.service` (TTYPath=/dev/pts/%i, Type=exec) replaces the tty3 unit;
  sudo gets `/etc/security/access-sudo.conf`; new user `alp-user` (58415, sysusers), subuid/subgid
  200000:65536, `alp-user-shell@.service`, `user@58415.service.d`, `alp-user-prepare` (runs as the
  user: its own containers storage.conf), firewall rules for 58415 and its ids; VTE
  (`libvte-2.91-gtk4-0`) in the installed profile.
- alpd: `admin-shell/start {password, pts}` (pty check, no VT switch); new `live_user_shell.rs`
  and `user-shell/start|stop`, feature `user_shell`, 409 without the archive home; pool open
  binds `@apps/alp-user` at `/var/home/alp-user` and starts the user manager, close stops it first.
- Screen: `termwin.rs` (VTE panel on an overlay, drag, Hide, Close); pure helpers in the lib
  (`term.rs`: fdinfo tty-index, panel position) with unit tests.
- Tests: unit tests; `tests/ci/check-terminal.sh` (static); T-TERM-01 on a test pty (perl helper)
  plus the limited-user probe. VM tests CI only.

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
