# ADR 0109: "Install on this computer" keeps the archive that is open

- Status: accepted
- Date: 2027-01-02
- Changes: ADR 0034 (an install only from a system with nothing set up)

## Problem

Demo 0.70 restores an archive on the USB stick and has "Install on this computer" in Settings.
Until now that install knew only "make a new archive": it refused the disks of the open archive,
because they are in use, and the new system would have started without them. A person who
restored from the stick had no way to get ALP-OS onto the computer.

## Decision

1. **Only ALP-OS moves.** From a system with an open archive the page asks for one disk, the one
   for ALP-OS. The archive comes along by itself and nothing of it is written or deleted.
2. **alpd names the archive's disks, not the screen.** `install/plan` and `install/start` take
   `keep_archive: true`. alpd adds the disks from its own record of the archive, and refuses a
   request that names disks for the archive itself.
3. **A disk in use is still refused, without an exception.** alpd stops copies, pauses phone
   uploads and ends those under way (nginx restarts; the phone keeps the photo and sends it
   later), makes a new backup of the gallery's database, stops the photo service and closes the
   archive, and only then starts the installer. The installed system brings the gallery back from
   that backup, so nothing may arrive once it began: the photos are counted before and after, and
   when one came in between the backup is made again.
   **No new backup, no install.** A busy gallery is asked for five minutes, and a backup is waited
   for as long as its file grows. Without one nothing is closed or written, and the page says "The
   gallery could not be saved. Restart the gallery, then try again." (`ALP-INST-413`).
   While the installer runs, and after it went well, the archive does not open here again. Only
   the plan that is shown before looks at the archive's disks as if they were closed; the
   install looks again and never does.
4. **Running work is not cut off.** While files are imported, exported or otherwise worked on,
   the install is refused and says so (`install.keep_busy`; `ALP-INST-414` when that began, or
   kept the archive from closing, after the install was accepted). While the install holds the
   archive no import, export, file manager, disk job or start of the gallery begins.
5. **Two places keep ALP-OS off the archive's disks.** The list offers such a disk for nothing and
   says "Your ALP-Archive is on it". The installer refuses such a plan as well. Both go by the
   archive's identity (partition UUIDs and the pool), not by a disk's name.
6. **The whole archive is proven before anything is erased.** Every disk of the record must be
   connected, readable and in the plan. Otherwise nothing is closed or written.
7. **One token covers all of it.** It is made over ALP-OS's disk and every disk of the archive,
   and compared again after the last warning, when all are discovered anew.
8. **No secret goes to the new disk.** The new system knows which disks belong to the archive, and
   asks once for the ALP-OS Password or the recovery words, on the page that restores an archive.
9. **An install that fails opens the archive again** on the stick, with what the stick has: both
   starts are always queued, because a close that took too long may still be running. Uploads are
   allowed again.

## Consequences

- The three warnings name ALP-OS's disk only, because nothing else is erased.
- An archive on the computer's only inside disk cannot get ALP-OS beside it: the page offers
  nothing and says why.
- An unencrypted archive comes along in the same way.
- The stick's own settings (phones, looks) are not copied. What is kept in the archive comes back
  with it, as after any restore.

- Once the installed system has opened the archive, its key replaces the stick's own, so the stick
  does not open that archive by itself any more. Started from the stick again, the person restores
  it there with the ALP-OS Password or the recovery words, as on any other computer.
- A gallery whose restore was given up before (three tries) is empty, and the new backup holds that
  empty gallery. The backup it could not read stays in `backups/alp-kept/`. The stick alone has the
  same risk at every turning off.
- What is changed in the gallery itself (a name, an album) between the backup and its stop, some
  seconds, is not in the backup. Nobody is told to wait for that.
- An archive that is a folder (made before there was an installer) cannot come along
  (`install.keep_folder`).

## Only a virtual or a real computer can show

How long the closing takes with a busy gallery on USB disks; how long the backup of a large gallery
takes; what the gallery holds after the move, also after a restore that was given up; a power cut
during the install; the order in which the firmware starts disks; the serial numbers of USB disks.
T-INST-07 does not show: a disk pulled out between the plan and the start, an archive that does not
close, a power cut, a failure after the erase, an archive on one disk or without encryption, and the
refusal while files are copied.

## Tests

- Installer: `a_disk_of_the_open_archive_is_shown_and_never_offered`, and the plans with a missing
  disk, a foreign disk and a disk of the archive for ALP-OS.
- alpd: `the_screen_never_names_the_disks_of_the_archive`, `an_archive_that_is_not_open_stops_the_install`,
  `the_gallery_is_saved_after_the_last_upload_and_before_it_closes`,
  `whatever_fails_nothing_after_it_runs_and_the_archive_opens_again`,
  `an_install_pauses_uploads_whatever_the_watchers_say`, `a_backup_is_waited_for_while_its_file_grows`.
- Screen: `an_open_archive_comes_along_untouched`, `from_settings_an_open_archive_comes_along`,
  `a_computer_whose_disk_is_the_archive_offers_nothing`, `an_archive_that_comes_along_is_saved_and_closed_first`.
- `tests/vm/t-inst-07.sh` (CI group `installed-h`): the whole way with a photo that came in just before, a refused start, a
  missing disk and the first start of the installed system. Written, not run yet.
