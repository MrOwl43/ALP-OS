# Stream B notes: storage and keys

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
