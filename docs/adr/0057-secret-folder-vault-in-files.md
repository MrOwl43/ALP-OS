<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0057: The Secret folder is an encrypted folder of its own, opened only on the computer's screen

- **Status:** Accepted 2026-12-22 (owner: build it in 0.3 inside Files; reachable from the gallery's window too). Settles
  the open choices of ADR 0037, whose requirements stay.
- **Date:** 2026-12-22

## Context

ADR 0037 asked for a folder that is encrypted in every archive, with the ALP-OS Password or a password of its own. It
left open how it is encrypted and where its files show. A photo that shows in the photo service is not secret: the
service keeps names, places, thumbnails, faces and search data in its own database. So the files show on the Files page
only. The gallery's window on this computer has a button that opens the same folder on the main screen.

## Decision

1. **gocryptfs, not a LUKS container.** `.alp-secret/data` in the archive's top folder. It is in the image already, grows
   with its files, keeps Btrfs' checksums and works on exFAT and NTFS. Its cost: the number, the rough sizes and the dates of
   the files can be seen on the disk. The page says so.
2. **Keys.** A new random master key for every folder. `password.conf` wraps it with the password (scrypt 2^18). With the
   ALP-OS Password in an encrypted archive, `words.conf` wraps it once more with the recovery words, when the person types them
   while making the folder. A password of its own (at least 12 characters, not the ALP-OS Password) has the only wrapper.
   Nothing about the key is in the index, a log or the settings backup.
3. **Open means mounted for root alone** at `/run/alp/secret`: no `allow_other`, `nosuid,nodev,noexec`, in a systemd scope of its
   own. The photo service, the phones, the Terminal and the web server do not see it. The API is on the screen's own
   socket only, for the console session that typed the password, for 5 minutes after its last use.
4. **Closed means unmounted,** never lazily. Every reader and every job holds the folder; it is unmounted when the last one is
   done. Locking the screen, signing out and 5 minutes without use end the looking at once; a running copy goes to its end
   first, unless the person stops it. Turning off, closing the archive, Start over, encrypting later and a new start of
   alpd close it. When it cannot be unmounted the screen says that it is still open.
5. **Its lists are in it:** the catalog, the notes of imports, exports and moves. The log has numbers only.
6. **Moving from the archive:** files go in lots. Copy, sync, read back and compare SHA-256, write the lot's list, and only then
   delete the originals, in the photo service for good (not to its trash). A power cut leaves both copies, never none, and the
   move goes on at the next opening. An original that changed after it was copied stays. At the end the archive's own lists
   lose the names. A photo that a phone sends again is found by its checksum at the next opening; deleting it is offered
   only while the folder still has it.
7. **Changing from the ALP-OS Password to a password of its own is not offered.** Swapping the wrapper is not enough:
   Btrfs and SSDs keep old blocks, so the old wrapper could be found again. Copy the files out, delete the folder and make a new one.
8. **When the ALP-OS Password changes,** the folder follows (`secret::password_changed`). If it could not, it asks once for the
   earlier password or the recovery words.

## What it does not promise

- Someone who examines the disk sees that there is a Secret folder. It is not deniable.
- A photo that was in an archive without encryption can leave traces on the disk, in the photo service's own database backups
  (kept 14 days) and on phones. Importing straight into the folder leaves none.
- While it is open, whoever controls ALP-OS itself can read it.
- Videos, HEIC and RAW files are kept but cannot be shown in it in 0.3: the photo service makes the pictures of those.
- It is on the computer's own screen only (owner, 2026-12-22): no way in from the website, a phone or the phone app. The photo service's own "Locked folder" is something else: a PIN in front
  of files that stay readable on the disk. The gallery window hides it.

## To try on a real computer

Two disks on Btrfs, a power cut during a move, a disk pulled out while it is open, locking during a copy, the phone app after a move.
