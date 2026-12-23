<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0063 — Repair a mirror after a disk dropped out while it was in use

- **Status:** Proposed 2026-12-23 (audit finding; the owner has not reviewed it).
- **Date:** 2026-12-23

## Context

A two-disk archive is Btrfs RAID1. When one disk vanishes while the pool is mounted read-write (a USB cable, a
bridge that resets), Btrfs goes on with the other. When the disk came back, the alert cleared, and nothing ever
copied what it had missed: the owner believed in a second copy that was not there.

Tried with btrfs-progs 6.17.1 and 6.14 (the image's) on kernel 7.0.14, and as a whole on the image's kernel 6.12
(T-MIRROR-01). Two dm devices, one switched to the `error` target:

- Writes go on, the mount stays read-write without `degraded`, `sync` succeeds. Only the disk's error counters show
  it. They are stored in the file system and were still not zero after a remount (58 before, 35 after).
- After a remount with both, one `btrfs scrub start -B` brought the stale disk up to date: superblocks, metadata and
  data ("super=2 verify=108 csum=25600", all corrected, exit code 0). A second scrub found nothing. Mounted alone,
  the once stale disk held every normal file written meanwhile.
- **Exit code 0 is not proof.** With a disk that refuses writes, scrub said "Corrected: 12848, Uncorrectable: 0"
  and returned 0, although no correction reached the disk; only the write counter grew. With the disk gone it
  returns 3.
- Files without copy-on-write (`chattr +C`) have no checksums. Scrub said "no errors found", the stale disk kept the
  old content, and after the remount 6 of 20 reads returned the **old** file.
- A running scrub makes `umount` fail (busy). SIGINT ends it at once and the unmount then works.

## Decision

1. **Note the drop durably, and which disk missed writes:** `/var/lib/alp/pool-repair` beside the pool record (temporary file, fsync, rename,
   folder fsync). Written when a mirror that was opened with every disk has a disk missing or any error counter above
   zero: checked at each open and every 5 s by the thread that already watches the archive's disk (sysfs only).
2. **Repair after the next open with every disk:** `alp-pool-repair.service` (wanted by the archive's unit, skipped
   without the note) scrubs the pool. The note goes, and the counters are cleared, only when scrub returned 0 **and**
   the write and flush counters did not grow. A failure is written into the note; a power cut leaves it.
3. **A unit, not a thread of alpd:** it does not delay the start or the state, and systemd stops it (SIGINT) before
   the archive closes (`PartOf=`, `After=`). Start over closes the pool itself, so closing stops the unit first.
4. **The alert stays until repaired** (`ALP-STO-001`): disk out (photos saved, without a second copy), back but needs a
   restart, being repaired, repair failed.
5. **No `chattr +C` for a new gallery database on a mirror.** It costs some speed; a wrong old page costs the gallery.

Unchanged: a pool with a disk missing is never mounted read-write.

## Which disk missed writes (2026-12-23, for ADR 0068)

The note is `needed` or `failed`, then the partition UUIDs of the disks that missed writes: gone while the pool was
written to, or with write, generation or checksum errors counted. `none`: only read errors, nobody missed anything.
`unknown`: it could not be told. A disk that drops out before the repair is done is added, so a disk that is **not**
named has everything. A note from before this (no name) gets the name when the disk is out or its counters say so.

## After an unclean stop (2026-12-23, owner: two-disk archives only)

A power cut, a crash or an empty battery can leave what was being written on one disk only, and the drop of a disk in the
last 5 s without a note (open point below). So both disks are compared after it.

- `/var/lib/alp/pool-open` is written, synced with its folder, before a mirror is mounted, and removed when it was
  closed. Still there at the next open: `/var/lib/alp/pool-unclean` is written. Opening with a disk missing writes nothing to the
  pool, so it leaves no `pool-open`; `pool-unclean` waits for both disks.
- The compare is the damage check (`poolcheck`, `alp-pool-check@.service`): one `btrfs scrub` that repairs from the good
  copy, begun at the next quiet moment, at idle priority, stopped for other work and "Stop", resumed over restarts.
- Any number of unclean stops is one compare. One that comes while it runs starts it over: files were written behind it.
- Not beside a repair (it waits for the note to go; a finished repair read both disks whole and settles this too) nor
  beside a second disk's copying. What it puts right makes no repair note, only a write that did not arrive does.
- The page "Check all files for damage" says why it runs (`archive.check.unclean_stop`).
- Not seen: an unclean stop of an archive that is then opened on another computer (restore), where nothing knows of it.

## Not chosen

- **Repair without a restart:** the mounted file system (and the LUKS mapping) still holds the vanished device; the disk
  returns as a new one. Closing and opening the pool under the gallery is a restart in all but name.
- **`btrfs balance` or `replace`:** rewrites everything, and is no better for files without checksums.
- **Resume a scrub that was cut off:** a new drop in between would leave the part already done stale again. A server
  that is turned off daily with very large disks may never finish; revisit then.

## Consequences and open points

- The repair reads both disks completely: hours on large disks, at idle priority.
- **Databases made before this change keep `+C`** until the photo service's next start with both disks: 0.3 copies the
  folder once then, also after a second disk joined later (ADR 0058, `immich::checksums_again`).
- A disk that drops out less than about 5 s before the whole machine loses power may leave neither a note nor
  counters; the compare after an unclean stop (above) puts the old copy right.
- A disk that keeps making errors is repaired at every start and the alert returns: it should be replaced.

## With 0.3 (2026-12-23)

- **A second disk that is still being added** (ADR 0058) misses writes in its own way: the record says one disk until
  the copy is done, and a disk that was away gets the damage check at the end. No repair note is made for it, and its
  counters are cleared before that check, so its old errors do not ask for a repair as well.
- **The monthly damage check never runs beside a repair**: it waits while there is a note (`check.repairing`), and a
  running one stops. It corrects checksum errors itself, so while one is unfinished only write errors make a note. Its
  counters are cleared when it is finished, after the last look for a drop.
