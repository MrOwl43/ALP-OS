<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0068: Replace a broken disk of a two-disk archive

- **Status:** Accepted (owner 2026-12-23, `docs/plans/replace-disk.md` section 7). The backend, the screens
  and "Go on with one hard disk for now" (second addendum) are built; T-MIRROR-02 on CI is still to come.
- **Date:** 2026-12-23
- **Changes:** ADR 0058 (closes "replacing a broken disk"), ADR 0063 ("never mounted read-write without a disk"),
  ADR 0065 ("cannot be replaced from the screen yet"); closes T82

## Decision

"Good" is the disk that is left, "old" the lost one, "new" the replacement.

1. **Three steps of btrfs, not `btrfs replace`:** `device add` new, `balance` every piece that has a copy on old, then
   `device remove` old. `btrfs replace` gives new the number and UUID of old, so old could be mixed in again when it is
   plugged in; it also refuses a smaller disk and cannot be paused.
2. **Good holds everything at any moment.** Each piece lacks one disk at most. Good alone opens if new dies half way.
3. **Old is never written to or opened again.** Encrypted, it is never unlocked. Not encrypted, old still
   says that it is a member. So at **every** opening, for ever after: every other partition with the pool's file system id
   is held open for ourselves (`O_EXCL`), so btrfs cannot open it; the kernel forgets every disk it knows
   (`scan --forget`) and is told of the members only; after the mount no other disk may be in use, or the pool is closed
   and it is tried again. A general device scan is never used: it takes the disk with the highest generation, and old has
   that when it was written to on another computer (seen: the newer files were gone). Old is not erased either: it may be
   the last rescue.
4. **New joins where the archive is opened.** With a disk missing the archive is open only to look, and a remount is
   refused while there is a log. So: new is erased and locked, the record is written, the archive is closed and opened.
   That mount is writable, and new joins before anything else can write. Every later start does the same, so a power cut
   needs no code of its own. If new is away or refuses, good opens to look only.
5. **Metadata moves first** (`-mdevid`, then `-ddevid`). Together, on small or full disks, metadata ran out of room and
   btrfs made the pool read-only. Free room is looked at before every start; without it ALP-OS waits and says so.
6. **A balance is never resumed here**, but forgotten and started again: resuming adds `usage=90` and would leave full
   pieces behind. The filter skips what was moved already.
7. **A piece that cannot be read** does not stop the rest: the next start begins below it. The replacement does not end
   until the file is gone; the state says `damaged`.
8. **Refused** when good is the one that missed the newest photos (`older_copy`), or when that is not known
   (`copy_unknown`): the note of ADR 0063 says which. Also when both disks are connected again (`connected_again`).
9. **A smaller new disk** is allowed when everything fits. The archive's largest size is then the smaller disk's. The API
   gives the size now, the size after and what is used, per disk and again with the confirmation.
10. **Keys** as for a second disk (ADR 0058 item 7), tried on good. New words that were begun but not confirmed need both
    disks, so the words that count are asked for. The `confirm` is good for this new disk **and** this broken one.
11. **The record** says `[adding] step = "replace"`. The second member is written as `replaced`, a name that no disk has:
    an older ALP-OS then sees a mirror with a disk missing and opens good, only to look.
12. **The end:** nothing is left on old, so it leaves; what was kept once becomes `raid1`; the archive is opened once more
    without `degraded`; then the record says `raid1`. If either disk missed writes, everything is read again first.
13. **No way back to one disk** during a replacement (`can_leave` false). If new fails, another one is chosen, or the
    archive goes on with good alone (second addendum).
14. **Good can miss writes too** (a loose cable), and then the newest files are on new only. Good is watched every 5 s like
    a disk of a mirror; copying stops at once, both disks are read and good gets what it missed, then copying goes on
    (state `repairing`). Until then nothing says that good has everything, and old is not taken out.
15. **A restore** takes the disks the archive's own newest superblock names (`dump-super -f`), so an old disk that is
    still connected is not taken for a member.

