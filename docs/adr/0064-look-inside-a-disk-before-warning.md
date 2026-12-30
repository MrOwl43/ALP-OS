<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0064 — The disk list looks inside partitions before it warns

- **Status:** Accepted 2026-12-24 (owner rule, field report 0.3.1)
- **Changes:** ADR 0011 (Microsoft reserved partition meant Windows), blockdev contents
- **Spec reference:** block 7 (installer, disk plan)

## Context

An SSD that Windows had formatted for files (GPT: Microsoft reserved partition + NTFS, no
files) was greyed out in setup as a Windows disk. The owner's rule: only a disk holding an
operating system may be blocked; any other disk can be erased, with the warnings only if
something is found on it, and none if it holds no files.

## Decision

1. `alp-installer` looks inside every NTFS, exFAT, FAT and ext4 partition of every disk that is
   not in use and is not the start stick (`look.rs`): `timeout 20 mount -o
   ro,nosuid,nodev,noexec,nosymfollow` (ext4 also `noload`), read the top folder, unmount
   (`umount -l` if a plain unmount fails; leftovers are unmounted at the next start).
   `install` looks again before writing, and any difference stops it (`ALP-INST-401`).
2. A partition is **empty** when its top folder holds only: `System Volume Information`,
   `.fseventsd`, `.Spotlight-V100`, and `$RECYCLE.BIN`, `.Trashes`, `.Trash-*`, `lost+found`
   while they hold nothing but folders and `desktop.ini`. More than 256 names: files.
   `System Volume Information` may hold restore points; it counts as the file system's own.
3. A volume not closed cleanly (ext4 journal pending, exFAT or FAT dirty bit, ntfs3 `volinfo`
   dirty, or the flag unreadable) is never empty: what a read-only mount shows may be old.
4. `Windows\System32` (any case) means Windows, `etc/os-release` or `usr/lib/os-release`
   (no link followed) another system; that disk keeps the system rules.
5. The Microsoft reserved partition alone no longer means Windows when the disk has no EFI
   system or recovery partition and every other partition was looked at and holds no system.
   Then the reserved partition is not listed as contents.
   **A disk plugged in from outside (field report 0.3.3):** an EFI system or recovery partition
   alone is no Windows either (they stay behind when Windows is erased, and a Mac makes an EFI
   partition on every disk). If every partition was looked at and none holds a system, the disk
   has none; exFAT that could not be looked at counts as files, never as a system. Files left in
   the small partitions still get the file warnings. A disk inside the computer keeps the
   stricter rule: its EFI partition may start the Windows on another disk.
   And a disk plugged in from outside that does hold (or may hold) Windows or macOS is no longer
   greyed on the archive page: it is offered with "Delete Windows and use" and the whole delete
   wizard (popup, STOP, LAST CHANCE), in a full install and in Live (owner 2026-12-24).
6. Every doubt goes the safe way: a look that fails or times out counts as files, and keeps a
   disk with the reserved partition a Windows disk. alpd refuses `install/disks` while an
   install runs.

## Consequences

- A disk with no files is offered without the warnings; the summary still names it.
- A copy of `C:\` on a data disk (with `Windows\System32`) is treated as Windows and blocked.
- Open, on real hardware: ntfs3 read-only mount of a hibernated or dirty volume; that ntfs3
  hides `$MFT` and the other system files at the top (`showmeta` off).

## Update 2026-12-24: destroying an old archive in setup

Owner report 0.3.3: a disk with an old ALP-Archive could only be restored in setup, never used again. The archive step of
Full install and of Live now offers "Destroy ALP-Archive" beside "Restore", with the same three warnings as deleting
Windows. The installer refuses such a disk unless its own name comes with `--destroy-archive`, so a plan that picks it by
mistake stops. Portable and Restore do not offer it.

## Update 2026-12-30: disks that are not empty

Owner decision after field report 0.3.65: setup may erase a disk that is not empty, with the warning
and LAST CHANCE pages, except the start stick and the disk of the running system. "Destroy
ALP-Archive" is now also offered for a built-in disk in the step that picks the disk for ALP-OS, and
for a built-in disk while running from the stick. A full install also offers to delete Windows or macOS
on a built-in disk for the archive. `--delete-os` and `--destroy-archive` may be given once per disk;
a disk that is not named is still refused.

An old ALP-OS that is not the running one may be erased the same way: its disk is named with
`--delete-os` and the red pages name the old system and its archive. Refused as before: the disk of the
running system, the start stick, the archive in use, and every ALP-OS disk when it is not certain which
one is running (for example two with the same ids).
