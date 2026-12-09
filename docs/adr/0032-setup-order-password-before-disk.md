<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0032 — Setup order: password, then photos disk, then encrypt or keep open

- **Status:** accepted 2026-12-01 (owner approved the flow). Stick path:
  screen only. Install path: the `contract:` change CCR-F-01
  (`docs/streams/f-ui.md`, `docs/contracts/firstboot-seed.md` rule 10),
  branch `contract-archive-choose`.
- **Date:** 2026-12-01
- **Spec reference:** blocks 3 and 4 (installer, first boot, pool), block 8
  (screen); ADRs 0016, 0029; `docs/contracts/firstboot-seed.md`

## Context

Until 0.2.86 the first setup asked "encrypt or keep open" before the
password, and on an install the photos disks were picked together with the
system disk, before installing. The owner approved a new order for 0.2.87
on both paths: where ALPArchive runs, then the password, then where the
photos are kept, then encrypt or keep open (encryption protects the
archive, not the system disk).

alpd fixes the protection level when the password is sent
(`POST live/password/setup`, `protection: "console"` for open files), and
`archive/create` / `archive/create-pool` follow that level. Until the
password exists (`lock.state = setup`) the local screen may read
`archive/candidates`.

## Decision

Stick path (done): the screen checks and holds the typed password in memory
(`Zeroizing`, never written, wiped when setup moves on), asks where the
photos go (`archive/candidates`, the folder on a disk, the whole-disk
choice, or Later), then encrypt or keep open (skipped for the whole disk,
which is always encrypted), then "Keep your files open?" only for open
files. Only then it sends `password/setup` with the chosen protection and
right after it `archive/create` for the picked folder, or opens the install
pages' pool list, which erases only after its own confirm (fresh plan and
slide). The API calls and their order are the same as in 0.2.86, so alpd
does not change.

"No password" (owner, 2026-12-01): running from the stick, the "Keep your
files open?" confirm also offers "Use no password" with a plain warning
(anyone at this computer can change settings; the maintenance login stays
off until a password is set). It sends protection `none` (no admin
password is written, so there is no tty2 login); never with encryption.

Install path (accepted, CCR-F-01): the install pages ask only "Which disk
should ALPArchive go on?" and the erase confirm. `alp-installer install
--system X` (no `--data`, no `--reopen`) erases the system disk only, gives
it its `alp-data` partition when it is big enough for both (so "this disk"
never needs the running disk repartitioned), and writes a seed that says
`archive = "choose"` (no members, no digest). On the installed system
`state.pool` is `choose` and the screen goes: password (held in memory,
not sent), "Where should your photos be kept?" (the install pages' photos
list: no disk ticked keeps them on this disk; ticked disks, two or more
keep a copy on each; or "Open your old archive"), the erase confirm (slide
when a disk holds files; skipped when nothing is erased), "Encrypt your
photos, or keep them open?", "Keep your files open?" (with "Use no
password", only for open files), then `password/setup`, then
`install/start {"first_start": true, ...}` with the confirm token of the
plan shown, then `archive/create-pool` (or the 15 words for an old
encrypted archive). The disks are prepared by the same installer program
and code path as keep-running on the stick (`StartPath::FirstStart`):
a fresh discovery, the plan made again and compared, the confirm token
(plan and every erased disk's by-id name, serial and size) recomputed, the
device guard (only disks in the erase list are named), never the disk the
system runs from or a disk holding another system. The installer then
writes a seed with members and `plan_digest` over the "choose" seed (beside
it, then renamed), and `create-pool` runs today's first-boot path
unchanged: `seed_check` rediscovers every member, `safety::check_member`,
recomputes the digest and refuses on any difference. alpd accepts
`first_start` only while the seed says "choose", and the installer checks
the seed again itself.

Kept as it was: the confirmation evidence is the seed's digest (ledger
sequence 0); no ledger entry is written by the first start on any path
yet (contract rule 3 describes one; see Consequences).

## Consequences

- A screen restart between the password and the last answer loses the
  typed password; nothing was sent, the person types it again.
- The password stays in memory a little longer (seconds to minutes) than
  before; it was already kept for the recovery step.
- "Open your old archive" on the stick is not offered yet: it needs a
  words (or old password) page on the stick driving `archive/recover`.
- Installed path: the system disk's `alp-data` partition is made at
  install whenever the disk is big enough, so with other disks chosen
  that space stays unused (before 0.2.87 it stayed unpartitioned: the
  same space either way). A system disk between the system minimum and
  the system-plus-photos minimum cannot keep the photos ("this disk" is
  refused with a plain message).
- Once the disks are prepared the choice is fixed (the seed has members);
  if making the archive then fails, the retry uses the same disks, as on
  the old install path.
- The installer CLI still accepts `--data`/`--reopen` at install time
  (old seeds, T-SCREEN-02, T-IMMICH-03); the screen no longer sends them.
- Review round (2026-12-01) fixes: keep-running refuses to write over
  any seed (readable or not) or an archive, in alpd and the installer
  (fail closed); alpd takes `install/start` at the first start only after
  `password/setup` (the plan may be shown before); a photos disk that was
  partitioned but never made into an archive (power cut) is offered
  again with the strong warning; an install leaving the photos for later
  is refused before erasing when the system disk has no room for photos
  and no other disk is connected for them.
- Contract rule 3 says first boot writes `LedgerEvent::FirstBoot` and
  `OperationConfirmed` before the pool; the code never did (no ledger on
  the system yet; `seed_check` uses sequence 0). Unchanged here; reported
  to the lead.
