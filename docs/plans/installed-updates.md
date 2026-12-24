<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Plan: updates for an installed computer (spec block 2, audit finding 10)

Status: plan only, 2026-12-23. Nothing here is built. Owner, 2026-12-23: decision 1 is yes, updates of installed
computers wait for the rescue stick. The other decisions in the last section are open.
**[not verified]** marks behaviour nobody has tried yet; "tried" means tried for this plan in a Debian trixie container
(systemd 257, kernel 7.0.14) on small virtual disks.

## Why

Updates in place (ADR 0026) work on a stick of 32 GB or more. A computer ALP-OS was installed on is refused
(`update.unsupported`), and the installer does not touch a disk that already holds ALP-OS. So an installed computer
stays on its first version and gets no security fixes.

## What is there, and what is missing

| Part | Stick | Installed disk (contract `disk-layout.md`) | Missing |
|---|---|---|---|
| Two system slots | labels `alp-root-<v>` | 8 GiB, labels `alp-os_<v>` and `_empty` | definitions with these labels |
| Start files | own partition `alp-boot` | the start partition (ESP, 1 GiB) | `update.rs` only looks for `alp-boot` |
| Files, signature, address | the one address `updates`, shared with Live | an address of its own is not decided yet | owner |
| Three tries, then back | `systemd-bless-boot.service` | the same unit | must mount the start partition |
| Damaged start partition | write the stick again | nothing | "Update this computer" |
| Gallery after an update | starts at once | starts at once | must wait, and keep a way back |

Tried with the installed labels: today's definitions are refused (fewer than two matching slots). With `alp-os_@v` and
`alp-os_@v_verity` two updates in a row work, the running version stays, and the old start file is removed.

## The smallest safe way

1. **A second set of definitions** (`/usr/lib/alp/sysupdate-installed.d`, passed with `--definitions=`): same source,
   the labels above, start file in `/EFI/Linux` of the start partition. That `PathRelativeTo=boot` and
   `systemd-bless-boot` take that partition when it is mounted at `/boot` is **[not verified]**.
2. **`update.rs` chooses by the disk it runs from.** Lock, progress, checks and messages stay. No own updater.
3. **"Update this computer" from a stick:** the stick finds an installed ALP-OS, writes its version into the slot that
   is not the newest good one, and makes the start partition again (boot loader and start files). Photos, settings and
   the other slot stay. It rescues a computer that no longer starts, and brings computers installed earlier to a
   version that can update itself. **Updates are not switched on for installed computers before this works.**
4. systemd-boot itself is changed only by point 3 in this plan, never by an update in place.

**When it installs:** only when asked (decision 2). Spec block 2: not while a phone backup is running. Writing the slot
does not disturb a backup, the restart does. So the restart waits until no photo has arrived for two minutes and says
"Your phone is still backing up"; the person can restart anyway. alpd cannot tell this today (`last_upload` is always
empty), so that signal is part of the work, for the stick too.

**Going back by itself:** as on the stick, three tries, then the old version. It stays in its slot until the next
update. "Healthy" means that the system started and alpd answers, not that the photo service works.

**Power cut**
- While a slot is written: the running version is untouched and the new one is offered again (T-UPD-04, same tool).
- While the start file is written: the new risk. It shares a FAT partition with the boot loader. It is written under a
  temporary name and the partition is mounted for seconds, but a cut can damage FAT so that nothing starts. No update
  on the disk itself can repair that; the stick of point 3 can.
- During the first start of a new version: that start uses one try.

**Disk full:** the slots have a fixed size and the download goes straight into them, so a full archive never stops the
system update. CI refuses to build a system above 7.5 GiB (1.7 GiB in 0.2.95). A start file was 57 MiB in 0.2.95; two
fit easily. If one does not, the running version stays.

## The gallery

An update never writes to the photo files. The risk is the gallery's database: a newer photo service changes it at its
first start, and the older one may not read it any more (Immich and going back: **[not verified]**; the spec asks for
an ADR). Since ADR 0053 the archive opens by itself after a planned restart, so this could happen before the new
version is marked good. The stick has the same gap. For both, wherever the database is (a pool's `@immich`, or the
index of a stick with a folder archive):

