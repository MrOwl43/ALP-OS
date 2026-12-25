# ADR 0085: A full file manager: GNOME's Files

Status: accepted (owner, 2026-12-25, plan and picture approved). Works beside ALP-OS's own Files page, which stays the way
to look at the archive.

## Decision

Settings > Advanced > "All files on this computer" opens GNOME's Files (nautilus 48, GPL-3.0-or-later, Debian's package at
the image's snapshot), the file manager Ubuntu has. Nothing of our own is written in its place.

1. **alpd opens the disks for it** (`alp_live::fileman`), under `/run/alp-files/disks`, all look-only: the ALP-REPORT
   partition, every connected disk ALP-OS can read, and the open archive's folders. Never shown: the system, the index, the
   keys, the Secret folder, the databases. "Allow changes" needs the password and a slide each time, for one disk that
   ALP-OS can write to (FAT, exFAT, NTFS). The archive stays look-only: a photo deleted behind the photo service's back
   would leave a broken one.
2. **It runs in a unit of its own** (`alp-files.service`): its own user, no network, no devices, an empty `/run`, `/var` and
   `/home`, and one right: to read past owners (`CAP_DAC_READ_SEARCH`). alpd gives it the screen's Wayland socket. A start
   that alpd did not ask for fails (one-time ticket).
3. **It ends** when its window closes, with the lock, when nobody uses it for the "Lock after" time, and with alpd. Every
   disk is let go then. Until the disk that was changed has everything, the page says "Do not unplug it", and then that it
   can be unplugged. A disk that does not open is not tried again until it is plugged in again.
4. **What Debian brings with it goes out again** (`image/fileman/trim.sh`, `drop.list`): 97 packages, among them udisks2 and
   polkit, which hand out root's rights (ADR 0047), network folders and the indexer. The build stops when one of them stays,
   or when something else needs one. The indexer's settings file stays: Files ends without it.
5. **Deleting asks, then deletes.** A recycle bin on the disk would be a hidden folder that nobody empties, so the disk is
   marked `x-gvfs-notrash`. alpd writes that list itself (`/run/mount/utab` inside the unit): `mount` adds a number to its
   own list that only fits outside the unit.
6. **A library for cage** (`image/dialogs`, loaded like the one of ADR 0074): cage 0.2.0 never answers a window that belongs
   to another window, so "Permanently delete?" stayed invisible and Files waited for ever.

7. **The archive comes first.** Whoever closes the archive ends the file manager, takes the archive's folders away and keeps
   a lock until the archive is closed, so that it cannot open again meanwhile. Other disks are not waited for: a slow stick
   must not keep the archive open.
8. **One writer.** A disk that the file manager changes is refused by Files and Import, and the other way round, because
   their look-only way locks the disk. A look-only mount of theirs is let go first.
9. **No name of a disk in the log**, only kernel names and how a program ended.

## Checked

T-FILEMAN-01 drives the image's packages, the real alpd, unit, cage and Files with keys, on real file systems in files:
look, copy, new folder, rename, delete, the lock, closing, a disk pulled out (also the one being changed), alpd ending, and
what the program can reach. Processor time in two seconds: under 0.5 ms doing nothing, about 10 ms for one key; more than
2.5 ms counts as use.

Not checked: a real disk pulled out while a copy runs, and large disks.

## Consequences

- No program for opening a file is there: a double click on a file says so. ALP-OS's own Files shows photos and videos.
- A program that draws on the same screen could, in principle, read the screen through cage and also type keys into
  ALP-OS's own window. The library of ADR 0074 does not stop that, and neither does this one. Files shows names and pictures
  from disks that may be foreign, so small pictures are off and it has no network.
- A new Debian version of nautilus or cage needs T-FILEMAN-01 again.
