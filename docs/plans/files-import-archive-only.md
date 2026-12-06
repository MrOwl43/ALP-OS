<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Plan: files view, import from any device, "archive only", personal device spaces

Status: 2026-12-06. **Planned features, not code.** Owner request of 2026-12-06. Nothing here is
built until the owner approves the screen flow diagram (owner rule: every UI change gets a flow
diagram first) and the folder layout decision below. Items marked **VERIFY** must be checked
against current upstream docs before a task starts. Open owner choices are marked **DECISION**.

Task numbers: T73 to T78 in `docs/TASKS.md`. The screen flow diagram for approval is kept with the
owner's project files, not in this repository.

## 1. The idea in one paragraph

The gallery stays the main way to look at the archive. Beside it, the person gets a **Files**
view that looks and feels like the macOS Finder: folders, search, a new folder, and an **Inbox**
folder where anything can be dropped and the system sorts it. **Import** copies photos and videos
from any device (USB disk, memory card, camera, phone by cable, an old computer disk) and puts them
in place by **camera and date**. Any file, folder or camera can be marked **"archive only"**: kept,
protected and searchable in Files, but hidden from the gallery. Later (premium) each household
member can have a **personal device space** with its own encryption password, and in the far
future a **full device backup** that includes settings and app data.

## 2. Base folder layout (decided before any import code)

The layout must be fixed early: once households hold terabytes, changing it means a migration.

**Proposal: the gallery answers "when", the folders answer "where it came from".** The gallery
timeline already mixes every device by date, so the folders do not need to repeat that. Folders
are sorted by source first, then by date:

```
ALPArchive/
  Inbox/                               drop anything here; the system sorts it, then empties it
  Phones/<device name>/<YYYY>/<YYYY-MM>/
  Cameras/<make model>/<YYYY>/<YYYY-MM>/     e.g. Cameras/Canon EOS R6/2023/2023-08/
  Cameras/Unknown camera/<YYYY>/<YYYY-MM>/   photos with no camera information
  Other files/<YYYY>/<YYYY-MM>/        documents, scans, anything that is not a photo or video
  My folders/                          the person's own folders; the system never re-sorts them
  Computers/<name>/                    reserved for PC backup (second product)
```

Why source first (and not date first):

- One camera's history stays together, which is what people look for when they open folders
  ("all the photos from the old Nikon").
- A device folder is the natural unit for "archive only" rules and for personal device spaces
  (section 6), which need a physical boundary to encrypt separately.
- The date view is never lost: it is the gallery.

Rules:

- **Date** = capture date from the photo or video metadata; if missing, the file's own date, and
  the file is marked "date not certain" (a filter in Files). Folders use the server's time zone.
- **Camera** = make and model from the metadata, cleaned for folder names ("Apple iPhone 13" not
  "Apple/iPhone13,2"). Phone backups use the device name given at pairing.
- **Originals are never changed**: bytes, names and dates stay as they were. A name clash gets a
  number added ("IMG_0001 (2).JPG"). Pairs stay together: RAW + JPEG, Live Photo HEIC + MOV,
  sidecar files (.xmp, .aae).
- **Duplicates** (same fingerprint, section 2a) are stored once; found in the idle pass after import, then reported.
- On-disk folder names are stable English words; the screen shows them translated later.
- Everything lives in the Btrfs `@archive` subvolume, so snapshots, scrub and RAID1 cover it.

How this meets the photo service (Immich), **VERIFY each point before the ADR**:

- Phone backups arrive through the photo service, which keeps its own upload folder. Its storage
  template can name those files by year and month (documented variables include `{{y}}`, `{{MM}}`,
  `{{filename}}`, `{{album}}`); it does not list camera make or model. Plan: phone uploads appear
  in Files under `Phones/<device name>/` (a per-device storage label or a mapped view; to be
  checked), and camera sorting is done by `alpd`'s sorter for imports.
- Imports, Inbox results, Other files and My folders are given to the photo service as an
  **external library** (read-only for the photo service; only `alpd` writes there). Its folder
  view and its change watcher exist (the watcher is marked experimental upstream; a nightly scan
  is the fallback).
- **Risk:** the photo service treats a file moved inside an external library as a new photo and
  loses its albums and favourites. So: the sorter places files before the photo service sees
  them (Inbox is excluded from its scan), and a move made in Files must either update the photo
  service's record (VERIFY an API for that) or warn first.

