<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Plan: updates for an installed computer (spec block 2, audit finding 10)

Status: plan only, 2026-12-23. Nothing here is built. Waits for the owner's decisions (last section).
**[not verified]** marks upstream behaviour nobody has tried yet; "tried" means tried for this plan with
systemd 257 (Debian trixie) in a container, on a virtual disk with small test partitions.

## Why

Updates in place (ADR 0026) work on a stick of 32 GB or more. A computer ALP-OS was installed on is refused
(`update.unsupported`), and the installer does not touch a disk that already holds ALP-OS. So an installed computer
stays on its first version and gets no security fixes.

## What is there, and what is missing

| Part | Stick | Installed disk (contract `disk-layout.md`) | Missing |
|---|---|---|---|
| Two system slots | made at first start, labels `alp-root-<v>` | made by the installer, 8 GiB, labels `alp-os_<v>` and `_empty` | definitions with the installed labels |
| Start files | own partition `alp-boot` | the ESP, 1 GiB | `update.rs` only looks for `alp-boot` |
| Update files, signature, address | `updates-alp-os` (ADR 0067) | the same files fit | nothing |
| Three tries, then back | `systemd-bless-boot.service` | the same unit | must mount the ESP |
| Photo service after an update | starts at once | starts at once | must wait, and keep a way back |

Tried, on a disk with the installed labels:
- With today's definitions sysupdate refuses: fewer than two slots match `alp-root-@v`.
- With `alp-os_@v` and `alp-os_@v_verity` two updates in a row work: 0.2.96 goes into the empty slot, 0.2.97 into
  the slot of 0.2.95; the running version stays, and the old start file is removed.

## The smallest safe way

1. **A second set of definitions** for the installed disk (`/usr/lib/alp/sysupdate-installed.d`, passed with
   `--definitions=`): the same source, target labels as above, start file in `/EFI/Linux` of the ESP. systemd documents
   `PathRelativeTo=boot` as "the ESP or XBOOTLDR"; that it takes the ESP on this disk is **[not verified]**.
2. **`update.rs` chooses by the disk it runs from:** `alp-boot` on a stick, the ESP on an installed disk. Everything
   else (lock, progress, check, messages) stays. No own updater.
3. **The ESP is mounted only for the moment** a start file is written or marked good. That `systemd-bless-boot`
   accepts the ESP mounted at `/boot` is **[not verified]**.
4. systemd-boot itself is not updated in this step. A fix in the boot loader would not reach installed computers;
   that needs its own plan (two copies, never both changed at once).

### Going back by itself

As on the stick: a new version has three tries. If the computer does not start, or alpd does not answer, it restarts;
after the third try the old version starts. The old version stays in its slot until the update after it. Known
limit: "healthy" means that the system started and alpd answers, not that the photo service works.

### Power cut

- While a slot is written: the running version is untouched. The half-written slot is not used, and the version is
  offered again (T-UPD-04 shows this on the stick; same tool).
- While the start file is written: this is the one new risk. On the installed disk the start files share the FAT
  partition with the boot loader. The write goes to a temporary name first, and the partition is mounted for seconds
  only, but a cut can damage FAT. T-UPD-08 cuts at that moment, many times.
- During the first start of the new version: that start uses one try.

### Disk full

- The slots have a fixed size, and the download goes straight into the slot, so a full archive cannot stop an update.
  A system larger than 8 GiB would fail while writing. CI must refuse to build one above 7.5 GiB.
- The ESP holds two start files. One was 57 MiB in 0.2.95 (measured), so there is room. If there is none, the update
  fails before the new version can be started, and the running one stays.
- The copy of the gallery (below) needs free space in the archive as the gallery changes. With less than 5 GiB free,
  the update is refused with a clear message.

## The photo service and the archive

An update never writes to the photos, the archive disks, the settings or the encrypted index partition. The risk is
the **gallery's database**: a newer photo service changes it at its first start, and the old one may then not read it
(Immich does not support going back to an older version: **[not verified]**; the spec asks for an ADR on this).

After a planned restart the archive now opens by itself (ADR 0051), so the new photo service could change the database
before the new version is marked good. If that version then fails, the old one starts with a database it cannot read.
**The stick has the same gap today.** So:

1. On a start that is not marked good yet, the photo service waits for that (at most about ten minutes).
2. Before a photo service of another version starts for the first time, the gallery's folder (`@immich` on the archive)
   is copied as a Btrfs snapshot, with the photo service stopped. This takes seconds and almost no space.
3. If an older photo service starts than the one that wrote the database, the snapshot is put back. The newer database
   is kept aside, never deleted. Photos that arrived in between are safe as files, but the gallery does not list them
   until they are added again.
4. The snapshot is removed after the next good update, or after 14 days.

Settings files: a version must be able to read what the version after it wrote. Every change of format needs a test.

## Tests on CI (new group `update-installed`; two image builds and one install)

| Test | Shows |
|---|---|
| T-UPD-06 | Install, update, restart: new version, marked good, the archive opens, the photos and the paired phone are there. A second update goes into the first slot |
| T-UPD-07 | A damaged new version, and one whose alpd fails: after three tries the old version runs, the archive opens |
| T-UPD-08 | Power cut while the slot, and while the start file, is written: the old version starts, installing again works |
| T-UPD-09 | A new version with another photo service: the database is copied first, going back gives the old gallery, no photo file is lost |
| T-UPD-10 | Almost full archive, a system larger than the slot, no room on the ESP: refused, nothing changed |
| T-UPD-11 | A wrong signature and the other product's files are refused on an installed computer too |

## Work in small pull requests (sizes are guesses)

1. Definitions, `update.rs`, the unit, the contract and the screen's words ("on the stick"): about 200 lines. It stays
   switched off (`supported` false).
2. T-UPD-06, 07, 08, 10, 11 and the CI group, then switch it on: about 300 lines of test.
3. The photo service waits, snapshot, putting back, ADR, T-UPD-09: about 350 lines. This also closes the stick's gap.
4. "Update this computer" from a stick (decision 1): about 350 lines with its screen and test.

No release for installed computers before 1 and 2 are green; none that changes the photo service before 3.

## Decisions for the owner

1. **Computers installed up to now cannot learn this by themselves.** (a) Start them once from a new stick that offers
   "Update the ALP-OS on this computer": photos and settings stay, and it later rescues a computer that no longer
   starts. (b) Erase the disk with another tool and install again: no extra work, but everything on it is lost,
   including the photos when they are on the same disk. *Recommendation: (b) for test computers without real photos; build (a) before the
   beta.*
2. **When are updates installed?** (a) Only when someone presses Update, as decided for the alpha. (b) By itself at
   night, as the spec says. *Recommendation: (a) until the beta, then (b) as the default with a switch: many homes would
   never press it.*
3. **A button "Go back to the version before"?** Going back by itself covers a computer that does not start. A button
   also helps when something else is wrong, but the gallery then goes back to the day of the update.
   *Recommendation: not in the first version.*
4. **How long to keep the copy of the gallery from before an update?** Longer means more safety and more space.
   *Recommendation: 14 days or until the next good update, whichever comes first.*
