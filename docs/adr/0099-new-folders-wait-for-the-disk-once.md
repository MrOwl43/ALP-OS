<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# ADR 0099: An import's new folders wait for the disk once, and it reads while it writes

Status: accepted (2026-12-29, a report on 0.3.6: 245 photos from an SSD on USB to an encrypted archive on another SSD
took some minutes). Adds to ADR 0091.

## What was found

- ADR 0091 made the files wait for the disk once a group. **New folders still waited one by one**: before each got its
  name, everything on the archive's disks was synced, also what the photo service was writing just then. Photos of many
  months make several new folders each (camera, year, month, day).
- Each file was read from the source, reckoned (SHA-256), encrypted and written, and read back and reckoned again, one
  after the other on one processor.

## Decision

1. All folders that a group needs are made together, side by side in the import's own staging folder. The disk is waited
   for once, then each gets its name, a folder before those in it. The folders above are synced with the group's names,
   before any file is on a list. The order stays: contents, names, lists. Side by side and not inside each other: a
   power cut can leave a gocryptfs folder that can only be removed while it is empty, and what is left in staging must
   never stop the next import.
2. One thread reads and reckons while another writes.
3. The copies are read back by up to four threads. Every copy is still read back and compared before it gets a name;
   those that are right get theirs also when another one is not, or when the person stops meanwhile.

Not chosen: leaving out the reading back, or the waiting. The card may be emptied after an import.

## Measured

245 files of 4 MB in 80 months, gocryptfs on ext4 in a file, a machine with four processors:

| | before | now |
|---|---|---|
| nothing else writes | 7.3 s, 91 waits for the disk | 4.5 s, 4 waits |
| another program writes without a pause (three runs before, four after) | 94 to 162 s, of it 48 to 81 s in those waits | 14 to 55 s, of it 2 to 7 s |

That is a test machine. How long the reported import takes now, and how much of its time was this, only that computer
can say.