**DECISION 1 (owner):** approve the source-first layout above, or keep the original idea of
camera and date only (`Cameras/<camera>/<YYYY>/<YYYY-MM>/` for everything, phones included).
Recommendation: source-first as above; it is the same idea with phones and other files given
their own place.

## 2a. A fingerprint (hash) for every file (owner, 2026-12-06)

Goal: no duplicates, and proof that every file is still exactly as it arrived.

- Every file in the archive gets a **SHA-256 fingerprint**, stored in the archive index with its
  path and size. SHA-256 is chosen over faster options because anyone can check it later with
  standard tools (`sha256sum`), also after copying the archive elsewhere. (VERIFY speed on the
  oldest supported CPU; it stays faster than a hard disk on CPUs from the last ten years.)
- **Owner rule (2026-12-06): anything that does not need real time runs only when the system is
  free**: never during a transfer, a backup, sorting, or while any earlier job is still waiting.
  So fingerprints are **not** computed during import. Import checks only size and date of each
  copy; the fingerprint is computed later, in the idle queue, and duplicates found then are
  merged (one copy kept, the other moved to Trash with a message). Trade-off the owner should
  know: the idle pass reads every file a second time, and a bad copy found later can only be
  fixed if the source device is still at hand, so the Done screen says "Final check runs later;
  keep the card until it is done" (a top-bar icon shows when it is done).
- **Phone backups**: the photo service already keeps a SHA-1 per photo for its own duplicate
  check; `alpd` adds the SHA-256 after upload, in the background.
- **Existing archive**: a one-time pass in the same idle queue. It is limited by disk speed:
  about 14 to 18 hours per 10 TB on a normal hard disk; it pauses while the person uses the system.
- **Integrity check**: Btrfs already keeps a checksum for every data block, and the monthly scrub
  finds and (with two copies) repairs damage. The file fingerprint adds an end-to-end check on
  top: a slow rolling re-check (a small slice each night, the whole archive every few months)
  and a check on every export or restore. A mismatch becomes a message naming the damaged file
  and, where a good copy exists (RAID1, snapshot), offers to restore it.
- Cost: 32 bytes per file in the index (about 50 MB for a million files with paths).

## 3. Files view (Finder-like) — T73

Where: a **Files** button on Home next to **Photo Gallery** on the server screen. It grows from
the existing read-only "Files on other disks" page. A browser and phone version follows later.
Files is the place for real management of the whole archive: what exists where, and what shows
in the gallery.

Look and feel (owner, 2026-12-06): pleasant and calm, taking the macOS Finder (around 2020) and
the Ubuntu desktop Files app as the reference. **Most important: a column view like the Mac's**:
the window is split into columns, each folder opens in a new column to the right of the one
before, and the last column shows a preview and details of the chosen file (date, camera, size,
"shows in gallery" or "archive only"). The person can switch the view: **Columns** (default),
**Icons**, **List**. A small badge on each photo or folder tells whether it shows in the gallery.

- Sidebar: Inbox, Phones, Cameras, Other files, My folders, Archive only, Trash, and plugged-in
  disks (as today).
- Sort by name, date, size; a quick preview with the space bar (like Quick Look).
- **Search** by name, date range, camera, file type, "archive only", "date not certain".
- **New folder**, rename and move: only inside My folders and Inbox. Phones and Cameras are kept
  by the system (read-only to the person) so sorting never breaks. "Copy to My folders" uses a
  Btrfs reflink copy, so it takes no extra space.
- **Drop into Inbox**: files dropped (or copied from a plugged-in disk) are sorted within minutes
  and a message says where they went.
