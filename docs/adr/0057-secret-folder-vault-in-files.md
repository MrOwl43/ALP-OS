<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0057: The Secret folder is an encrypted folder of its own, opened only on the computer's screen

- **Status:** Accepted 2026-12-22 (owner: build it in 0.3 inside Files; reachable from the gallery's window too). Settles
  the open choices of ADR 0037, whose requirements stay, but for its default mode: the folder always has a password of its own
  (owner, 2026-12-22).
- **Date:** 2026-12-22

## Context

ADR 0037 asked for a folder that is encrypted in every archive, with the ALP-OS Password or a password of its own. The owner
then chose the second only: "the first opening asks for a password made for the Secret folder; that password has no backup; the folder can
be deleted with the administrator's password in the advanced settings". It
left open how it is encrypted and where its files show. A photo that shows in the photo service is not secret: the
service keeps names, places, thumbnails, faces and search data in its own database. So the files show on the Files page
only. The gallery's window on this computer has a button that opens the same folder on the main screen.

## Decision

1. **gocryptfs, not a LUKS container.** `.alp-secret/data` in the archive's top folder. It is in the image already, grows
   with its files, keeps Btrfs' checksums and works on exFAT and NTFS. Its cost: the number, the rough sizes and the dates of
   the files can be seen on the disk. The page says so.
2. **One key, one way in.** A new random master key for every folder, wrapped by the folder's own password (`password.conf`,
   scrypt 2^18, at least 9 characters (12 until 2026-12-25; owner), not the ALP-OS Password). The person chooses it at the first opening and ticks that they
   know what losing it means. There is no other wrapper: not the ALP-OS Password, not the recovery words, no reset. Nothing about
   the key is in the index, a log or the settings backup. Changing the ALP-OS Password does not touch the folder.
   The key file is kept twice (`password.spare`): those few bytes are all that stands between the person and every file in it.
   A lost or changed one is made again from the other; what was replaced is kept beside it until the password changes. When both look
   right but differ, one is damaged: the password that is typed decides which one stays.
3. **Open means mounted for root alone** at `/run/alp/secret`: no `allow_other`, `nosuid,nodev,noexec`, in a systemd scope of its
   own. The photo service, the phones, the Terminal and the web server do not see it. The API is on the screen's own
   socket only (over TCP `secret/…` is answered 404, and the state says nothing of the folder), for the console session
   that typed the password, for 5 minutes after its last use. The maintenance terminal is root and could read an open folder: it
   closes the folder when it starts, and the folder cannot be opened while it runs. The same holds for the maintenance login (tty2). A program that somebody leaves running from there could still
   read it at a later opening, as could anyone who controls ALP-OS itself.
4. **Closed means unmounted,** never lazily. Every reader and every job holds the folder; it is unmounted when the last one is
   done. Locking the screen, signing out and 5 minutes without use end the looking at once; a running copy goes to its end
   first, unless the person stops it. Turning off, closing the archive, Start over, encrypting later and a new start of
   alpd close it; while the archive is encrypted later or deleted nobody opens, changes or deletes the folder. When it cannot be unmounted the screen says that it is still open.
5. **Its lists are in it:** the catalog, the notes of imports, exports and moves. A power cut can tear the end of one (gocryptfs on a disk that is
   not Btrfs) or come before a file is on its list: at the next opening the lists are mended and such files are looked for. The log has numbers only, and the logs that
   are saved to a disk or shown in the Terminal leave its lines out. What gocryptfs says about it goes to a file in memory, not to the journal. The archive's own notes about
   imported disks and exports keep a hash of each file, not its name.
6. **Moving from the archive:** files go in lots, with what belongs to them (same folder, same name before the dot). Copy, put the whole lot
   on the disk (`syncfs` below gocryptfs, which never syncs the small file that every folder of it needs), drop the caches, read every
   copy back and compare SHA-256, write the lot's list, and only then delete the originals, in the photo service for good (not to its trash). A power cut leaves both copies, never none, and the
   move goes on at the next opening. An original that changed after it was copied stays. When the move ends or stops the archive's own lists
   lose the names of what is moved, and folders that became empty go. A photo is deleted from the photo service only when the folder has every
   file that goes with it, also a moving half that a phone added later. A photo that a phone sends again is found by its checksum at the next opening; deleting it is offered
   only while the folder still has it. The photo service deletes its files after it said yes: what a power cut leaves of them is deleted at the
   next opening, once the photo service says that it has that photo no more.
7. **Deleting it** is in Settings, Advanced, with the ALP-OS Password and not the folder's, then the last question with the slide.
   A forgotten password must not leave a folder that nobody can remove, and neither may damage or a power cut. Its name goes first, then
   the wrapped key, then the files, also after a restart; the folder's page says while that runs. An archive
   without an ALP-OS Password asks for none here, as for deleting the archive itself.
8. **Wrong tries** have a count of their own (from the fifth, 30 seconds and more). It is kept on the disk before a password is tried, so
   neither a restart nor a pulled plug gives new tries. The ALP-OS Password does not take it back: whoever knows
   that one is who the folder has to resist.
