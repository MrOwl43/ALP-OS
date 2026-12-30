<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0049 — An archive on two disks: a second copy by default, or all the space

- **Status:** Accepted 2026-12-21 (owner)
- **Date:** 2026-12-21
- **Changes:** spec block 4 ("two or more disks: RAID1; `single` only by an explicit advanced
  setting"), for the two-disk case only

## Context

The 0.3 design lets the ALP-Archive use up to two disks. The owner first asked for "one big
storage" (2026-12-18). The 0.2.93 work already offers "Keep a second copy on another disk" (Btrfs
`raid1`, off by default). On 2026-12-21 the owner decided: offer both, and a second copy is the
standard.

## Decision

1. Two disks default to a **second copy**: data and metadata `raid1` (`ProfileChoice::Auto`).
   The archive survives one broken disk.
2. **"Use all the space"** is the other choice (`ProfileChoice::AllSpace`; `install/plan` and
   `install/start` with `"space": "all"`, `alp-installer --all-space`): data `single` over both
   disks, metadata `raid1`. It holds about as much as both disks together.
3. More than two disks with "all the space" are refused (the archive uses at most two disks).
   With one disk it is the normal one-disk layout (since ADR 0055: data `single`, metadata `dup`).
4. A missing disk of an "all the space" archive makes the whole archive refuse to open
   (`can_lose() = 0`): no partial or read-only open with files missing. The person is asked to
   connect the disk again.

## Consequences

- If one disk of an "all the space" archive breaks, the files whose blocks were on it are lost.
  The setup screen must say so in its "?" text, and the choice goes into the clickable demo for
  the owner's approval before it is wired on the screen.
- Btrfs places new data on the disk with the most free space; it does not fill disk 1 first.
  The total is the same.
- The capacity shown before setup sums both disks and leaves out the small mirrored metadata, so
  it is slightly optimistic.

## Update 2026-12-30: disks that are not empty

Owner decision after field report 0.3.65: setup may erase a disk that is not empty, with the warning
and LAST CHANCE pages, except the start stick and the disk of the running system. "Add a second hard
disk?" listed empty disks only and now lists every disk the archive can use, empty ones first. A disk
that is not empty says what is on it and is picked only through the delete pages. The first disk and
the disk of ALP-OS stay out. A USB stick and a memory card stay
out; a hard disk or SSD on USB may be used (owner, the same day; how it is told apart: ADR 0058).
"The disk of ALP-OS" is the running one: an old ALP-OS on another disk can be erased (ADR 0064, same date).