- "Show in Photo Gallery", "Mark as archive only", "Move to Trash" (Trash keeps files 30 days,
  same as the gallery's trash).

Reuse first: the server screen is native GTK 4, so the screen version uses GTK's own list and
grid widgets on top of `alpd` endpoints (no browser). GTK 4 has no ready column (Miller) view, so
it is built from one list widget per column in a sideways-scrolling box; VERIFY first whether a
maintained GTK 4 widget for this exists. For the later browser and phone version,
evaluate **FileBrowser Quantum** (Apache-2.0; search, upload, proxy login per its README; VERIFY)
behind `alpd` before writing anything.

## 4. Import from any device — T74, T75

Sources, in order of delivery:

1. USB disks and sticks, memory cards, old computer disks (already mounted read-only today).
2. Cameras by USB cable (PTP, via libgphoto2; VERIFY version and licence).
3. Phones by USB cable: Android (MTP; VERIFY tool), iPhone (VERIFY libimobiledevice support).
4. Later: a network folder on another computer.

Screen flow (see the flow diagram): plug in > message "HOLIDAY connected. Import photos and
videos?" > Import screen scans and shows a summary ("1,240 photos, 85 videos from 3 cameras,
2014-2023") > the person picks **Everything** or chooses folders,
and can switch on **"Archive only"** for this import > Import > progress (the person may leave the
screen; a top-bar icon shows progress) > Done: "Show in Photo Gallery", "Show in Files", "Safely
remove".

Rules (stability first):

- **Idle queue** (owner rule): fingerprints, duplicate merging, the integrity re-check, preview
  building and any other work that is not needed right now wait until no transfer, backup,
  sorting or earlier job is running, and pause as soon as one starts.

- **The source device is never changed or emptied** in this version. Freeing the device is a
  later, separate, confirmed step.
- Every copied file is checked by size and date before it counts as copied (full fingerprint later, in the idle queue); an interrupted import
  (power cut, unplugged disk) resumes where it stopped and never leaves half files.
- Staging inside `@archive`, then an atomic move into place; memory use stays flat for tens of TB.
- Each import is written to the audit ledger (source, counts, time) and listed in an import
  history, so the person can see and undo an import (moves it to Trash).
- Metadata is read with a mature tool (ExifTool or the photo service's own extraction; VERIFY
  which, and pin it). No home-made metadata parser.

## 5. "Archive only" — T76

- A mark on a file, folder, camera, or date range: the files stay in the archive, are backed up,
  checked and searchable in Files, but do **not** appear in the gallery or on phones. Example uses:
  very old photos, an old camera's test shots, scans.
- Rules can apply to future imports too ("everything from this camera", "everything before 2010").
- Undo at any time from Files (sidebar "Archive only").
- Likely implementation: the photo service's own "archived" visibility (hides from the timeline);
  VERIFY that it also hides from the phone app, search and shared albums. In our screens the word
  is always "Archive only", never the photo service's term, to avoid a clash with the product name.

## 6. Premium: personal device spaces — T77 (future)

- Each household member can choose to see **only their own devices** in the gallery on this
  server (one photo-service user per person, devices assigned to a person).
- A person may protect their space with **its own encryption password**: their device folders are
  in a separate encrypted container, so other household members (and the server's main password)
  cannot open them. Their own 15-word recovery code applies.
- Hard rules: the project never holds a key (premium may add convenience, never the power to
  decrypt); no duplicate detection across spaces (it would reveal what another person has); the
  key design goes through block 5, an ADR and a security review, and is done by Claude with the
  reviewer only.
- VERIFY the container method (separate LUKS volume per space vs. other options) for RAID1,
  snapshots, scrub and growth.
- "Archive only" and personal spaces work together: a person can hide their own old files from
  their own gallery.

## 7. Far-future premium: full device backup — T78 (research only)

Back up a whole phone or computer including settings and app data, so a new device can be
restored from ALPArchive. Research first, because what is possible depends on the phone maker:
Android limits app-data backup without special access, and many apps opt out; iPhone full
backups over a cable are possible with open source tools (VERIFY current state). No promise to
users until the research shows it can be done reliably.

## 8. Proposed order

| Step | What | Why this order |
|---|---|---|
| 1 | ADR: folder layout (DECISION 1) | must be fixed before archives grow |
| 2 | Inbox sorter + import from USB disks and memory cards (T74) | biggest user value, reuses existing disk pages |
| 3 | Files view on the server screen (T73) and "archive only" (T76) | built on the layout and sorter |
| 4 | Import from cameras and phones by cable (T75); Files in the browser and phone app | needs device tools checked |
| 5 | Personal device spaces (T77, premium) | needs block 5 key work and a security review |
| 6 | Full device backup research (T78) | far future |

Suggested placement: steps 1-3 after the beta's phone backup works (not in 0.2.88 or 0.2.89,
which is remote access). Owner may reorder.

## 9. Acceptance tests (for when each step is built)

- Import of a test card with mixed cameras, missing dates, RAW+JPEG pairs, Live Photos and
  duplicates lands every file in the right folder, byte for byte, no duplicates (VM test).
- Unplug and power cut during import: resumes, no half files, counts correct.
- Source device unchanged after import (checksums before and after).
- A file marked "archive only" is missing from the gallery and the phone, present in Files search.
- Dropping files into Inbox: sorted, Inbox empty, message shown.
- Fingerprints: a file changed on disk behind the system's back is reported by the integrity check.
- Scale: 1 million files listed and searched in Files without the screen freezing (test data
  generated, within the 1 GB test-data rule by using small files).
