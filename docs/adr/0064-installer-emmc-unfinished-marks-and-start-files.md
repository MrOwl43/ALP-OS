<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0064 — Installer: built-in eMMC, the "unfinished" mark, and checks before erasing

- **Status:** Proposed 2026-12-23 (audit findings 6, 7 and 13; the owner has not reviewed it).
- **Date:** 2026-12-23
- **Spec reference:** block 7; ADRs 0026, 0028, 0029, 0034

## Context

- lsblk says `mmc` for built-in eMMC and for memory cards, so eMMC was a "card": Windows on a small laptop's own disk
  could be erased after a warning, which first setup must refuse.
- The mark on a half-finished install is removed as the very last step. Cut the power right before it and the marked
  system works. "Nothing is encrypted" then no longer means "never used": open files are the default (ADR 0029).
- After an update in place the running start file is on the stick's `alp-boot`, not on its ESP (ADR 0026). The install
  noticed that only after erasing the disks.

## Decision

1. **A memory card is what the kernel calls one.** `/sys/block/<disk>/device/type` starts with `SD`. Every other
   `mmcblk` disk, also one whose type cannot be read, is the computer's own disk.
2. **A marked disk may be erased only while its `alp-index` and `alp-data` partitions are blank.** If udev cannot read a
   partition (an error, or two signatures), it has no label either, so the disk is not taken for an unfinished install.
3. **What the install reads from the stick is found before the first erase:** `loader.conf` and the start file with the
   running root hash, on the ESP or `alp-boot`. So are the running version and the identity and partition of an old
   archive's disks.

## Evidence

- Linux 6.12 `drivers/mmc/core/bus.c`, `type_show`: `MMC`, `SD`, `SDIO`, `SDcombo`. The kernel's attribute list
  (`Documentation/driver-api/mmc/mmc-dev-attrs.rst`) does not mention `type`; udisks 2.10.1 uses the same values
  (`MMC_TYPE`) to name cards.
- `removable` cannot tell them apart: `drivers/mmc/core/block.c` leaves it off for both on purpose. eMMC boot areas
  cannot either: the kernel does not always show them.
- systemd 257 `udev-builtin-blkid.c`: when probing fails, no property is set, the partition's name included.

## Consequences

- Built-in eMMC that is big enough can now hold ALP-OS itself; before, it could only hold photos.
- An old removable MultiMediaCard (`MMC`, before SD cards) counts as built in. Safe, and very rare.
- A Btrfs partition so damaged that nothing recognises it looks blank. With the mark still there, that disk would be
  offered, with the strong warning.
- Not tried on a real eMMC laptop.