## What the kernel does (7.0.14, btrfs-progs 6.14)

- **New files are not on two disks from the first minute.** They first fill pieces that are half empty and shared with
  old, so they have one copy until that piece is moved. Hence "one full copy until it is done" (ADR 0058 item 3).
- `limit=10` in a balance also means "at least 10": it does nothing on an archive with fewer such pieces. `limit=..10`
  is right. Packing metadata on a full disk ended in ENOSPC and a read-only pool. Both were in ADR 0058's packing: it
  now packs data only.
- `device stats -z` is lost at a clean close when nothing else was written. The counters are now cleared, then a
  file time on the pool is changed and synced.
- `device usage --raw` still knows the size of a missing disk; `filesystem show` does not.

## Addendum: who has more is asked before both are mounted (2026-12-23)

While only one disk has everything (a second one joins, a broken one is replaced, or the archive goes back to one disk),
the first disk could drop out, take no more files, and look whole again after a restart: btrfs mounts it alone without
a word, and mounted together both disks say the same again. So before each such opening the superblocks of both are read
(`btrfs inspect-internal dump-super`), and the one with the lower generation missed something.

- The first is older: it is noted and repaired as after any drop (point 14), before anything else. If the note cannot be
  written, or the record cannot, the archive opens to look only, without new, so that the difference stays to be seen.
- On the way back to one disk that ends the way back: the record says again that new belongs to the archive. Until the
  archive was opened without new once, the first disk stays watched, a last time right before the archive closes: what
  waits is written out first, and if the answer is not known or cannot be noted, new stays.
- Once it was opened without new (`out` in the record), new is never asked or mixed in again, whatever it says of itself.
- On an unencrypted archive the btrfs mark of the disk that left is wiped only when that disk was read, has nothing more
  than the first, and no program uses it.

## Addendum: go on with one hard disk for now (2026-12-23)

The owner's choice for a two-disk archive with a broken or missing disk and no new one at hand. The person asks for it and
confirms with the ALP-OS Password (`POST archive/disk/alone`, with the disk that was meant). Also offered when new fails
during a replacement; new is then the disk that goes.

1. **Refused like a replacement** (point 8): only when good is known to have the newest photos.
2. **The record first, in one write:** good is the only member and `[adding] step = "alone"` names old. Then the archive is
   closed and opened. A power cut before the write leaves the two-disk archive as it was, one after it goes on alone. Old
   is never asked, opened or mixed in again (point 3); it comes back as a new, erased disk only. An older ALP-OS reads a
   mirror with a disk missing and opens good to look only.
3. **Phones back up again at once:** good is mounted writable with `degraded`. In the background everything becomes what a
   new one-disk archive has (files once, metadata twice), old's empty entry is removed, and the archive is opened once
   more without `degraded`. Then the record says `single` and "Add hard disk" works. Until then it is refused (`alone`).
4. **Metadata first and alone, only with room for it:** untouched room of 3 GiB (at most 3/10 of the disk) and the size of
   the metadata; then the files with the room of ADR 0058 (3 GiB, at most 1/10). In one go, as ADR 0058 had it, an almost
   full archive became read-only 12 times of 12. With this rule 18 of 18 stayed writable (1, 3 and 6 GB, up to 100000 small
   files, either disk lost). Two of them (1 GB, 100000 files) never had the room and waited. The same rule now holds for
   "Go back to one hard disk".
5. **A piece that cannot be read** stops the end, not the archive: the state says `damaged`, and there is no second copy.
6. **The words** say, before the password and while it runs, that there is one copy, and before it that old cannot come back.
7. **After a replacement that failed, new is asked once more.** Until the archive was opened without it, both good and new
   are written to, so good can still drop out last. Then the way of "Go back to one hard disk" holds: when good missed
   something, or that is not known, while it closes or at the next start, the replacement stays (`disk_add.behind`). Once
   opened without new, the record says `out` and new is never asked again. A mirror's old disk is never asked.
