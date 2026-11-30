<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0030 — A test-build boot entry for older Macs: the kernel's own initrd= path

- **Status:** proposed 2026-11-30 (test builds; a diagnosis aid until the
  field test on the MacBookPro8,1 confirms or rejects the cause)
- **Date:** 2026-11-30
- **Spec reference:** blocks 1 and 2 (UKI, dm-verity, A/B updates);
  ADRs 0003, 0026, 0028
- **Research:** `docs/research/macbook-uki-initrd-corrupt.md`

## Context

A 2011 MacBook Pro stops in every boot menu entry with "Initramfs
unpacking failed: ZSTD-compressed data is corrupt". The likely cause: the
UKI hands its initrd to the kernel through LoadFile2, and the kernel then
puts it anywhere in memory (above 4 GB on that machine), where old
firmware corrupts it. The kernel's own `initrd=` path prefers memory below
2 GB. No kernel command line option changes the LoadFile2 path.

## Decision

1. Every stick image (both profiles, `live` and `installed`) gets a third
   kind of boot menu entry, **"ALP-OS (older Macs)"**, listed after the
   normal entries; the default entry, its order and the 3 s menu stay as
   they were.
2. It starts **the same kernel, the same initrd bytes and the same command
   line** as the default UKI entry (root hash included), but as a plain
   EFI program with `initrd=`:
   - `/EFI/alp-os-mac/linux.efi`: the UKI's `.linux` section;
   - `/EFI/alp-os-mac/initrd`: its `.ucode` (if any, padded to 4 bytes)
     and `.initrd` sections, as systemd-stub joins them;
   - `/loader/entries/alp-os-older-macs.conf`: `efi` key (systemd-boot
     registers no LoadFile2 initrd for it), `options` = the default
     profile's `.cmdline` plus `initrd=\EFI\alp-os-mac\initrd`, no
     `sort-key` (so systemd-boot lists it after the UKI entries, which get
     `IMAGE_ID` as their sort key, and never picks it as the default).
3. **Where:** `image/older-macs/add-entry.py`, a mkosi post-output script
   (`image/mkosi.conf.d/a-older-macs.conf`). It is the first mkosi stage
   that sees the finished UKI (built after the root partition, because its
   command line carries the root hash); finalize scripts run before the
   UKI exists. It edits the written image's ESP with mtools (already
   pinned in `tests/ci/build-tools.lock` for `tools/update-files.sh`; no
   new package). mtools stamps files and folders with `SOURCE_DATE_EPOCH`
   (which mkosi passes to scripts; the script refuses to run without it),
   so two builds stay identical (checked locally with mtools 4.0.43: two
   runs a minute apart give the same bytes; CI's `just repro-check` covers
   the pinned 4.0.49).
4. **Updates (ADR 0026): the entry is not refreshed.** An update writes a
   new UKI to `alp-boot` (XBOOTLDR) and a new root to an update slot; it
   does not touch the ESP. The older-Macs entry keeps starting **the
   version the stick was written with**. That root is never written again
   on a stick (ADR 0026, decision 1), so the entry keeps working, but it
   starts the older version, like the written UKI that also stays in the
   menu. This is deliberate for a diagnosis aid; follow-up T-MAC-1 below.
5. **Installer (ADR 0028): the entry is not copied to the installed
   disk.** `crates/alp-installer/src/exec.rs` copies systemd-boot,
   `loader.conf` and the running UKI only. On an installed disk the
   second update can overwrite the root slot the installer wrote (the
   running version is protected, the other slot is reused), and the
   installed ESP's UKI is managed by sysupdate (`30-uki.transfer`), but
   nothing would remove or refresh the extra entry: after two updates it
   would point at a root that no longer exists and stop while starting.
   So the entry exists only on the stick, where it stays valid. The
   installer's choice of UKI (`pick_uki`, `EFI/Linux` only) and
   `tools/update-files.sh` (one UKI in `EFI/Linux`) do not see the new
   files (they are in `EFI/alp-os-mac`).

## Follow-up (T-MAC-1, after the Mac test)

- If the Mac starts with this entry: decide (owner) whether older Macs
  are supported in the product. If yes, the entry must become a proper
  part of updates and of the installed system: per-version files
  (`alp-os-mac_@v.efi`, `alp-os-mac_@v.initrd`, `alp-os-mac_@v.conf`) as
  extra sysupdate transfers next to `30-uki.transfer`, written to
  `alp-boot`, removed with their version, and copied by the installer for
  the running version (matched by `roothash=` like `pick_uki`). With
  Secure Boot (signed releases, ADR 0003) the separate initrd file is not
  covered by a signature, so that design needs its own security review.
- If it fails the same way: remove the entry and this ADR's files; the
  research document lists the next suspects.

## Consequences

- The stick's ESP holds the kernel and initrd twice (about 57 MB more on
  a 512 MB ESP with the current 56.7 MB UKI). A UKI larger than about
  half the ESP would make the build fail loudly ("disk full" from mcopy).
- The entry has none of systemd-stub's extras (PCR 11/12 measurements,
  `/.extra` files, ESP credentials and system extensions). ALP-OS uses
  none today; the index's TPM key is bound to PCR 7 only.
- The menu has four entries: the default, "safe graphics", "show start
  errors only", and "ALP-OS (older Macs)".
- Tests: `tests/vm/check-uki.py older-macs` (run by T-BOOT-01, both
  profiles) compares kernel, initrd and command line with the UKI byte for
  byte; T-BOOT-05 boots the entry (SandyBridge processor, USB stick, 6 GB
  memory) to `alp-healthy.target` and checks that the kernel reports the
  initrd below 2 GB.
