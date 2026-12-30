<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Stream D — Installer (block 7)

## Plan

0.3.65 field fixes, owner decision 2026-12-30 "setup may erase any disk with a warning and a second
confirmation, except the start stick and the disk of the running system" (branch `M/0365-setup`):

1. `alp_hw` disk rules: step 1 of a full install also offers a built-in disk with an old archive
   (destroy); the archive step also offers a built-in disk with Windows or macOS (delete).
2. `alp-installer`: `--delete-os` and `--destroy-archive` may be given once per disk. A disk not
   named is refused as before; the plan digest, `confirm_token` and the recheck are unchanged.
3. alpd: `delete_os` and `destroy_archive` are a name or a list. Settings "add a second disk" lists
   every disk, grey with a reason when it cannot join.
4. Screen: the second-disk step also shows disks that are not empty; picking one goes through the
   delete screens. An old archive inside the computer can be destroyed from the stick too.
5. Screen words: the page after the disk choice names the kind of disk; the bottom line of
   "Setting up ALP-OS" stands in the middle.
6. Tests: unit tests in each crate and the GTK test. No disk is written outside the VM harness.
7. Review fixes: an old ALP-OS that is not running can be erased when named (`--delete-os`); Settings
   sends `os_erase` for every system the check names, after the red pages.

0.2.87 `contract:` change CCR-F-01 (ADR 0032, photos disks chosen at the
first start of the installed system), branch `contract-archive-choose`:

1. `alp_hw::firstboot`: optional `archive = "choose"` (no members, no
   profile/digest fields); old seeds read as before. `alp-storage`
   `seed_check` refuses a seed without members.
2. `alp-installer`: `install --system X` (no `--data`/`--reopen`) plans the
   system disk only (system layout, plus the `alp-data` partition when the
   disk is big enough for both) and writes a "choose" seed. New path
   `StartPath::FirstStart` (`plan --first-start`, `first-start ...`): on
   the installed system, runs only while its seed says "choose"; data
   disks are planned and erased exactly like keep-running (fresh plan,
   `confirm_token`, recheck, by-id check, device guard); no data disk =
   "this disk" (the system disk's own empty `alp-data` partition, never
   repartitioned); `--reopen` opens an old archive. Writes a normal seed
   (members, `plan_digest`) atomically over the "choose" seed; first start
   then runs today's seed path (`seed_check`: `check_member`, digest).
3. alpd: `state.pool = "choose"`; `install/plan|start {"first_start":
   true}` only while the seed says "choose"; `create-pool` refuses it.
4. Screen (installed): password -> photos page (install pages' photos
   list, "this disk" when nothing ticked) -> erase confirm (slide when a
   disk holds files) -> encrypt -> keep-open -> password sent -> disks
   prepared -> archive made (or the words for an old archive).
5. Tests: unit tests in every crate; T-INST-01/02/04 choose at first start
   (CI only, no KVM here).

0.2.8 (ADR 0028): [docs/plans/0.2.8-installer.md](../plans/0.2.8-installer.md)
(disk discovery, operating-system detection, two start paths, pool plan,
tens of TB, VERIFY status).

## Status

- Audit findings 6, 7, 13 (2026-12-23, branch `M/audit-installer`, ADR 0069):
  a marked install with anything on its index or photo partition is never
  offered for erasing; built-in eMMC counts as an internal disk (the kernel's
  `device/type`); the start file, `loader.conf`, the version and old archive
  disks are checked before the first erase, and an updated stick's start file
  is found on `alp-boot`. After the review: no update and install together
  (alpd refuses, and the installer takes the update lock while it reads the
  stick), the disks are checked last before the erase, a system in use loses a
  leftover mark, and `ALP-INST-411` says when nothing was erased. Unit tests
  only; eMMC and an install from an updated stick have not run on a real
  computer or in a VM.
- 0.2.87 CCR-F-01 (2026-12-01, branch `contract-archive-choose`): steps
  1-5 of the plan above done; unit tests pass locally; T-INST-01/02/04
  updated, CI only (no KVM here). Open: contract rule 3's ledger events are
  not written by any first start (sequence 0 evidence), reported.

- Done: `alp_hw::inspect::blockdev` parses `lsblk --json` (and
  `blkid -p -o export`), lists every disk with its roles or one reason,
  greys out disks with an operating system, never offers the start stick.
  Unit tests over committed fixtures (`crates/alp-hw/tests/fixtures/lsblk/`).
  New code `ALP-INST-400` (disk list unreadable).
- Done: `alp_installer::plan` (install plan for both paths, erase list,
  strict re-check, codes `ALP-INST-401`/`402`) and
  `alp_installer::capacity` (usable bytes). Unit tests only.
- Done: `alp_installer::exec` (executor through `run::Runner`, preflight
  with re-check and by-id comparison, device guard, codes
  `ALP-INST-403`..`408`), `seed.rs` (seed TOML), scripted `alp-installer`
  CLI, `tests/vm/t-inst-01.sh` (CI only).
- Block 4's `PlanDigest for PoolPlan` now exists, so the preflight passes
  `ALP-INST-407`. Still blocked on stream A: the image must ship the
  installer, `install-layout` and install-time sysupdate definitions
  (stream A).
- Next: install-time sysupdate spike with stream A; T-INST-02..05.

## Open problems

- Owner questions answered 2026-11-24 (files: offered with warning and
  slide; data minimum 32 GB; LUKS greyed out).
- Stream A: the 0.2.8 stick needs an `alp-state` partition for the
  keep-running path.
- VERIFY items listed in the plan (util-linux 2.41 on trixie, `TRAN` for
  SD cards, blkid without JSON).

## Contract change requests

- **CCR-D-0034: firstboot-seed rule 10 (setup v3, ADR 0034, owner
  2026-12-05).** Installers no longer write `archive = "choose"` (every
  choice is made before installing; `install --system X` with no `--data`
  keeps the photos on the system disk). Readers keep accepting a "choose"
  seed for one release (0.2.87 installs), so `FirstbootSeed` and
  `alp-installer first-start` stay unchanged. New: on an install the seed
  with members is consumed from the stick before the restart (`alpctl live
  target prepare`), so the installed system normally starts with a pool
  record and no seed; rules 2 to 9 apply unchanged to that run. Users to
  update: none in code (the format is unchanged). Applied in the same
  branch with the lead's approval (coordinator, 2026-12-05).

- **Hardware profile: data disk minimum** (owner set 32 GB on 2026-11-24).
  Change: add `pub min_data_disk_bytes: u64` to `HardwareProfile`
  (`crates/alp-hw/src/profile.rs`) and `min_data_disk_bytes =
  32_000_000_000` to `profiles/generic-x86_64.toml`. Users to update in
  the same `contract:` PR: none construct `HardwareProfile` today (no
  loader yet); `alp_live::live::minimums` reads keys by name and is not
  affected; `alp_installer::plan::MIN_DATA_DISK_BYTES` is replaced by the
  profile value. Until then the constant is used.