8. **Old plugged in again does not stop the end.** btrfs lists it by name as soon as it is there; only a disk that is
   really in use keeps its entry.
9. **The last opening is asked for until it came:** also when a job or an open file was in its way. One that does not make
   the archive writable is tried once an hour.

## Third addendum: going on without the newest files (2026-12-24)

The owner: when new dies before good was repaired, the archive may be used normally again, "yes, with a warning".

1. **Only for the disk with the newest files, and only while it is gone.** A second disk is joining or a broken one is
   being replaced, only new is missing, and good is older or that cannot be told. With new connected, good is repaired
   from it instead.
2. **The person says so:** `accept_loss` in `POST archive/disk/alone`, with the password. The screen says first that the
   newest photos are lost, that this cannot be undone, and that connecting new and restarting loses nothing.
3. **New is never asked again:** the record says `out` from the start, so new is not waited for, compared or repaired
   from, also when it comes back. The rest is the way of the second addendum.
4. **Only when good can be written to:** if it does not open writable, the record from before is written back and new is
   needed as before (`diskadd::lost`). Only after it opened is the note about the repair deleted.

## Limits

- **Good works hard:** everything on it is read and written once. If it fails meanwhile, old is the last rescue.
- A disk that is connected but only fails sometimes has to be unplugged before it can be replaced.
- If good counted checksum errors and nothing else, a replacement is refused too (`copy_unknown` or `older_copy`).
- A disk that dropped out less than 5 s before a power cut leaves no note (ADR 0063), so `older_copy` cannot see it.
- The compare needs both disks. If the first one drops out in the last seconds before a power cut, on the way back to
  one disk, and new is not connected at the next start, or cannot be unlocked or read, the archive goes on without what
  was written in those seconds. It is not kept closed for that: a new disk that fails is a reason to go back.
- The generation shows only a disk that stayed away. A single write that failed shows only in the counters, and a power
  cut right after it can lose those.
- **The first disk drops out while it has pieces that new does not have yet:** a new file is refused (seen on CI, kernel
  6.12). Why is not proven; T-MIRROR-02 prints what the kernel says.
- A write that only reached the log (`fsync`) in the seconds between a drop and a power cut does not raise the
  generation: both disks look the same, and btrfs takes the first one's log.
- **Good missed something and new dies before it was repaired:** the archive opens to look only, from good, until the
  person gives up what was written after good dropped out (third addendum).
- **Good took some writes and missed others:** it may not open at all without new, not even to look (seen once in
  `grow_loop`, kernel 6.12). Nothing is offered then; new has to come back. A power cut in the minute between the
  choice and the opening of such a disk leaves the choice written down.
- A mirror whose left disk misses the newest files (`older_copy`) still has no such way out: the other disk may only be
  unplugged. Not asked yet.
- If the system disk is lost during a replacement, the archive opens to look only on the new system. The same while it
  gets ready for one disk: until the end the archive itself still says that it has two.
- Going on alone on an almost full disk waits until files are deleted. New photos are saved meanwhile, with one copy.
- Old still opens with the password and words it had: format it before giving it away.

## Not chosen

- **Both disks connected:** safer for a disk that only warns, but another way through everything. Take it out first.
- **Go on alone without asking:** the person may only have to push a cable in, and old can never come back after it.

## Proven by

- `crates/alp-storage/tests/grow_loop.rs`, on real btrfs with files as disks: each disk lost in turn, a smaller new one,
  a log at the start, a pause, old plugged in again (not a byte of it changed), an almost full archive, random
  power cuts, a new disk that dies half way and another one after it, a damaged file on good, and an encrypted mirror.
  Going on alone: each disk lost in turn with the old one connected again, random power cuts, an almost full archive,
  a replacement that fails, an encrypted mirror, and a new disk added after it.
  Good that missed files goes on alone with everything from before.
- `tests/vm/t-mirror-02.sh` (CI group `installed-g`): the whole way through the API.
- Not proven: real disks and cables, terabytes, kernel 6.12 outside CI.
