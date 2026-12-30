<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0058: Add a second hard disk later, in Settings

- **Status:** Accepted for 0.3 (owner 2026-12-22: "add a backup disk in the settings after that",
  "put everything into 0.3"). Encrypted archives: unverified on real dm-crypt until
  `docs/qa/0.3-add-disk-tests.md` 1 to 4 pass
- **Date:** 2026-12-22
- **Changes:** ADR 0055, consequence "a second disk cannot be added later"; closes T82 except
  replacing a broken disk (ADR 0068)

## Context

An archive on one disk keeps one copy (ADR 0055) and the screens advise a second disk. Until now a
second disk could be chosen only when the archive was made. Archives hold hundreds of gigabytes to
terabytes, so a copy takes hours to days, on a computer that people use, turn off and unplug.

## Decision

1. **The archive grows; it is not copied to another place.** The new disk joins the archive's own
   Btrfs file system (`btrfs device add`), then `btrfs balance` converts data and metadata to
   `raid1`. The result is the same mirror that setup makes on two disks (ADR 0049).
   Not chosen: a second file system kept in step by copying (files changed meanwhile, two states to
   explain, nothing repairs itself), and making a new two-disk archive and moving everything (needs
   a third place).
2. **The first disk holds everything at any moment.** `device add` moves nothing. The conversion
   writes a piece to both disks before it lets go of the old one, and while a conversion runs or is
   paused, new files go to both. A conversion that ended with an error is forgotten by btrfs, and new
   files could then go to the new disk alone, so ALP-OS always starts another one and pauses it.
   So a power cut, a broken or an unplugged new disk never costs a file.
3. **One full copy until it is done, and the screens say so.** The record keeps saying `single`; the
   page names the disk that has the full copy. Only when nothing is kept once any more does the
   record say `raid1`.
4. **Which archives.** One disk, encrypted or not, open and with its disk connected. An older archive
   that keeps every file twice on its one disk (`dup`) too: adding a disk is the person's own wish
   for a second copy on a second disk, so there both kinds become `raid1`. ADR 0055 item 3 stands:
   without that wish it is never converted. Not offered: two disks already, and an archive that is a
   folder on a disk (ALP-OS Live).
5. **Which disks.** What setup offers for an archive's disk (`alp-installer disks`), without USB
   sticks (what counts as one: last update), memory cards, the disk of ALP-OS and the archive's own. It must hold what is in the
   archive now and 5% more. A smaller disk than the first is fine then: the archive has the room of
   the smaller one, which is said before the start.
6. **Erasing.** As in setup: a disk with files or an old archive goes through the warning, STOP and
   LAST CHANCE pages. Nothing is erased there: it is erased when "Add hard disk" is pressed with the
   password. alpd refuses a request that does not say that the pages were confirmed, whose disk was
   plugged out and in, or whose partitions are not the ones shown, and looks at the disk again
   right before it writes. Everything that can be checked is checked before (room, words, keys).
7. **Keys.** The new disk is LUKS2 like the first: the pool key, the ALP-OS Password in its slot, and
   the recovery words in the same slot as on the first disk. ALP-OS keeps no words, so an archive
   with words asks for them; they are tried on the first disk before the new one is erased. Each slot
   is tried on the new disk before it joins.
8. **Order of writing.** Erase and lock the new disk; write the record (`adding`); `device add`;
   convert. Cut before the record: nothing happened to the archive, start again. Cut between record
   and `device add`: the next start opens the first disk, and the new one joins then, unless
   something else was put on it meanwhile.
9. **Copying gives way.** A unit of its own (`alp-pool-copy@.service`, lowest priority) that alpd
   starts and pauses: at once for imports, exports and jobs; after a minute of other use, until two
   quiet minutes; never longer than half an hour in one piece, because until it is done there is one
   copy. It goes on after a restart: btrfs keeps the place on the disks. The live panel (ADR 0061)
   shows it.
10. **The new disk goes away.**
    - Pulled out while open: the archive works on, copying waits. Plugged in again: the archive is
      closed and opened once (the gallery is away for a minute), copying goes on, and at the end the
      damage check reads everything on both disks, because the disk missed writes. Stopping that check
      holds it back for a day like any other; the page says so until it was done.
    - Missing at the start: opened read-only, like a mirror with a missing disk. Connect it, or go
      back to one disk.
    - It breaks: go back to one disk, then add another.
    - **The first disk drops out** (added 2026-12-23): then the newest files are on the new disk only. It is noted as in
      ADR 0067, copying stops, and after the next open with both disks everything is read and the first one gets what it
      missed. Until then the page and the alert say so, and going back to one disk is refused (`disk_add.behind`).
