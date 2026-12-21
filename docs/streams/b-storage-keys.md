# Stream B notes: storage and keys

## Plan: 0.2.93 laptop report, disk issues (branch M/f093-disks)

Files: `crates/alp-live/src/{pool,disks,media}.rs`, `crates/alp-core/src/live_api.rs`,
`crates/alp-screen/src/{model,set,advanced}.rs`, `ui/live/i18n/en.json`, VM scenario T-SCREEN-04.
Not touched: `where_page.rs`, `setup.rs`, `install.rs` (another worker). No new dependencies.

1. Wrong "backup disk" name. A pool archive (two-disk copy, erased disks) answered `archive.place: null`
   (`archive::pool_status`), so Home said "Kept on: This computer" and Settings a bare "Backup disk";
   on a laptop with a built-in Windows disk that reads as that disk. Files on other disks also listed a
   pool member as "encrypted with another system" (`media.rs` knew only Live's folder archive).
   Fix: `archive.place.label` and `archive.disks` name every pool member (record names); media,
   the disk's health and Format know every pool member as the archive's disk.
2. Start over refused with a pool (`reset_allowed`: `reset.pool`). Fix (owner's suggestion): Start
   over closes the pool and quick-formats each member disk as one empty exFAT disk, after the screen
   named the disks and said every photo on them is deleted (`erase_disks: true` in `reset/confirm` and
   `reset`; without it the API still refuses). Pure plan `pool::reset_plan` (refuses before anything is
   erased if a member is not as ALP-OS made it); record removed only after the disks; power loss
   midway: the record stays and Start over runs again (missing members are skipped and named).
3. Warning after sign-in. The archive unit was starting but `archive.state` was `missing` with an
   error ("The archive is not open yet."), so the alert and "Needs you" showed. Fix: `opening` while
   `alp-live-archive.service` is activating; the screen says "Opening your archive…". Slowness: logs.
4. Research only (unattended unlock): report to the owner, no code.

Tests: unit tests per fix (pure functions); T-SCREEN-04 gains Start over on the mirror (C) and the
state's disk names (A2). VM tests: CI only.


## Plan: 0.2.92 laptop report, disk issues (branch M/fix-0292-disks)

Files: `crates/alp-core/src/live_api.rs` (sign-in only), `crates/alp-live/src/{archive,disks,index}.rs`,
`crates/alp-screen/src/main.rs` (one call), VM scenarios T-INST-02, T-SCREEN-03, T-LIVE-05. No new
dependencies. Tests: unit tests per fix; VM checks in the three scenarios (CI only).

1. Photo disk locked after a restart. Root cause: the native screen's lock screen sends the password to
   `console/signin`, which only checked it (`cryptsetup --test-passphrase`). Only `unlock` opened the
   index (it holds the archive's key) and started the archive. No TPM since ADR 0038, so nothing else
   opened it: laptop log 0.2.92, last boot, `alp-live-index.service` and `alp-live-archive.service`
   inactive for 24 h. The VM tests sent `unlock` directly and never saw it. Fix: `console/signin`
   opens a locked index as `unlock` does; the lock screen waits up to 180 s. The pool's photos disk
   is now listed as the archive's disk (it said "Files from this disk are open").
2. "Let your password reopen the backup disk" after an encrypted setup: the step exists only for a
   Live folder archive (gocryptfs, `password.conf`). For a pool (erased encrypted disk; recovery words
   reopen it) nothing could end the step. `password_reopen` now says "settled" where it does not apply.
3. Format loop: the screen (and web console) ask the password through `console/signin` between the
   estimate (one-time confirmation) and `disks/format`; every sign-in cleared all confirmations, so
   the format always answered `format.confirm_stale` and the screen restarted the dialog. A password
   asked again by the signed-in session now keeps its confirmations; any other sign-in clears them.
