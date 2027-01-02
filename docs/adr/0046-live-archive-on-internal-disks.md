<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0046 — ALP-OS Live may keep the archive on the computer's own disks

- **Status:** Accepted 2026-12-15 (owner's OK, same day). Changes a project rule: since the 2026-10-19
  live-alpha decision ("internal disks stay read-only, always"), Live kept the archive only on a USB disk.
- **Date:** 2026-12-15
- **Branch:** `M/live-internal-archive`

## Context

The owner asked that Live accept the computer's own (built-in) drives as the archive disk: tests move to real
computers, and many have a free second drive inside. Until now Live:

- listed only USB disks as places for the archive (`archive::candidates`),
- refused to make a built-in disk writable (`archive::allow_write`: "internal disks are never written"),
- refused to create or recover an archive there, or to "Prepare" (erase) it.

Settings > Advanced > Disks can already format a built-in disk since 2026-12-12 (after warnings that name Windows or
macOS on it), and the 0.2.89 disk rule (`docs/PROGRESS.md`, `alp_hw::inspect::blockdev::os_policy`) says: no
operating system found: usable; Windows or macOS on the computer's own disk: refused in first setup.

## Decision

1. **Any disk but the one ALP-OS runs from** may hold the archive (`archive::place_allowed`,
   `disks::may_write`). The stick, and the disk the running system started from, are never listed and are checked
   again right before every write; when the stick is not found, nothing is written (fail closed).
2. **The computer's own disks only on a computer whose own disks show no other system** (`archive::own_disks_risk`).
   Every built-in disk is refused when any built-in disk has: an operating system's partition type (EFI, Microsoft
   reserved or recovery, Linux root, BIOS boot, MBR 0x27 or 0xEF), a system or a hibernated Windows found by the
   read-only look, a partition ALP-OS could not read, or a partition with another or no file system (BitLocker,
   VeraCrypt, LUKS, LVM, RAID, Btrfs, APFS, swap, ...). Reason: Windows' Fast Startup (on by default) keeps every
   built-in volume in its saved image, not only C:, so writing to a second built-in drive of a Windows computer can
   be undone or corrupted when Windows resumes. A disk with an operating system is refused whole, on USB disks too
   (unchanged).
3. **Create and recover on a built-in disk only where the list offers it.** Before anything is written (a repair of a
   dirty volume included), the chosen partition must have a usable verdict in `archive::candidates`, so a request that
   names a partition the screen would not offer is refused.
4. **"Prepare this disk" (erase) on a built-in disk only when it is blank**: no partition table and no file system,
   in udev's data and again on the disk itself (`blkid -p` must find nothing) right before the erase. USB disks keep
   their rule.
5. **Read-only protection stays.** At start every disk but the stick is still read-only (`protect-disks`); only the
   archive's one partition is made writable while the archive is open, as on a USB disk.
6. Built-in partitions are now looked at read-only (mounted `ro`, ext4 without journal replay) when the list of places
   is shown. This is safe because `protect-disks` has already made those disks read-only in the kernel. Before, they
   were never mounted.

## Risks (for the owner to accept)

- **Stricter than the 0.2.89 disk rule in one way.** A computer with Windows (or any other system, or an encrypted
  drive) on any of its own disks cannot use any of its own disks for the archive here, even a second, empty drive. A
  later version can relax this once Fast Startup and hibernation can be checked safely on every built-in disk.
- **Writing next to existing files.** On a computer with no other system, a built-in data partition (for example an
  NTFS drive moved from an old PC) can hold the archive folder next to the files already there. Nothing else on it is
  touched. Encryption there is refused (an encrypted archive needs an erased whole disk).
- **Laptops with one disk.** That disk normally holds an operating system, so it is refused, and the person still
  needs a USB disk.
- **A system ALP-OS does not recognise** whose partitions all look like plain data could be missed. Any partition it
  cannot read or name refuses all built-in disks.
- **The repair of a dirty volume** (`fsck.exfat -p`, `ntfsfix -d`) can run on a built-in data partition that is
  offered and chosen, as it does on USB disks today.
- **The disk cannot be unplugged** to move the archive to another computer; the recovery words still open it.
- **Some texts still speak of plugging in** ("Unplug it, plug it in again") where a built-in disk cannot be; and the
  screen does not yet say "This is the computer's own disk" in the list of places (the API now sends `internal`).
  Follow-up.

## Not changed

- The disk ALP-OS runs from and the start stick: never offered, never written.
- The installed system (ADR 0028) keeps its own pool rules.
- The Disks page class of a disk ("Internal disk", "External disk") and its Eject and Check actions.

## Changes

This changes the live-alpha decision of 2026-10-19 ("internal disks stay read-only, always") and the "External: the
only class Live ever writes" rule of ADR 0022, for the archive and "Prepare this disk" only.

## Tests

`archive::tests::the_archive_may_be_on_any_disk_but_the_system_disk` (the computer-wide rule) and the built-in cases
in `which_disks_may_be_prepared`. Not run here: a VM scenario with a second virtual disk as the archive place (no
`/dev/kvm` on the development Mac; CI).

## Addendum 2026-12-22: hot-plug ports

A SATA or NVMe disk on a hot-plug port counts as inside the computer, also when it stands in an eSATA
box: the kernel says "hot-plug" for many ordinary internal ports, so that flag alone cannot tell.
Only the removable flag, or another connection such as USB, makes a disk outside (`alp-hw`
`inspect/blockdev.rs` `disk`). The effect is on the careful side: Live never offers such a disk as an
outside one.

## Update 2026-12-30: disks that are not empty

Owner decision after field report 0.3.65: setup may erase a disk that is not empty, with the warning
and LAST CHANCE pages, except the start stick and the disk of the running system. From the stick, a built-in
disk with an old ALP-Archive can now be destroyed for a new one, also beside a disk with Windows: the
whole disk is erased and holds nothing Windows opens, and restoring that archive there was already
allowed. The rule for every other built-in disk beside Windows stays. An old ALP-OS that is not the
running one can be erased too, with its archive (ADR 0064, same date).

## Update 2027-01-02: a disk with nothing on it beside Windows or macOS

The rule keeps a built-in disk away from the archive because Windows or macOS may still hold a volume of
that disk in its saved state, and can write over what ALP-OS puts there. A disk without a partition table,
a file system and partitions has no volume to hold. Setup therefore offers such a disk (`bare` in the disk
list, `alp-installer` `view.rs`). A disk that is formatted but has no files stays refused, with its reason:
the other system knows that volume. An archive in a folder needs a volume, so its rule
(`own_disks_risk`) does not change.