11. **Going back to one disk** is possible until copying is done, with the password. The archive is
    opened without the new disk and converted back to one copy of the data (metadata `dup`, first and alone: ADR 0068). The
    other disk still holds parts of the files, encrypted if the archive is; the page says to format
    it before it is given away. Later, taking a finished mirror apart is not offered.
12. **Trouble** is named with what to do: no room to work in on the first disk (3 GB, at most a tenth
    of the disk; half empty pieces of the data are packed first, never metadata: ADR 0068), a file on the first disk that cannot be read,
    the new disk refuses writes, anything else. It is tried again after an hour or when asked. Code
    ALP-STO-128.

## Consequences

- An ALP-OS from before this decision opens such an archive as long as both disks are connected, and
  ignores `adding`; it does not go on copying.
- Restoring an archive (ADR 0041) on another computer while it is half copied asks for both disks, and
  copying goes on there. If the new disk is lost, the first one alone opens to look and to copy out,
  because it holds everything; the new disk alone is refused.
- A disk that left the archive still says that it is one of two. A restore goes by the disk that was
  changed last, so it is not taken for a part of the archive, and nothing is said to be missing.
- The gallery's database gets checksums once a second disk joins, as in a two-disk setup; the
  gallery restarts for it.
- A disk that shows up as a copy of the archive's own (a cloned disk) stops the start: ALP-OS says to
  restart first.
- Replacing a broken disk of a finished mirror: ADR 0068.
- Proven with `crates/alp-storage/tests/grow_loop.rs` on real btrfs and files of 3 GB as disks: join,
  pause, restart, kill, unplug half way, back to one disk, join again, each file compared after every
  step and from the second disk alone; 14 power cuts at random moments; and on dm-crypt (2026-12-23). Not proven
  there: real disks and cables, and speed with terabytes.

## Update 2026-12-30: disks that are not empty

Owner decision after field report 0.3.65: setup may erase a disk that is not empty, with the warning
and LAST CHANCE pages, except the start stick and the disk of the running system. Changes item 5: Settings
lists every disk, and one that cannot join is grey with its reason (on USB or a memory card, too small,
in use, holds this archive). Only the disk of the running system and an empty card reader are left out.
While ALP-OS runs from the stick the rules of Live apply, so deleting Windows inside the computer first
says that the computer then starts only from the stick.

The check before the format can find a system the list did not name (files of Windows or Linux). Settings
then shows the red pages with the name of that system and sends `os_erase` only after them. An old ALP-OS
that is not the running one is erased the same way (ADR 0064, same date).

## Update 2026-12-30: hard disks and SSDs on USB

Owner decision: a USB hard disk or USB SSD may hold the second copy, a USB stick may not. This holds for
"Add hard disk" and "Replace the broken disk" in Settings, and for two disks in the setup (ADR 0049), where
neither of the two may be a stick. The disk ALP-OS runs from and the start stick stay out as before.

How a stick is told apart, both must be true for a disk on USB:

1. The kernel does not call its medium removable. Most sticks and all card readers do.
2. The disk itself answers the question of `smartctl -i` in the language of hard disks and SSDs: ATA with its
   turning speed or its name, or NVMe. A stick speaks neither.

Not used as proof: the word SSD in the name, and the kernel's "does not turn".

**When it is not certain, it is refused**: also a real USB hard disk whose case passes no answer on, or one that
sleeps. The page says to unplug it and plug it in again, which wakes it. alpd checks the same again for the plan,
before the start of the setup, and right before "Add hard disk" erases anything, so the page is not trusted.

- A stick with a real SSD inside (some are sold as "SSD stick") answers as an SSD and is allowed.
- A disk on USB is easier to unplug. Item 10 covers that: the archive works on with one disk, and the copy is
  checked when it is back.
- "Add hard disk" in Settings checks only the new disk. The disk that already holds the archive is not asked and not
  touched, also when it is a USB stick from before this rule: the second copy makes that archive safer, not less safe.
