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
`degraded,ro`, if the profile can lose that many. Everything else is an error and never a reason to go on without a
disk: a refused key (2), out of memory (3), device in use (5). Opening never formats a member. With the real kernel,
the good disk was byte for byte the same after each of these opens (closed properly before; after a power cut Btrfs
replays its log at a read-only mount too, as it did before this change).

The broken disk's partition UUID is kept in `/run/alp/pool-broken`, so the screen names it as it names a missing one,
and no recovery words are read from it or changed without it. Every start looks at each disk anew: a loose cable is
cured by a restart. The repair note (ADR 0063) is not needed for this, because a pool opened without a disk is
read-only and that disk misses nothing.

*Not chosen:* opening from one disk when the other refuses the key. It would help when only the key slots of one disk
were damaged, but to cryptsetup that is the same as a wrong key.

*Limits:* opening an old archive on a new system disk still needs every disk. A disk that answers so slowly that the
open passes three minutes still stops it. A broken disk cannot be replaced from the screen yet, so new photos are
not saved until then.

## Part 2: bringing back the gallery

ADR 0025 noted the restore *after* it made the database folder, and took that folder as "there is a database".

**Decision.**

1. A database is new while its folder is missing or empty. The backup is kept aside, then the note written, both synced
   with their folder, before Postgres first starts. If the note cannot be written, the photo service does not start.
2. While the note is there, each start of the photo service throws the database folder away and begins with a new one
   (not when Postgres runs already). Nothing can be in it: nobody can set the gallery up while a restore waits.
3. The note goes, synced, only when the restore is finished, given up after three tries, or refused by the person.
4. Kept backups (`backups/alp-kept/`) are never removed.
5. A backup counts as made (`backup-count`) when a new file with a final name is there and synced. Immich writes to
   `.tmp` and renames when `pg_dump` and `gzip` ended well. No file within 10 minutes: asked again.

| Power cut | At the next start |
|---|---|
| before or while the backup is kept aside; before the note | folder empty: all of it again |
| after the note, before Postgres starts | the note is there; the person's answer too |
| while Postgres makes its database (it could never start again) | thrown away, made again |
| while the person is asked | asked again; a "yes" already given stays |
| while Immich is in its restore mode (only alpd's memory had the sign-in, so it stayed there for ever) | thrown away, restored again |
| restored, but alpd has no key yet, or the note is still there | restored once more |
| after the note is gone | nothing: the gallery is back |

If only alpd ends in the middle, its next try finds Immich in the restore mode and restarts the photo service, which
is the same as above.
