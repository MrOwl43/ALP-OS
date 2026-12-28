<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0051 — Archive folder layout: source first, then date

- **Status:** Accepted 2026-12-22 (owner decision; DECISION 1 of `docs/plans/files-import-archive-only.md`)
- **Date:** 2026-12-22

## Context

Once households hold terabytes, changing the folder layout means a migration, so it has to be
fixed before the Inbox sorter and the imports (T74, T75) write anything. The plan proposed a
source-first layout and left the choice to the owner.

## Decision

The owner's words (2026-12-22): sort by source, and inside each source folder by date. A
physical import or random files are catalogued by device, then year and month; a day level only
when a folder would hold more than 100 files.

```
ALPArchive/
  Inbox/                                        drop anything; the sorter empties it
  Phones/<device>/<YYYY>/<YYYY-MM>/             phone backup, device name from pairing
  Cameras/<make model>/<YYYY>/<YYYY-MM>/[<YYYY-MM-DD>/]
  Cameras/Other photos/<YYYY>/<YYYY-MM>/[<YYYY-MM-DD>/]
  Other files/<device>/<YYYY>/<YYYY-MM>/[<YYYY-MM-DD>/]
  My folders/                                   the person's own; never re-sorted
  Computers/<name>/                             reserved for computer backup
```

Code: `alp_live::layout` (pure, table tests). `plan(source, files, months)` returns each file's
folder; the caller reads metadata and the month folders' current state.

Defaults chosen where the owner's words leave room (each can change before the sorter ships):

1. **Source** = phone backup (by the device name given at pairing), a physical import (USB disk,
   memory card, old disk, camera or phone by cable) or the Inbox.
2. **Device** for photos and videos from an import or the Inbox = the camera make and model in
   the file's metadata, so phone photos found on a USB stick land under that phone's model. With
   no camera in the metadata: the camera's own name when it was imported by cable, else
   `Other photos`. For other files (documents, scans) the device is the import's disk or card
   name, or `Unknown device` for an Inbox drop, under `Other files/`.
3. **Date** = capture date from the metadata, in the server's time zone. With no capture date
   (or a clock default: year 1970 or earlier, 0000, after 2099) the file's own modified date is
   used and the file is marked "date not certain".
4. **Day rule** = a month folder gets day folders (`2023-08-14`) when its loose files plus the
   new files for that month are more than 100 (100 exactly stays one folder), or when it already
   has day folders. It applies to imports and Inbox files, not to phone backups (the owner gave
   it for those two; phone uploads are named by the photo service anyway, see the plan).
5. **Nothing already in the archive moves.** The photo service treats a moved file as a new one
   and loses its albums. A month that crosses 100 keeps its loose files and only new files go into
   day folders; `Plan::mixed` lists such months for a later tidy-up the person confirms.
6. **Pairs stay together**: same source folder and same name before the first dot (RAW + JPEG,
   HEIC + MOV, `.xmp`, `.aae`) follow the first photo or video that has a capture date.
7. **Names**: device and camera names are cleaned to one safe folder name (no `/`, `\`, control
   or Windows-refused characters, no `.` or `..`, at most 64 characters). Company words are cut
   (`NIKON CORPORATION` → `NIKON`) and a model that repeats the make is not doubled. A clash in
   a folder gets ` (2)`, ` (3)` before the extension (`free_name`).
8. Computer backup (`Computers/`) keeps its own folder tree and is not placed by this module.

## Addition, 2026-12-22 (owner decision): what Files shows

- Photos from phones keep the layout of the photo service on the disk in 0.3. The owner agreed to that as long
  as Files shows date folders by year, month and day, and the files are easy to reach.
- Files therefore shows device, year, month and day in every top folder, `Files from devices` included, whatever
  the number of files: `Photos / Pixel 8 / 2026 / 12 / 2026-12-10`. Files without a date stay in `No date`.
  An export writes the same folders to the other disk.
- This is only the view (`alp_live::filelist::dated`). Nothing in the archive moves, and the day rule above (day
  folders on the disk over 100 files) stays as it is.
- A whole month at once: a search or a format in the open month shows the files of all its days; the menu of
  folders where single files are chosen stops at the month.

## Consequences

- The sorter and the imports (T74, T75) call `layout::month_folders`, read a `MonthState` for
  each (loose file count, has day folders), then `layout::plan`, and copy each file into its
  folder (checksum, staging, atomic move: plan section 4).
- The Files view (`alp_screen::files_view`) can show the real top folders from
  `layout::TOP_FOLDERS` once alpd lists the archive (T73).
- Not wired yet: nothing writes files into this layout until the sorter exists.

## Evidence

- Dates and cameras are read with `libimage-exiftool-perl` (Debian trixie `main`, Perl, GPL-1+ or
  Artistic; its version is fixed by the image's snapshot in `image/mkosi.conf`). **VERIFY** the exact
  version in the next image's package list and write it here. It runs only in its own locked-down
  unit (`alp-live` `importjob.rs`), because it reads files from other people's disks.

## Addition, 2026-12-28 (owner decision): no "Unknown camera"

- The folder for photos that name no camera is `Other photos`. Nothing already in the archive moves, so an older archive
  keeps its `Unknown camera` folder beside it.
- Files shows both in `Other files`, together with the photos of the gallery nobody knows the phone of, and they can be
  moved to a phone there like those (ADR 0077).