9. **The key file is checked** before it is used: whoever had the disk could change its settings so that gocryptfs keeps new names readable.
   The check is made for every new folder too, before it can hold a file, and the tests run with the real gocryptfs in CI. A key file that is not
   as we wrote it opens the folder to look and to copy out only; so does an archive with a disk missing. Deleting is never the only way
   out: a folder that cannot be opened stays as it is, and its page says so.
10. **Another password** needs the one before. The old wrapper can stay in old blocks of Btrfs or an SSD: when somebody else knows the
   old password, copy the files out, delete the folder and make a new one.

11. **Its work is on the live panel (ADR 0061) in general words:** "Moving files", "Deleting files", "Reading the list of your
   files", and imports and exports as for any other files. No kind, text or number there names the folder.
12. **The file picker** (Export, Import) shows the archive's files only. Exporting out of the folder has the filters, not the picker. The
   list of what a look found for the folder is given only while the folder is open.
13. **The photo behind Home** is never one of the folder's. A photo that was chosen for Home first is no choice any more as soon as
   the move begins, and its name goes from that setting too. A folder of photos behind Home waits while files move.

## What it does not promise

- Someone who examines the disk sees that there is a Secret folder. It is not deniable.
- **A photo that was in the archive before leaves traces,** in an encrypted archive too: in the photo service's own database backups
  (kept 14 days: its name, its place, its faces), in the face groups' own file until that is written anew, in old blocks of the disk and of the
  index, and on phones. In an encrypted archive those are behind the ALP-OS Password, in one without encryption anyone who has the disk can
  look for them. Importing straight into the folder leaves none.
- What the gallery knew about a photo (albums, favourites, a description typed there) does not come with it.
- Two files with the same content become one in the folder, under the first one's name, as in the archive.
- On a disk with exFAT or NTFS nothing keeps other programs of this computer that may write to the archive (the photo service's user) from
  damaging the encrypted files or the key file. They cannot read them.
- While it is open, whoever controls ALP-OS itself can read it.
- Videos, HEIC and RAW files are kept but cannot be shown in it in 0.3: the photo service makes the pictures of those.
- It is on the computer's own screen only (owner, 2026-12-22): no way in from the website, a phone or the phone app. The photo service's own "Locked folder" is something else: a PIN in front
  of files that stay readable on the disk. The gallery window hides it.

## To try on a real computer

`docs/qa/0.3-secret-folder-tests.md`. What was checked, and how: `docs/security/secret-folder-check.md`.

## Faster to make (2026-12-25, field report 0.3.5)

- A password of 9 characters is enough (the owner's choice); scrypt makes every guess slow.
- Making the folder wrote out the whole disk, which takes minutes while the gallery is busy with it. On an archive without
  encryption each new file and folder is synced by itself instead. With a layer in between (gocryptfs) the whole disk is
  still written out: only that is certain there.

## Backups pause while it is made (2026-12-28, the owner's decision)

- Making the folder waited behind a running backup. Now what writes stands still meanwhile: the photo service's server, the
  full file manager and the face search are frozen by the kernel (`cgroup.freeze`), alpd's own copies wait (`breather.rs`).
  Nothing is ended or lost; an upload goes on where it was. The gallery's database is not frozen.
- After 60 seconds at most everything goes on, whatever happens to the folder, and also when alpd starts again. The page then
  says that the disk is busy, for example with a large backup, and that the folder will be made by itself.
- An alpd that ends in between, in any way, lets them go on (`ExecStopPost`), and so does whatever stops the photo service.
- What was already taken from the phone still has to reach the disk. At most 256 MB of it wait in memory now
  (`vm.dirty_bytes`), not a fifth of the memory. Measured with a disk of 20 MB/s: 105 s with 1.7 GB waiting, 8 s with
  the limit; at 80 MB/s 3 s. Such a limit on a real, slow USB disk still has to be seen.

## Making it does not wait for others (2026-12-30, owner report 0.3.65)

It took minutes, did not open, and the page asked to make it again. Two causes were reproduced; which one the owner's
machine had is not known.

- **The photo service.** The mount had `Before=alp-immich.service`, as the archive's own has. While that service stops or
  starts again, systemd holds such a job back. Tried: 59 s behind a stop of 60 s; with a longer one it ended after 398 s,
  and the finished folder was deleted. The photo service never uses the folder, so the order is gone (now 1.5 s).
- **An encrypted archive.** Writing the whole disk out did not end while something wrote all the time (not in 500 s, disk
  of 5 MB/s). Now the new folder's own encrypted files are found by their inode number, which gocryptfs passes through, and
  synced, then the folder that has their names (now 62 s on ext4, 50 s on exFAT). Not found: the whole disk, as before.
  A copy of the disk taken the moment it was done, as after a pulled plug, opened again on ext4, btrfs and exFAT.
- **A new folder that only did not open stays**, locked, and says so (`secret.made_locked`). Only one that its own password
  does not open is deleted.
- **A state that is not known is not "no folder"**: the page keeps what it showed, and never offers to make one.
- **Seven steps**, in the journal and on the page when it takes long. The logs that others get still leave these lines out
  (decision 5), so a saved report cannot show them: the number on the page is what to ask for.
