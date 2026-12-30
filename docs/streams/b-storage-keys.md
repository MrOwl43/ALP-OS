# Stream B notes: storage and keys

## The owner's second round on 0.3.65 (branch M/0.3.7-notes, 2026-12-30)

- **Safe delete** writes every byte, also where the disk reads as zeros (ADR 0097 point 6). Slower on an empty stick.
- **Second copy on USB:** a hard disk or SSD may, a stick may not. Proof is the disk's own ATA or NVMe answer
  (`alp_live::disks::usb_drives`); without it the disk is refused (ADR 0058). Checked by alpd, not only by the page.
- **Check health** checks the files of unused disks inside too (ADR 0022).
- **File manager:** `closing` from the moment its window is gone; the result is the event `file_manager` (ADR 0085).
- **"alp:go" at the start:** 0.3.65 has it; fixed on 2026-12-29 (`00efecb4`), no newer image was built yet.
- Open: real USB cases (which pass the answer on), the real file manager on a slow disk, and why the start menu was not
  seen: the 0.3.65 image has it (rEFInd is its start file, 10 seconds).

## What the owner saw with disks in 0.3.65 (branch M/0365-disks, 2026-12-30)

- **An emptied archive disk was still "the archive":** the format page started with the old name `alp-pool`, and
  `archive::pool_member` believes that name. Now it is not offered, and a name on exFAT, FAT, NTFS or ext is no pool.
- **"Check health"** works on every disk: SMART only, plus the file check where it was allowed before (ADR 0022).
- **File check at 0%:** the percent was read once a minute only. `poolcheck::wait` reads it every 5 seconds while one runs.
- **`GET live/disks`:** new `stick`, `empty`, `link.usb2_only`. `empty` is null for a disk that is not open (ADR 0059).
- **File manager:** `ended: saved` when only disks inside the computer were changed; before, the page said nothing.
- Open: a real USB disk for SMART, USB 2 and 3 sockets, and a long file check.

## The Secret folder that never got ready (branch M/0365-secret, 2026-12-30)

ADR 0057, addendum "Making it does not wait for others". No new unit, dependency or error-code range. Plan and order:

1. `alp-live` `vault.rs`: the folder's mount is not ordered before the photo service; the clean-up stop has a limit.
2. `archive.rs`, `secret.rs`: below an encrypted archive only the new folder is synced; one that did not open stays;
   making it is logged and shown in 7 steps.
3. `alp-core`: a late answer looks its part up anew. `alp-screen`: "not known" is not "no folder"; "Step n of 7".
4. Tried in a container with systemd, gocryptfs and a disk of 5 MB/s; numbers in the ADR.

Open: not seen on the owner's machine; `t-secret-01.py` has no case with a stopping photo service; moves and imports into
the folder still write the whole disk out (`settle`) and can wait as long on a busy encrypted archive.

## Audit I1 and P5: the gallery's first start (branch M/fix14-restore, 2026-12-24)

- **I1** (ADR 0025): `archive::open_is_plain` counts pools too; Home's gallery tile asks yes or no; pairing says
  `pair.gallery_ask`; `immich_restore::working` leaves out a question nobody answered yet.
- **P5** (ADR 0071): `postgres.first` stands beside the database folder until that database worked once.
- Open: no VM test cuts the power in a first start without a restore, or answers the question on a real pool.

## Go on with one hard disk for now (branch M/one-disk-for-now, 2026-12-23)

ADR 0068, addendum of the same name. No new error code, unit or dependency. Plan and order:

1. `alp-storage`: `Kept::single()` is exact for metadata too; `pool::open_without` closes every mapping first (the good
   disk can be number 1). It opens good writable without old, and `Way::One` turns what is left into a normal archive:
   metadata first, alone and only with room for it (`grow::to_one`), as one go left almost full disks read-only.
2. `alp-live`: `AddStep::Alone` in the record, `diskadd::alone`; `tick` and `finish` share the way of `Leave`.
3. `alp-core`: `POST archive/disk/alone`, `replaces_part` in the state. Then the screen: one more row, texts.
4. Loop tests, one at a time: each disk lost, power cuts, almost full, a failed replacement, encrypted.

## Replace a broken disk, the backend (branch M/replace-disk, 2026-12-23)

ADR 0068 holds the rules and what the kernel does; plan `docs/plans/replace-disk.md`. Short:

- `alp-storage`: `grow::next` with `Way::Replace` decides each step, `pool::open_replacing` opens and joins, `whole` takes
  members by UUID. `alp-live`: `AddStep::Replace` in the record, `diskadd::{refusal,add,tick}`. `alp-core`: `replaces` and
  sizes on the routes of ADR 0058.
