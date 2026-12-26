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
   A system in use loses a leftover mark at its next healthy start (`alp-healthy-report.service`): only when its own index
   was set up on that disk, so an install that never got that far keeps the mark. A failure there stops nothing.
3. **What the install reads from the stick is found before the first erase:** `loader.conf` and the start file with the
   running root hash, on the ESP or `alp-boot`. So are the running version and the identity and partition of an old
   archive's disks. The disks to erase are checked after that search, right before the erase.
4. **An install and an update never use the stick together.** alpd starts neither while the other runs. The installer
   takes the update lock each time it mounts the stick, never for the whole install: marking a new version good waits
   four minutes for that lock and restarts the computer when it does not get it. That marking also renames the start
   file, so the installer looks for it again when it copies.

## Evidence

- Linux 6.12 `drivers/mmc/core/bus.c`, `type_show`: `MMC`, `SD`, `SDIO`, `SDcombo`. The kernel's attribute list
  (`Documentation/driver-api/mmc/mmc-dev-attrs.rst`) does not mention `type`; udisks 2.10.1 uses the same values
  (`MMC_TYPE`) to name cards.
- `removable` cannot tell them apart: `drivers/mmc/core/block.c` leaves it off for both on purpose. eMMC boot areas
  cannot either: the kernel does not always show them.
- systemd 257 `udev-builtin-blkid.c`: when probing fails, no property is set, the partition's name included.
- Tried with util-linux 2.41.5 on a loop disk: a read-only mount of a partition mounted read-write fails (exit code 32);
  the other way round the mount succeeds, but read-only. `blkid -p` on a Btrfs partition with only its first superblock
  damaged finds the partition's name and no file system, exit code 0. `sfdisk --no-tell-kernel --part-label` works while
  another partition of the disk is mounted.

## Consequences

- Built-in eMMC that is big enough can now hold ALP-OS itself; before, it could only hold photos.
- An old removable MultiMediaCard (`MMC`, before SD cards) counts as built in. Safe, and very rare.
- One damaged block is enough to make a Btrfs partition look blank: blkid reads only the first superblock. A marked
  disk would then be offered, with the strong warning, if that happened to its index and to its photos, or to the index
  alone when the photos are on another disk. Removing the mark leaves only the time until the next healthy start.
- Removing the mark writes the partition table once on a running system, as every update in place does. Losing power in
  that very moment could damage the table.
- A photo disk (only `alp-data`) has the same weakness without any mark: with its first superblock damaged it is offered
  as "an unfinished ALP-OS photos disk", with the strong warning. Not changed here.
- Not tried on a real eMMC laptop.
- Changed 2026-12-24 (audit I2): the mark is no longer set by a second step after partitioning. `10-esp.conf` gives the
  ESP the mark as its label, so `systemd-repart` writes it with the table itself; the last step renames it to `esp`.
  A power cut in between no longer leaves a disk the installer refuses for good.
