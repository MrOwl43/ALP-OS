# 0097 — Only a deleted archive is written over, and only when asked

- **Status:** accepted
- **Date:** 2026-12-28
- **Spec reference:** blocks 4, 7 and 10

## Context

"Destroy archive" took almost an hour on a big stick, also without
encryption. The archive's disk was only formatted, but the index of a stick
without a password was written over with zeros, and on a stick the index has
all the free room. The screen did not say so and offered no other way.
Any other disk could be written over too ("Secure format" under Technical
details), which can hold up an installation for hours.

## Decision

1. **The last screen asks how** (approved in demo 0.48). *Safe delete* writes
   over the archive's disks and an index without a password. *Quick delete*
   makes the disks new and empties the index. Nothing is chosen beforehand,
   and the slide opens only with a choice and both ticks. The screen says how
   long the safe way takes on these disks.
2. **No other disk has a choice.** Every other format is quick, so nobody
   waits for an overwrite. The API refuses `"mode": "secure"`.
3. **A reset that keeps the archive empties the index the quick way.** A kept
   encrypted archive never has its key in an index without a password
   (ADR 0041), so nothing that opens it stays behind. A kept archive that is
   not encrypted is open to whoever has its disk anyway; what recovery tools
   may still find on the stick then are thumbnails, the hash of the ALP-OS
   Password and the key of the settings backup on that disk. The same quick
   way is taken when the archive is to be erased but none of its disks is
   connected: its photos are then still on those disks.
4. **Keys go first in both ways.** An encrypted archive's key slots are
   destroyed before anything else.
5. **The safe way writes over the partitions, not the partition table.** The
   disk then still counts as the archive's after a power cut in these hours,
   and the delete can be started again. The quick format comes last, and not
   at all when a part could not be written over: a failing disk stays the
   archive's, so the delete can be tried again, also the quick way. When a
   safe delete stops between the disks and the stick, the next try still
   writes over the stick.
6. **What is zero already is not written.** A block is read first; where data
   follows data the reading is left out more and more often (up to 31 blocks),
   so a full disk is not read and written both. The disk is told to discard
   its blocks only after all of them were overwritten: discarded blocks read
   as zeros, so after a partly failed try the next one would skip them.
7. **The time is a guess and said as one.** A short read, half its speed for
   sticks, three quarters for spinning disks of 256 GB or more, never above
   200 MB/s, and at most 15 seconds of measuring. The running job shows the
   real speed.

## Consequences

- After a quick delete, photos of an archive that was not encrypted, and what
  the index held, can be found with recovery tools. The screen says it.
- On sticks and SSDs the spare blocks can keep old data after a safe delete
  too, so the screen says "very hard to bring back", never "impossible".
- An index with a password only loses its keys. If the power goes in that
  moment, the next setup writes over all of it before it goes on.
- T-SAFEDEL-01 (CI) checks on a virtual disk with two partitions, one of them
  encrypted, that no byte of the old data is left. T-LIVE-04 covers the index
  and T-SCREEN-04 the whole delete with two disks. How long it takes on real disks has not been measured.
