<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0046 — ALP-OS Live may keep the archive on the computer's own disks

- **Status:** Proposed 2026-12-15. Waits for the owner's OK. Changes a project rule: since the 2026-10-19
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

1. **Any disk but the one ALP-OS runs from** may hold the archive (`archive::place_allowed`). The stick, and the disk
   the running system started from, are never listed and are checked again right before every write.
2. **A disk with an operating system on it is refused whole**, on a built-in disk as on a USB disk (unchanged
   verdicts: OS partition types, a Windows or Linux system found by the read-only look, hibernated Windows,
   BitLocker). So Windows or macOS on a built-in disk stays refused in first setup, and so does Linux.
3. **"Prepare this disk" (erase) on a built-in disk only when it is plainly empty**: every partition FAT32 or with no
   file system at all. Anything ALP-OS cannot look inside (encrypted Linux, RAID, LVM, a damaged or unrepairable
   volume) may be another system's data, so it is not erased there. USB disks keep their rule.
4. **Read-only protection stays.** At start every disk but the stick is still read-only (`protect-disks`); only the
   archive's one partition is made writable while the archive is open, as on a USB disk.
5. Built-in disks are now looked at read-only (mounted `ro`, ext4 without journal replay) when the list of places is
   shown, to see what is on them. Before, they were never mounted.

## Risks (for the owner to accept)

- **Writing to a disk that holds another system's data.** A built-in data partition (for example a second NTFS drive
  of a Windows computer) can now hold the archive folder next to the files already there. The archive is only a
  folder; nothing else is touched, but Windows can see, change or delete that folder when the computer starts
  Windows. Encryption on such a place is refused already (an encrypted archive needs an erased whole disk).
- **Laptops with one disk.** That disk normally holds Windows or macOS, so it is refused, and the person still needs a
  USB disk. If the one disk holds Linux it is refused too. Only an empty or data-only disk can be used.
- **An operating system that ALP-OS does not recognise** on a built-in disk could look like "only files". The
  read-only look recognises Windows, macOS and common Linux layouts by partition types and system folders; a rare
  system could be missed. It would still not be erased unless every partition is FAT32 or empty.
- **The repair of a dirty volume** (`fsck.exfat -p`, `ntfsfix -d`) can now run on a built-in data partition when it
  is chosen as the archive place, as it does on USB disks today.
- **The disk cannot be unplugged to move the archive** to another computer; the archive stays readable from Live on
  this computer, and its recovery words still open it.

## Not changed

- The disk ALP-OS runs from and the start stick: never offered, never written.
- The installed system (ADR 0028) keeps its own pool rules.
- The Disks page class of a disk ("Internal disk", "External disk") and its Eject and Check actions.

## Tests

`archive::tests::the_archive_may_be_on_any_disk_but_the_system_disk` and the built-in cases in
`which_disks_may_be_prepared`. Not run here: a VM scenario with a second virtual disk as the archive place (no
`/dev/kvm` on the development Mac; CI).
