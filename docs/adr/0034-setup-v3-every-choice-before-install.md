<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0034 — Setup v3: every choice before installing, archive prepared from the stick

- **Status:** Accepted 2026-12-05 (owner approved the flow, the spec edit
  for blocks 5 and 7, and the four recommendations below).
- **Date:** 2026-12-05
- **Supersedes:** ADR 0032's install path ("photos disks chosen after the
  restart", CCR-F-01). ADR 0032's stick path stays, only re-ordered.
- **Spec reference:** blocks 5 and 7 (keys, first boot), block 8 (screen);
  ADRs 0011, 0012, 0013, 0016, 0028, 0029, 0032;
  `docs/contracts/firstboot-seed.md`. Plan: `docs/plans/0.2.88-setup-v3.md`.

## Context

The owner tested 0.2.87. Asking for the photos disks only after the restart
splits setup in two halves and means the password crosses the restart (typed
on the stick, typed again on the disk). The approved v3 flow asks every
question first, while still running from the stick, then does the work in one
loading screen, then shows the 15 words (encrypting people only), then
restarts into a finished system ("All ready! Connect a phone?").

## Decision

1. **Order.** Welcome (computer check, scale from 50%) → network (cable
   first, or Wi-Fi) → time zone → where ALPArchive runs (install / keep on
   the stick; install: which disk, erase warning) → system password, or
   "Continue without a password" behind a slide-confirm page → where the
   photos are kept (erase warning) → "Encrypt your archive?" (own page,
   slide; encrypting asks the password again; impossible without a
   password) → one loading screen → 15 words + typed-back check (encrypt
   only) → restart (install only) → "All ready! Connect a phone?" → Home.
2. **Nothing is sent before the loading screen.** The screen keeps every
   choice in one in-memory draft (`SetupDraft`); Back moves a cursor over
   the draft and never clears it. A later choice is cleared only when an
   earlier change makes it impossible (for example "no password" clears
   "encrypt"), and the page says so. The password is held as
   `Zeroizing<String>` and never written to disk.
3. **Install path: one erase, one installer run.** `alp-installer install
   --system X [--data D]...` (the pre-0.2.87 path, still in the CLI) erases
   the system disk and the chosen photos disks after the existing checks
   (fresh discovery, plan made again, confirm token over the plan and every
   erased disk's by-id, serial and size, device guard, never the running
   stick or a disk holding another system) and writes a seed **with
   members** and `plan_digest`. Seeds with `archive = "choose"` are no
   longer written; the reader keeps accepting them for one release.
4. **Prepare from the stick.** Still on the stick, a new alpd helper
   (`alpctl live target ...`) runs in a private mount namespace (`unshare
   --mount`, util-linux) with the installed disk's `state` partition
   mounted at `/var/lib/alp` and its index partition (already made by
   `45-index.conf`) as the index. Inside, today's code runs unchanged:
   index setup with the password (or plain), the TPM key slot (PCR 7, as
   ADR 0012), `seed_check` (rediscover, `safety::check_member`, digest),
   pool create (LUKS2 + Btrfs, key in the installed index; or plain Btrfs
   for "keep open"), pool record, seed removed, recovery words bound and
   committed, setup progress and preferences (time zone, scale) written.
   Then it closes every mapper and unmounts. The password reaches the
   helper on stdin only.
5. **Keep on the stick:** the 0.2.87 calls (`password/setup`, then
   `archive/create` or `archive/create-pool`), in the new page order.
6. **Core rule (ADR 0029, unchanged):** no encryption means the files are
   never encrypted or locked (installed: Btrfs without LUKS; stick: plain
   folder); only encrypting people get the 15 words.

## Consequences

- One erase confirm covers all disks; the person sees what is erased on the
  disk page and the photos page, and nothing is erased before the loading
  screen. If disks change between the choice and the loading screen the
  installer refuses before erasing and the screen returns to the disk page
  with all choices kept.
- A power cut during preparing leaves a seed with members and no record:
  the installed system then shows today's "make the archive" retry path,
  asking the password there (rare, acceptable).
- The TPM slot is sealed from the stick. If PCR 7 differs on the installed
  start (VERIFY), the installed system asks the password once and seals
  again (`tpm_refresh`), as today. Without a TPM the password is asked at
  every start, as today (ADR 0011).
- The `first_start` choice in `install/plan` / `install/start`, the
  `choose` pool state and the installed-system photos pages become dead
  code; removed in the release after 0.2.88.
- Contract `firstboot-seed.md` rule 10 needs a "Contract change request"
  (CCR-D-0034): installers stop writing "choose"; readers still accept it.

## Conflicts with the spec (resolved 2026-12-05)

- Spec blocks 5 and 7 said keys, pool and recovery key are made at first
  boot. The owner approved the edit: on an install they are made from the
  stick before the restart (spec text now points here).
- Contract rule 3 (ledger entries at first boot) is still not implemented
  (reported in ADR 0032); unchanged here.

## Owner decisions (2026-12-05)

1. Keys, archive and words are made before the restart (spec edit above).
2. Two photos disks on the stick need the pool, so "Keep open" is greyed
   there with the reason (ADR 0029 stays).
3. The Wi-Fi networks remembered during setup are copied to the installed
   system (with the screen preferences: time zone, scale).
4. No password: the Encrypt page is shown with Encrypt greyed and the
   reason "Encryption needs a system password".

## Implementation notes

- Helper: `alpctl live target prepare|bind|commit|cancel|finish`
  (`crates/alp-live/src/target.rs`), started by alpd as `unshare --mount
  --propagation private`; it refuses outside its own mount namespace and
  never takes the running disk. alpd: `install/prepare`, `install/words`,
  `install/words/commit`, `install/finish`
  (`crates/alp-core/src/live_target.rs`); `setup.place` is `preparing`
  between the install and `install/finish`, then `installed`.
- A failure while preparing is `ALP-INST-409`; a disk not in the state the
  step needs is `ALP-INST-410`. Preparing again after a failure past the
  index step is refused (the index exists): the person installs again,
  which erases the same disks after the same checks.
