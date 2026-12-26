<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0065 — A broken disk counts as lost, and a gallery restore survives a power cut

- **Status:** Proposed 2026-12-23 (audit findings 14, 15 and 19; the owner has not reviewed it).
- **Date:** 2026-12-23

## Part 1: a mirror opens without a disk that is connected but cannot be read

With a disk *missing* a two-disk archive opened read-only. With the same disk connected and broken it did not open at
all.

Tried with cryptsetup 2.7.5 and btrfs-progs 6.14 (the image's) on kernel 7.0.14, two dm devices, one switched to the
`error` target or overwritten:

| The disk | `blkid -p` | `cryptsetup open` |
|---|---|---|
| only I/O errors | exit 2, no word (**the same as empty**) | exit 1 |
| both LUKS2 headers gone | exit 2 | exit 1 |
| first header gone | finds LUKS2 | exit 0 (uses the second) |
| header fine, key slots unreadable | exit 2 | exit 1 |
| header and key slots fine, the rest unreadable | exit 2 | exit 0; `mount` then fails |
| wrong key, **or key slots overwritten** | finds LUKS2 | exit 2 |

**Decision.** A member counts as lost, like a missing one, when it does not show our header, when cryptsetup exits
with 1 or 4, or when the mount fails and its mapping shows no file system of ours. Then the rest is mounted
`degraded,ro,rescue=nologreplay`, if the profile can lose that many. Everything else is an error and never a reason to go on without a
disk: a refused key (2), out of memory (3), device in use (5). Exit 1 is cryptsetup's general failure, so a fault of
the computer itself can give it too; that one meets every disk, and with none left the open is refused. Opening never
formats a member, and the good disk stays byte for byte the same.

**Why `nologreplay`.** After a power cut Btrfs replays its log also at a read-only mount. Without one disk that commits
to the other one alone, for a missing disk as for a broken one. Measured on kernel 7.0.14, plain and LUKS, with 400
synced files, half of them still only in the log at the cut, one open without disk B, then both disks again:

| | Good disk | Both back | Disk B alone afterwards |
|---|---|---|---|
| `degraded,ro` | changed (generation 9 to 10) | error counters 0 | 303 (plain) and 258 (LUKS) of 400 files bad |
| with `rescue=nologreplay` | unchanged, log kept | log replayed on both, counters 0, scrub clean | 0 bad; disk A alone: 0 bad |

A scrub would have repaired the first row, but nothing asks for one: no counter rises and no repair note is made. The
option is in kernel 6.12, the image's (`fs/btrfs/super.c`, `disk-io.c`: allowed for read-only mounts only; the replay is
skipped). A file system without a log mounts with it as before, tried on 7.0.14.

What it costs: files synced in the last seconds before the cut (up to Btrfs's commit interval, 30 s) are not shown
while a disk is missing. They are not lost: the next start with both disks shows them. The screen does not say so.

**A disk that drops out while the archive is open, then a power cut.** The archive goes on read-write, so the disk does
miss files: after the restart with both, 199 of 400 were bad on it alone, with counters at 0 (they are stored only at a
commit). The repair note of ADR 0063 covers this: the scrub it starts corrected all of them. It does not when the cut
comes before alpd has looked (every 5 s): then there is no note, and the counters say nothing (open point of ADR 0063).

The broken disk's partition UUID is kept in `/run/alp/pool-broken`, so the screen names it as it names a missing one,
and no recovery words are read from it or changed without it. Every start looks at each disk anew: a loose cable is
cured by a restart. A pool opened without a disk needs no repair note (ADR 0063) for that: nothing is written, so the
absent disk misses nothing.

*Not chosen:* opening from one disk when the other refuses the key. It would help when only the key slots of one disk
were damaged, but to cryptsetup that is the same as a wrong key.

*A second disk that is still being added (ADR 0058)* follows the same rule: broken counts as away, the archive opens
read-only, and the person connects it or goes back to one disk. That way back writes to the first disk, which has
everything, so it replays its log then.

**Creating and adding.** Because `blkid` says the same for a dead disk and an empty one, a partition counts as empty
only when its first MiB can also be read. Without that nothing is formatted and no disk joins (`probe_sure`; used by
setup and by ADR 0058).

*Limits:* opening an old archive on a new system disk still needs every disk. A disk that answers so slowly that the
open passes three minutes still stops it. New photos are not saved until the broken disk is replaced (ADR 0068).

## Part 2: bringing back the gallery

ADR 0025 noted the restore *after* it made the database folder, and took that folder as "there is a database".

**Decision.**

1. A database is new while its folder is missing or empty. The backup is kept aside, then the note written, both synced
   with their folder, before Postgres first starts. If the note cannot be written, the photo service does not start.
2. While the note is there, each start of the photo service throws the database folder away and begins with a new one
   (not when Postgres runs already). Nothing can be in it: nobody can set the gallery up while a restore waits.
   While the archive is open without a disk neither the folder nor the note is touched: it cannot be written to, and
   the newest backup may be in the part that is not shown.
3. The note goes, synced, only when the restore is finished, given up after three tries, or refused by the person.
4. Kept backups (`backups/alp-kept/`) are never removed.
5. A backup counts as made (`backup-count`) when a new file with a final name is there and synced. Immich writes to
   `.tmp` and renames when `pg_dump` and `gzip` ended well. One already being written when the new one is asked for
   does not count: it lacks the newest photos. No file within 10 minutes: asked again.
6. A note whose backup is on this archive neither in `backups/` nor kept aside was made for another archive: this
   archive's newest one is noted instead (and asked about, if the archive is not encrypted).

| Power cut | At the next start |
|---|---|
| before or while the backup is kept aside; before the note | folder empty: all of it again |
| after the note, before Postgres starts | the note is there; the person's answer too |
| while Postgres makes its database (it could never start again) | thrown away, made again |
| while the person is asked | asked again; a "yes" already given stays |
| while Immich is in its restore mode (only alpd's memory had the sign-in, so it stayed there for ever) | thrown away, restored again |
| restored, but alpd has no key yet, or the note is still there | restored once more |
| after the note is gone | nothing: the gallery is back |

A first start with no restore waiting: ADR 0071.

If only alpd ends in the middle, its next try finds Immich in the restore mode and restarts the photo service, which
is the same as above.

T-IMMICH-03 cuts the power while a restore waits and again right after the note is gone. T-MIRROR-01 does it with a
filled log, opens without one disk and compares that disk's checksum.