1. **Wait.** On a start that is not marked good yet, the photo service waits for that (about ten minutes at most).
2. **Copy, only when the photo service's version changed.** Before the new one starts, the `postgres` folder is copied
   beside it with `cp --reflink=always`, photo service stopped. Only the database, not the container images, thumbnails
   or photos. Tried on Btrfs: 150 MB in 50 ms, no extra space at first; a folder without copy-on-write needs a target
   with the same setting. The copy grows to at most the size of the old database as the new one is changed.
3. **Room, only then:** free space of twice the database, at least 2 GiB. With less, the new photo service does not
   start and says so; the database is unchanged, so the person can free space or go back to the version before.
4. **An older photo service meets a newer database:**
   - *The newer version was never marked good* (its mark was lost in a power cut): the copy is put back by itself.
   - *In every other case* (someone chose the older version in the start menu): the photo service does not start. The
     screen says "Your gallery was changed by version X. Restart and choose version X." Nothing is changed or lost, and
     the gallery works again in version X.
5. **The newer database set aside in the first case is never used again by itself.** When a newer version runs, it
   changes the database that was put back, because that one has everything added since. The one set aside is only for
   help by hand. Photos that arrived in between are safe as files, but missing in the gallery until added again.
6. Both copies are removed after the next good update, or after 14 days.

Settings files: a version must be able to read what the version after it wrote. Every change of format needs a test.

## Tests on CI (new group `installed-disk-update`; two image builds and one install)

| Test | Shows |
|---|---|
| T-UPD-06 | Install, update, restart: marked good, the archive opens, photos and paired phone are there. A second update uses the first slot |
| T-UPD-07 | A damaged new version, and one whose alpd fails: after three tries the old one runs, the archive opens |
| T-UPD-08 | Power cut while the slot, and many times while the start file, is written: the old version starts, or T-UPD-12 repairs it |
| T-UPD-09 | Another photo service: copied first. Never marked good: the copy is back, the newer database is set aside. Chosen in the start menu: it refuses and says why, and version X works again. No photo file lost. On a pool, and on a stick with a folder archive |
| T-UPD-10 | Too little room: a new photo service refuses to change the database; the same photo service updates on a full archive |
| T-UPD-11 | A wrong signature and the other product's files are refused |
| T-UPD-12 | "Update this computer": a wiped start partition is made again, an older install is updated, photos and settings stay |
| T-UPD-13 | A restart for an update waits while a phone uploads, and goes on two minutes after the last photo |

## Work in small pull requests, in this order (sizes are guesses)

1. Definitions, `update.rs`, the unit, the contract, the screen's words ("on the stick"): about 200 lines. Switched off.
2. "Update this computer" from a stick, with T-UPD-12: about 400 lines.
3. The gallery waits, copy, refusing, putting back, ADR, T-UPD-09 and 10: about 400 lines. Closes the stick's gap.
4. The restart waits for a phone backup, T-UPD-13: about 120 lines.
5. T-UPD-06, 07, 08, 11 and the CI group; then switch it on: about 300 lines.

**Conditions.** First release of the installed version at all: T-UPD-01 to 05 green with it on a stick (CI group
`installed-update`, proposed, not taken in). Updates on installed computers: 1 to 5 done. A release with another photo service: 3 done.

## Decisions for the owner

1. **May updates on installed computers wait until "Update this computer" from a stick works?** Without it, a power cut
   in the wrong second can leave a computer that only a full reinstall repairs, and computers installed up to now never
   get an update. With it, updates come one step later. *Recommendation: yes, wait.* Test computers without real photos
   can be erased with another tool and installed again meanwhile.
2. **When are updates installed?** (a) When someone presses Update, as decided for the alpha. (b) By itself at night, as
   the spec says. *Recommendation: (a) until the beta, then (b) with a switch: many homes would never press it.*
3. **A button "Go back to the version before"?** The gallery would go back to the day of the update. *Recommendation:
   not in the first version.*
4. **How long to keep the copy of the gallery's database?** *Recommendation: 14 days or until the next good update.*
