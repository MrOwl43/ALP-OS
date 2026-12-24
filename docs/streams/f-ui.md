<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Stream F (screen and console UI): notes

## Files page: memory, recycle bin count, Secret folder names (branch M/fix14-files)

Small pictures are unpacked at the tile's size (`picker::read_small`, one at a time) and at most 256 MiB of
them are cached. The recycle bin and its warning use `gallery/trash/count`; without it nothing is offered for
emptying. The lock and every reload drop the Columns cache. Display test: `files3::checks`, from `lockdown.rs`.
Settings > People cuts each face on the worker and keeps only the small face, at most 1,000 (`people_page.rs`).

## Keyboard-only setup and the five second hold (branch M/fix-0295-screens)

Owner, 0.2.95 laptop test. `keynav.rs`: a safe focus when a page has none, never a deleting button when GTK
picks by itself, Escape presses Back or Cancel (a Back with words only carries `way-back`).
`style/held.rs`: a held Enter presses no button. Tests, from the display test in `lockdown.rs`: `keytests.rs`
(the rules) and `keywalk.rs` (the real setup pages: every control reached, ring, first focus, Back, the delete
wizard's Tab block). Limits: keys are GTK's signals sent by hand, no real keyboard; Enter and Space on a focused
button are GTK's own and not simulated; pages are filled with made-up data, not reached one from the next.

## Screens for replacing a broken disk (branch M/replace-screens, ADR 0068)

The "Add a hard disk" pages do both; `add_disk_view.rs` decides (unit tests), `add_disk.rs` draws. A smaller new disk is
warned of under its card and before the password, also when adding (owner 2026-12-23). The home banner and the archive's
message say Settings > Backup Disk. Not looked at on a display: the screen has no picture mode.

## Plan: 0.2.93 laptop test, setup disk loop (branch M/f093-setup)

Owner report: after "Ready to set up" (Keep on the stick, two copies,
encrypted) a short wait, a flash of the sign-in page, then the old Where
page; "Set up later" there did nothing; the 3-word check could be skipped.

Root cause (boot-log-2.txt, 15:48:41-15:49:24 password/setup, no
`archive.create` or installer line until the owner's own retry at 16:11):
`password/setup` mounts the new index before it answers with the session
cookie. alpd answers state reads in between as signed out
(`console.state` `locked`), so `step` is `None`; `SetupUi::show(None)`
dropped the held disk answer (`chosen`) and the wait, and main.rs showed
the sign-in page. The answer then found no pick: nothing was erased, and
the next read (`pool` none, no archive) showed the Where page after the
password. There "Later" sent `skipped: where`; setup was over (`None`) but
the Where page is not a setup page, so nothing replaced it.

- `model.rs` `setup::holds_signed_out` (+ `PwSave`): a signed-out read
  while `password/setup` is out, or up to 10 s after its answer (a read
  sent before the cookie came), keeps the wait page and every answer.
  `setup.rs` tracks the password request; `main.rs` holds before anything
  else reacts. Unit tests.
- `bootpage.rs` `setup_over_covers`: setup over, the setup's Where page
  (not opened from Settings) gives way to home. Unit test.
- 3-word check (owner 0.2.93: no skip): the screen's and the web console's
  "Skip this check" go; alpd refuses `skip_check` on `recovery/commit` and
  `install/words/commit`. Unit tests updated.
- VM: the scenarios drive alpd's API, not the screen's pages; the screen
  logic is covered by unit tests (see the report).

## Plan: second copy (two-disk mirror) back in setup (branch M/b4-setup-mirror)

Owner: the two-disk copy goes "back in setup", off by default, under the one
disk list of cc3af12 (which stays as it is). No new storage logic: two names
in `data` of `install/plan` / `install/start` (keep running) already make a
Btrfs raid1 pool of two LUKS2 disks (`alp-installer` `ProfileChoice::Auto`:
one disk `dup`, two `raid1`; T-INST-02 covers the installed case).

- `model.rs` `place`: `SecondCopy` (off by default, second disk name),
  `copy_offer` (Ready with one row per other erasable disk / TooFew / FirstCannot),
  `SecondCopy::fit` (drops a second disk that is no longer offered, picks the
  only one), `mirror_pair`. Unit tests.
- `where_page.rs`: under the list a switch row "Keep a second copy on another
  disk", a second radio list of the other erasable disks (same words and
  warnings as the first list), a one-line reason when it cannot be used; only in
  the first setup (`pre`). `Pick::Erase` carries one or two disks.
- `install.rs` `erase_picked`: one or two disks; starts at once only when the
  fresh plan erases exactly those disks with the confirmed contents.
- `setup.rs` "Ready to set up": both disks named, formatting explained for both,
  the slide as before.
- `en.json`: new `where.copy.*` and `summary.format.*2` texts.
- T-SCREEN-04 (own CI groups `installed-d`, encrypted half, and `installed-e`, unencrypted half; `installed-c` is near the hour):
  keep on the stick with two disks, encrypted and not, each restarted: RAID1
  data, metadata and system with no single/DUP chunk, two devices, LUKS (or
  plain) on both chosen disks, both reopened after the restart (CI only).
- Review fixes: a second disk that vanishes is dropped, never swapped (picked
  for the person only when the switch is turned on and one disk is offered);
  the unasked start also needs the same model and exact size per disk and
  `raid1` for two disks; Back from the install confirm page (plan changed)
  gives the after-password Where page; forgetting the answers turns the
  switch off.
- Not here: "add a disk later" (T82).

## 0.2.92 test: one disk choice in setup (branch M/fix-0292-setupdisk)

Why two windows existed: the Where page listed folder places (partitions,
`archive/candidates`) and had an "Erase a disk" button; that button, picked
before the password and the encrypt question, opened the install pages'
disk list (`install/disks`, whole disks, only usable ones, no greyed rows)
after the password was sent. Two different lists, two rule sets, the second
asked after the first, and Back from it left the Where page without Back.

Now (first setup on the stick): `where_page.rs` shows ONE list built by
`model::place::rows` from both answers: a folder row per usable place (nothing
erased; the same disk can be erased instead when encryption is chosen), a
whole-disk row for a USB or internal disk without a usable place (not a Windows
or macOS disk, never the stick), greyed rows with one reason each. Encrypt
answer next; `Pick::effective` turns a folder on an erasable disk into the whole
disk when encryption is chosen. The "Ready to set up" page then always explains
formatting and asks for the slide when a disk is erased; after the password,
`install.rs` `erase_picked` plans again and starts at once when the plan erases
exactly the confirmed disk (otherwise the install confirm page shows). Settings
keeps the old list and the "Erase a disk" button. Two-disk mirrors were
then no longer offered in setup (Settings only); back since 0.2.93 as the
"Keep a second copy" switch under the list (plan at the top). No-internal-disk: the Storage check is
a note, not a failure, on the start stick (`alp-hw` `assess`).

## Plan: 0.2.87 setup order (owner approved 2026-12-01)

Approved order: Welcome, Network, "Where should ALPArchive run?", then
password, photos disk, "encrypt or keep open" (ADR 0032).

Stick path (screen only, done on `ui-0287`):

- Files: `crates/alp-screen/src/setup.rs` (password held in memory until
  the encrypt answer, then `password/setup`; step numbers `page_step`),
  `where_page.rs` (before-password form: `Pick` Folder / Pool / Later),
  `main.rs` (wiring), `ui/live/i18n/en.json` (`protect.title2`).
- No new crates. No alpd change: the screen still sends
  `password/setup` and then `archive/create` (or opens the install pages'
  pool list, which erases only after its own confirm), the same API calls
  in the same order as 0.2.86, so the VM tests that drive the API
  (T-UI-02, T-INST-04, T-SCREEN-01/02) need no change.
- Tests: `setup::tests::steps_follow_the_0_2_87_order`; mock walks at
  1366x768 and 1280x720.

Install path (photos disk chosen after the restart): blocked on the
contract change request below; the installer still asks the photos disks
before installing.

## Contract change requests

### CCR-F-01: first-boot seed without archive disks ("choose at first start")

Status: done 2026-12-01 as a `contract:` change (branch
`contract-archive-choose`; contract rule 10, ADR 0032 accepted). Differences
from the proposal below: no new `archive/plan-pool` route; the disks are
planned and prepared by `install/plan` and `install/start` with
`{"first_start": true, "data"|"reopen"}` (alp-installer `first-start`,
the keep-running code path with its confirm token), and `create-pool`
then runs unchanged from the seed with members. The erase confirm comes
right after the photos page, before the encrypt question.

Contract: `docs/contracts/firstboot-seed.md`, `alp_hw::firstboot::FirstbootSeed`
(owners: stream D installer, stream C storage). Needed for the owner's
approved 0.2.87 install order (ADR 0032): the photos disks are chosen on
the installed system, after the password, not before the install.

Proposed change:

1. Seed: optional `archive = "choose"` (absent means today's behaviour;
   `format_version` stays 1). With it, `members` is empty and
   `plan_digest`, `data_profile`, `metadata_profile`, `usable_bytes`,
   `protection` are absent; rules 2 and 3 apply only when members exist.
   `reopen = true` and `archive = "choose"` are mutually exclusive.
2. Installer: `install/plan` and `install/start` accept "system disk only,
   archive chosen at first start"; the plan then erases only the system
   disk. Today "no data disk ticked" already means "archive on the system
   disk", so the new marker must be explicit, not inferred.
3. alpd (installed system, `archive = "choose"`): after `password/setup`
   a step `setup.archive = "choose"`; `GET install/disks` data-disk roles
   (or `archive/candidates`) list the disks; a new
   `POST archive/plan-pool {disks[], keep_on_system}` returns the erase
   list, a fresh plan digest and a confirm token; `archive/create-pool`
   takes `{plan_digest, confirm_token}` and then, exactly as first boot
   does today: rediscovers every disk, runs `safety::check_member` on each,
   recomputes the digest and requires it to match, writes
   `LedgerEvent::OperationConfirmed { action: "create-pool", plan_digest }`
   and only then erases. Reopening an old archive moves here too (the
   disks found with an old `alp-pool` are offered as "Open your old
   archive", then the 15 words).
4. Screen: the "Where should your photos be kept?" page (this disk / other
   disks, two or more keep a copy on each / open old archive) after the
   password on the installed system, then the erase confirm (fresh digest,
   slide), then encrypt or keep open, then `password/setup` and
   `archive/create-pool`.

Tests to change with it: T-INST-01 (seed with `archive = "choose"`),
T-INST-02 (data disks chosen at first start instead of `--data`),
T-INST-04 (open files, data disk chosen at first start), the reopen VM
case, the T-UI/T-SCREEN setup walks, `crates/alp-hw` seed round-trip
tests, `alp-live` pool tests.

Safety guarantees kept: nothing is erased without an on-screen confirm of
a plan computed at that moment; every disk passes `check_member`; the
ledger records the confirmed digest before any write.
