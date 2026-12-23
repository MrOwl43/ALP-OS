<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# The Secret folder: what was checked, how, and what is not proven yet (ADR 0057)

The whole feature was checked, not only its last changes: by reading, by unit tests, by a lab that cuts the power, and by a separate
reviewer who did not write the code. What needs a real computer is in `docs/qa/0.3-secret-folder-tests.md`.

## The lab

`tests/live/secret-lab/run.sh` works with the real gocryptfs (2.5.1, the image's version), a real Btrfs or ext4 in an image file, 627
made-up files (names of 255 bytes, right-to-left and emoji, the same names many times, twins, one of 40 MB) and a stand-in for the photo service with 80
photos, a third of them live photos. It starts one piece of work through the product's own code, and at a moment chosen at random

- **cuts the power:** a copy of the disks as they are at that moment is all that stays. What was only in memory is gone, as with a pulled plug;
- or **kills the program**, while the folder stays open;
- or **pulls the disk out** (every read and write fails from then on), or **fills it**.

Then everything is opened again, every file's SHA-256 is compared, the work goes on to its end, and everything is compared again: no file missing, changed,
torn, on no list, or there twice; the archive's other files untouched.

The last round, on the code as it is now:

| Work that was cut | Btrfs | ext4 | Lost, torn or doubled |
|---|---|---|---|
| Move from the archive and the gallery | 15 | 12 | 0 |
| Import from another disk | 18 | 15 | 0 |
| Copy out | 9 | 6 | 0 |
| New password | 15 | 8 | 0; always the old or the new one opens it |
| Making the folder | | 6 | 0; whole, or not there and made again |
| Deleting the folder | 6 | | 0; gone, or gone after the next opening |
| Disk full in the middle | 9 | | 0 |
| Disk pulled out | | 6 | 0 |

125 cuts in all, about two power cuts for every kill. Earlier rounds found the faults listed below.

What it does not show: disks that say "written" when they are not, SSDs' own caches, and exFAT or NTFS (not in this lab's kernel).

## Found and fixed

By the lab:

1. **Files that nobody would see any more.** After a power cut during a move, one line without a file made the clean-up drop every line before
   it: the files were on the disk, but on no list. (`Catalog::tidy`)
2. **A folder that is stuck, on ext4.** A power cut can tear the last block of a list. Nothing could be added to it after that, so no move or import went on.
   The list is mended at the next opening, and files whose lines were lost are found. (`mend_lists`, `list_cut`)
3. **One long name stopped a whole import** (255 bytes and taken already), and names over 64 letters lost their ending, in an export too.
4. A long name could be missing in the folder for other programs after a power cut (gocryptfs keeps such names in files it never syncs).
5. The gallery's own files of moved photos came back after a power cut and stayed. They are deleted at the next opening.

By the reviewer:

6. An import noted a file as done before its line was safe on the archive's list: after a power cut the photo was on no list, and was not imported again.
7. A damaged key file could have been copied over the good one. Which one is right is now decided by the password, and a change of password never leaves two that differ.
8. The clean-up of the gallery's leftovers could take the video of a live photo that another photo still uses, and forgot everything when the gallery was
   not up yet.
9. Locking the screen did not end the look for photos that came back, so the folder stayed open longer than it should.
10. A login at a text console (tty2) can become root, like the maintenance terminal: the folder closes, and does not open while somebody is signed in there.
11. A lock pressed while the folder was still opening was lost in an archive without a password. Smaller: a live photo's two files get one number; the
    old password's key file goes before the new one counts.

The first review's points (`docs/reviews/0.3-secret-folder-review.md`) are fixed too. One of them did not hold: the list of gocryptfs' features is right.
It was compared with what 2.5.1 and 2.4.0 really write, and CI does so from now on.

## 1. No lost files

- **Order of every step** (read and cut): a copy is synced, gets its line, then its name; a lot of copies is put on the disk, the caches are dropped, every copy is
  read back and compared; the lot's list is synced; only then the originals go, each only if it is still what was copied.
- **Two pieces of work at once:** the second is refused; deleting a file waits for neither, it is refused while files come in.
- **Not covered:** a disk that returns wrong data without an error on ext4, exFAT or NTFS after the originals are gone. Btrfs notices it.

## 2. No leaks

After a move of everything and an import, no name, SHA-256, photo id or password was found in any file outside of the folder, in the
index, the archive, `/run/alp` or the log.

| Where | What was checked |
|---|---|
| Gallery, face recognition, smart search | They never see the folder (root's own mount, no `allow_other`). A moved photo is deleted there for good, with its pictures. |
| Behind Home | The choice goes before the first original does. |
| Logs, boot log, Terminal | Numbers only; lines about the folder are left out of what is saved. gocryptfs does not write to the journal, and what it says is searched for the password. |
| Live panel, messages | General words only ("Moving files"). |
| State for others, TCP, website, phones | Signed-in console on the screen's own socket only; elsewhere 404 or nothing. |
| Settings backup, second disk | The settings hold nothing about it. The second disk has the encrypted files only. |
| Temporary files, arguments, environment | In the folder or in memory; the password goes through a pipe. |

**What cannot be cleaned,** and the page says so: the gallery's database backups (14 days: names, places, faces); the face groups' file until it is
written anew; old blocks of the disks (the lab finds old names and a few checksums in the freed blocks of the index, and the photos themselves in those of an
archive without encryption); phones that still have the photo; a file copied out. In an encrypted archive all of that but the phones is behind the ALP-OS Password.

## 3. Locking

- It closes on lock, sign-out, another session, 5 minutes without use, power off, archive close, Start over, encrypting later, the maintenance terminal or login, and at the
  start of alpd after a crash. Never lazily: when something still uses it, the screen says that it is still open.
- Wrong tries: from the fifth on they wait 30 seconds, doubling up to an hour, also after a restart; a try is counted before it is made.
- Nothing but its own password opens it. The ALP-OS Password only deletes it.
- **Not proven here:** systemd's part (order at shutdown), and a program left running by somebody who was root.

## 4. Large amounts (read, not loaded)

- Lists are read and written as streams; 8 to 16 bytes a file stay in memory. A move works in lots of 500 files or 2 GB, and forgets names in portions of 200,000.
- Every lot of files that were imported reads the gallery's list once: about a second a lot with a million photos, small beside copying 2 GB three times.
- Deleting one file writes the folder's list again: about 150 MB with a million files. At every opening the gallery is asked about all moved photos, 500 at a time, on
  the panel, and it ends when the folder is locked.
- After a torn list every folder is looked through once.

## Not proven yet

A real computer, the image, the real photo service, dm-crypt below it, two disks, exFAT and NTFS, real sizes, the screen's pages with a real folder behind them.