- Both disks are compared after an unclean stop, and a repair goes on after a restart (ADR 0067).
- Loop tests: one at a time, never in parallel containers (`scan --forget` and mappings are the whole kernel's).
- After the review (same day): good is watched and repaired while new joins; no general device scan for a pool of ours;
  `/sys/.../devinfo` is never read (kernel crash before 6.12.121); a scrub's first "finished" can be a stop (ADR 0067).
- Open: `look.rs` (an old archive opened only to look) still uses a general scan.
- After the second review (same day): good is watched until the archive was opened without new, and right before each
  opening both disks say who has more (`pool::first_is_older`); older good means "keep both, repair first". What is not
  known counts as no (`diskadd::may_leave`). Plan and order: this, the drop before a power cut, tests that fail without
  each check, T-MIRROR-02 part 6, the limits in ADR 0068.

## Audit findings 8, 14, 15, 19 (branch M/audit-store, 2026-12-23)

ADR 0072 holds the rules and what was tried. Short:

- **19:** `pool::open`/`open_plain` count a connected disk that cannot be read as lost (`Opened::Degraded.broken`); a
  refused key is always an error. Its partition UUID goes to `/run/alp/pool-broken`; `usable()` skips it for the
  recovery words, `missing_disks()` names it. T-MIRROR-01 part 5. Every open without a disk uses
  `rescue=nologreplay`, or the log replay after a power cut changes the good disk only (T-MIRROR-01 parts 2 to 4).
- **8:** `disks::ArchiveHealth` keeps each archive disk's last SMART word until that disk says another; a disk that is
  not connected raises no alarm (uploads go to the other one) until it is back.
- **14:** `Waiting::done`: the count is noted when the new backup file is there and synced; a dump already being
  written when it is asked for does not count.
- **15:** the restore note is written before Postgres first starts; while it is there each start of the photo service
  begins with a new database; kept backups stay. Not while the pool is open without a disk (`settle_database`).
  T-IMMICH-03 parts 4 to 6.
- A disk that only gives I/O errors is no longer taken for an empty one (`probe_sure`, and `has_marks` when a second disk
  is added).
- Open: SMART is never asked for an archive on the system's own disk (`archive::partitions` leaves that disk out); a first start cut off while Postgres
  makes its database, with no backup to restore, still leaves a database that cannot start.

## Three audited faults (branch M/audit-disks, 2026-12-23)

- **Recovery words:** `recovery_commit` checks every member before it writes "commit"; once confirmed, an old slot that
  cannot be removed answers `recovery.old_left` (keep the new words), and asking again finishes it (`commit_steps`).
  The slot that goes next never counts as a working code (`going_slot`).
- **Safe to unplug:** `disks::in_use` counts held disks and every disk of the open archive; list, eject and check use it.
- **A mirror's disk that drops out and returns:** ADR 0067, `alp-live/src/repair.rs`, done by the damage check,
  T-MIRROR-01 (CI group `installed-f`).
- Open: a gallery database made before this keeps `chattr +C`, so a drop can leave it with two different copies that a
  scrub cannot tell apart (ADR 0067, open points).

## Plan: change the password with three recovery words (owner option A 2026-12-22, branch pwchange)

ADR 0054. Files: `crates/alp-storage/src/{password_change,restart_unlock,lib}.rs` (cryptsetup steps, slot 29),
`crates/alp-live/src/{wordcheck,index,archive,target,lib}.rs` (the word check file, the change in order, resume),
`crates/alp-core/src/{live_api,live_target}.rs` (GET/POST `password/change`, check written at commit),
`crates/alp-screen/src/account.rs`, `ui/live/{app,api,mock}.js`, `ui/live/i18n/en.json`,
`errors/{catalog.toml,codes.lock}` (ALP-KEY-200), `docs/plans/live-alpha-api.md`. No new dependencies
(bitcoin_hashes HMAC-SHA256 and zeroize are in the tree).

1. Slot 29 of the index (the change slot): a random key kept in the index (`keys/change.key`), made like
   slot 30 after a typed password opened the index (also with serious encryption). It (or slot 30's key)
   is the proof for adding the new password slot and removing the old one, so the old password is not needed.
2. Change order: marker in the index, add new slot (argon2id), test it, remove old password slots, remove
   marker; then maintenance login, folder archive password file, pool members (password_sync). A cut
   leaves both or the new one; the next typed password settles a left marker (the typed one wins).
3. Word check `keys/words.check` (0600, in the index): per-archive salt, HMAC-SHA256 per word position.
   Removed before a recovery commit, written after it (setup v3 helper and Settings).
4. API: GET mode words / words_all / password (+ positions); POST checks with the shared back-off.
5. Tests: mock cryptsetup for slot order and cut points, word check, API shapes, no secret in errors.

## Plan: Start over keeps the archive unless asked (owner decision 2026-12-21, branch M/f094-reset)

Owner: Start over always resets ALP-OS and its settings; the person is asked whether to also erase the
archive (default: keep the photos).

Files: `crates/alp-live/src/{pool,archive}.rs`, `crates/alp-core/src/live_api.rs`,
`crates/alp-screen/src/{advanced,set}.rs`, `ui/live/{app,api}.js`, `ui/live/i18n/en.json`,
`docs/plans/live-alpha-api.md`, T-SCREEN-04. Not touched: archive open path, Advanced page rows, timers
(another worker). No new dependencies.

1. API: `reset/confirm` and `reset` take `"erase_archive": true` (older name `erase_disks: true` too).
   Absent or false: keep. Keep: the pool is closed and forgotten (`pool.toml`, seed), its disks are
   not written; an encrypted folder archive is forgotten, its files stay; a plain folder as today.
   The stick's index and old setup files are erased as today; setup comes back after the restart.
   Erase: today's path unchanged (plan binding, key slots destroyed, exFAT). The confirm token is
   bound to the choice (a keep token cannot erase, an erase token is bound to the disk plan).
2. Key rule: keep destroys the index and so the pool key. Keep is refused (`reset.keep_unopenable`,
   nothing deleted) when ALP-OS can tell the kept archive could never be opened again: an encrypted
   pool without committed recovery words, an encrypted folder without recovery words or a password
   file. Not known (disks not connected): allowed, as erase then leaves those disks too.
3. Re-attach after keep: find out what exists; if Live has no path, stop and report (no big feature).
4. Screen and web console: a plain question page ("Keep my photos" default / "Erase the archive too")
   when there is something to erase (a pool, or an encrypted folder); the warnings say what stays and
   what is needed to open it again.

Tests: unit tests (both answers, token binding, keep guard, pool forget order); T-SCREEN-04 C: encrypted
erase as today plus the keep guard; new part D keeps the plain mirror (one extra boot).

Status (2026-12-21): 1, 2 and 4 done; cargo fmt/clippy/tests (workspace and alp-screen), check-i18n,
shellcheck 0.11.0 pass locally. NOT run: T-SCREEN-04 C/D (CI, needs an image), tests/ui/smoke.mjs (no
Playwright here). Item 3 finding: a kept pool cannot be opened again from the stick's setup today (the
screen hides "Open this archive" when keeping the stick; only an install to another system disk offers
it); an encrypted folder opens again through `archive/recover` (web console's Where page only, not the
screen). Owner decision open (see the report). Not changed: Start over stays refused on an installed
system (`reset.installed`, owner option A of 2026-12-15).

## Plan: open the archive by itself after a planned restart (branch M/f094-unlock, ADR 0053)

Owner decision 2026-12-21: option E now (one-time unlock for ALP-OS's own restarts), D (TPM tied to a
signed boot) later; plus a scheduled restart. Design: ADR 0053 (amends ADR 0038; spec block 5 note).
Not touched: the reset code (`reset`, `reset_everything`, pool.rs/set.rs reset paths: another worker).
No new dependencies.

Files:
- `crates/alp-crypto/src/keys.rs`: `UnlockKey` (32 random bytes from /dev/urandom, used as 64 hex
  characters on cryptsetup's stdin; wiped on drop, never printed).
- `crates/alp-storage/src/restart_unlock.rs` (new): the lifecycle on the `Run` trait (mockable): the
  restart slot 30 (`add_auth`, `auth_ready`), the one-time slot 31 and its ticket (`arm`, `take`,
  `disarm`). Ticket: `/var/lib/alp/live/restart-unlock` (0600), key + LUKS UUID + boot id + time.
- `crates/alp-live/src/index.rs`: wiring (paths, boot id, clock, mapper, mount); key in
  `keys/restart.key` inside the index.
- `crates/alp-live/src/reboot_schedule.rs` (new) + `prefs.rs`: the schedule (off, daily, weekly,
  monthly 1-28, one date; HH:MM in the screen's time zone), `OnCalendar=` text, transient timer via
  `systemd-run` (no image unit).
- `crates/alp-core/src/live_api.rs`: make slot 30 after a typed password; arm in `shut_down(restart)`;
  take at start (`auto_unlock`); `power/off {"scheduled":true}` skip rules; prefs apply the timer.
  `live_install.rs`/`live_target.rs`: small "running"/"active" helpers.
- `crates/alpctl/src/main.rs`: `alpctl live power scheduled` (the timer's command).
- `crates/alp-screen/src/advanced.rs` + `ui/live/i18n/en.json`: plain "Scheduled restart" group with
  the i pop-up.
- Tests: unit tests (lifecycle with mock cryptsetup and a scratch folder; schedule rules); VM:
  T-SCREEN-04 gains a planned restart (A3: opens by itself) and an unplanned one (C: asks again).

VERIFY (done 2026-12-21, Debian trixie container, cryptsetup 2.7.5 on a file): luksAddKey with the
existing key and the new key on one stdin (`--keyfile-size`, `--force-password`), `--key-slot` (existing)
+ `--new-key-slot`, slots 30/31 (32 refused: "between 0 and 31"), pbkdf2 1000 iterations recorded,
`--test-passphrase --key-slot=31`, `luksKillSlot --batch-mode` with empty stdin, the slot gone after
("No usable keyslot"). trixie's systemd, `systemd-analyze calendar`: `*-*-* 03:00:00`, `Mon *-*-* ...`,
`*-*-15 ...`, `2027-01-02 ...`, a time zone suffix (`Etc/GMT-2`); a past or impossible date says "Next elapse: never". `systemd-run --on-calendar=` and `--timer-property=` exist.

Status (2026-12-21): built on M/f094-unlock. Local checks pass (cargo fmt, clippy -D warnings and tests for
the workspace and alp-screen with the gui feature; shellcheck 0.11.0 on t-screen-04.sh). Not run: T-SCREEN-04
(CI only; split on the merge into combined-0.2.95: installed-d runs the encrypted half A, A2, A3, C, installed-e the unencrypted half B, B2, D). The Start over reset forgets the one-time ticket (FIRST_SETUP_FORGETS). Open: a crypto review (ADR 0053 last bullet); the scheduled
restart's timer was not run on a real systemd (only `systemd-analyze calendar`); a power cut during arming is
covered by unit tests only.

Crypto review fixes (2026-12-22, same branch): (1) start-up opening holds `index::OPENING`, password openings
wait for it; `index::unlock` always checks the password (`unlock_steps`); mapping closed if the mount fails.
(2) only a signed-in console or root (`/run/alp/root.token`, header `X-Alp-Root`) arms; SO_PEERCRED not used
(`unsafe_code = forbid`, `UnixStream::peer_cred` unstable). (3) `restart_unlock::ensure_auth`: slot 30 checked
before the kept key changes; another key there is killed with the password first. (4) `RESET_RESTART` =
password after Start over. (5) secret buffers sized once. (6) serious encryption removes slot 30, the key and
the ticket. `opens()` reads exit code 2 (empty slot: no cryptsetup call; verified rc 1 empty, 2 wrong, 4 no
device). `luksKillSlot` with a wrong password refuses (rc 2, verified). `reboot_schedule::apply` stops both
units and retries systemd-run (not run on a real systemd).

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

Status (2026-12-21): 1-3 done on M/f093-disks (cargo fmt/clippy/tests, shellcheck 0.11.0 pass locally);
T-SCREEN-04 A2/C not run yet (CI). Open: a power cut during Start over is covered by unit tests of
`reset_plan` only (no VM power-cut test). Slow opening (laptop log): sign-in 21:11:19, archive open
21:11:27 (two LUKS2 argon2id key slots opened one after the other, 13 s CPU, 1 GB peak), Immich up
21:11:46, phone certificate 21:11:56. Possible later speed-ups, each needs a crypto review: open the
members in parallel; spec block 5 says keyfile slots need no expensive KDF (the pool key is 512 random
bits), but `alp_storage::pool` uses cryptsetup's argon2id default. Unattended unlock: research note to
the owner (ADR 0038 says password at every start; spec block 5 says unattended is required).

Review fixes (M/combined-0.2.94): S1 `alpctl live archive open` clears the old error before it tries, and
the state says `opening` for at most 3 minutes (`InactiveExitTimestampMonotonic`); a try systemd ended at
its time limit (`Result=timeout`) is a real error. S2 Start over on an encrypted pool runs `cryptsetup
erase -q` (all key slots) and `wipefs -a` on each member before the quick format (checked on a file with
cryptsetup 2.7.5, trixie); a plain pool keeps the quick format and the warning says old photos can be found
with recovery tools. S3 T-SCREEN-04 C has a third disk (ext4, marker) that must stay unchanged. S4
`reset/confirm` names the disks erased and binds its token to that plan (disk id with diskseq, PARTUUIDs);
`reset` and the job refuse a changed plan. N1 the folder archive's PARTUUID guards the format. N3 a stick
that fails after the disks were erased says so.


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
