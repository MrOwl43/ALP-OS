<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0055: One disk keeps one copy; a second copy belongs on a second disk

- **Status:** Accepted 2026-12-22 (owner)
- **Date:** 2026-12-22
- **Changes:** spec block 4 (one disk: data `dup`), ADR 0028 item 4, ADR 0049 item 3

## Context

Until now an archive on one disk kept every file twice on that disk (Btrfs `dup`), so only half of it
was room. The owner decided on 2026-12-22 that the standard is one copy, that a second copy is what
the mirror on two disks is for, and that a person who sees only half of the disk free would not
understand why. It is better to bring people to connect two hard disks, one backing up the other.

## Decision

1. One disk: data `single`, metadata `dup`. Metadata is small and the whole file system hangs on it,
   so it stays twice.
2. Two disks stay as ADR 0049 has them: a second copy (`raid1`) by default, or all the space.
3. Only new archives. An archive made with `dup` is never converted or rebalanced: it opens, is
   restored and shows its true size as before.
4. The screens say it. Setup always asks "Add a second hard disk?" for a new archive of the full
   installation, also when no other disk is connected, recommends it and lets the person go on with
   one. "Ready to set up" and Settings, Backup Disk each have one quiet line. No repeated messages.
5. No switch for two copies on one disk.
6. Running from the USB stick, the way with the fewest questions, does not ask about a second disk by itself (owner). It asks the same
   question as the full installation where the person sets it up by hand (a tick box under "More options", there only
   when two empty disks can be used) or chose with "Find the best option for me".

## Consequences

- The monthly check finds a damaged file on one disk and cannot repair it. The alert says so and
  names two disks as the way that repairs.
- A broken disk loses the archive, as it did before.
- A second disk can be added later since ADR 0058. When this was decided it could not be; it takes: preparing
  the new disk like the first (partition, LUKS2 with the same keys and recovery slots), `btrfs device
  add`, a balance to `raid1` for data and metadata (it reads and writes the whole archive: hours to
  days for terabytes, so it has to be paused for other work and go on after a restart, like the
  damage check), a record that says "not mirrored yet" until it ends, and what happens when one disk
  is unplugged half way.
- An archive on two disks is restored by the full installation. The restore while running from the stick
  takes one disk only and says so when more are connected.
- The gallery's database on one disk is kept without checksums, as before; two disks have them.
