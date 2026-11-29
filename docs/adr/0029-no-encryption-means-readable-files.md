# 0029 — "No encryption" means readable files; the Where page on the stick

- **Status:** accepted (owner decisions, 2026-11-29, after testing build
  0.2.85 from a USB stick)
- **Date:** 2026-11-29
- **Spec reference:** blocks 4, 5, 7; ADRs 0013, 0014, 0016, 0028
- **Changes:** ADR 0028 (setup order when keeping the stick; the installed
  pool's encryption), ADR 0016 (the level applies to the installed pool too)

## Context

In 0.2.85 the person chose "keep running from the stick", ticked a data
disk and then chose no encryption. The place step had already erased the
disk and the pool was made as LUKS2 + Btrfs anyway, with its key in the
unencrypted index. After shutdown Windows could not open the disk. The
15-word recovery step also showed although nothing was encrypted.

## Decisions (owner)

1. **"No encryption" means the archive files are never encrypted or
   locked**, on the stick and on the installed system. Settings and admin
   stay behind the ALP-OS password (protection `console`); the files stay
   readable so people can reach them later. Only people who choose
   encryption get the 15-word recovery code, the only recovery path.
2. **Running from the stick, no encryption:** the archive is the plain
   folder `ALPArchive/files` on the disk's own file system (exFAT, NTFS or
   ext4; the 0.2.7 way, nothing erased), so the disk opens on Windows.
   A mirror (two disks) needs the pool, so it needs encryption.
3. **Installed system, no encryption:** the pool is made without LUKS:
   Btrfs directly on the `alp-data` partitions, the same profiles (`dup`,
   `raid1`, ...), label and subvolumes (so the same snapshots). The pool
   record says `encrypted = false` (contract `firstboot-seed.md`); there is
   no pool key and no recovery code. Opening such disks on another
   computer comes later with a recovery tool. An unencrypted archive disk
   is opened again on a new system disk without words (the installer
   offers it like an encrypted one; first start mounts it as it is).
4. **Recovery step only when the files are encrypted** (0.2.7 rule
   `recoveryStep = encrypted(S)`). alpd now says so for an open archive
   (`state.archive.encrypted`: the pool record, or Live's level); before an
   archive exists the level decides (`password`, `strong`). Settings >
   Password recovery rows and the home "needs you" line follow the same
   rule. An installed pool made encrypted earlier with protection
   `console` (0.2.85 test installs) keeps its recovery step, because its
   record says it is encrypted.
5. **Any disk above 2 GB** may hold the Live archive folder (alpd refuses
   2 GB or less); the screen warns under 8 GB (`install.small`).

## How it works

- **Order when keeping the stick:** Welcome > Network > Place ("keep
  running from this USB stick": no disk is chosen there any more; nothing
  is installed or erased) > Protect > Password > **Where** > (folder
  progress on the setup pool page) > Recovery only if encrypted > Phone.
  alpd's `setup.place` is `choose` on the stick until the password is set
  (an index exists), then `done`; the screen remembers "keep running" in
  between (a restart before the password asks the place again). The
  installer is not run for this choice, so `alp-installer` still refuses
  keep-running without a data disk: nothing calls it that way.
- **Where page** (`alp-screen` `where_page.rs`, port of the 0.2.7 page):
  alpd's `archive/candidates` every 4 s, greyed places with alpd's reason,
  `archive/create` for the chosen place (with the ALP password just typed
  at the encrypted level, so the folder is bound to it at once, ADR 0016
  level 3). The job's progress shows on the setup pool page; a failure
  comes back to the Where page with alpd's words. "Later" puts the step
  off (`setup/progress`, step `where`). With encryption the page also
  offers "Erase whole disks and make a protected pool instead": the
  install pages' disk list with the stick kept (one disk or a mirror),
  then the existing seed > `create-pool` path. The encrypted folder stays
  the default because it erases nothing; the pool is the explicit,
  erasing choice.
- Settings > Disk "Set up" on the stick without an archive opens the same
  Where page; its pool choice asks the Advanced password first.
- The installed flow is unchanged except that `create-pool` reads the
  level from the index (the password step comes before it on the installed
  disk) and makes the unencrypted pool for `none`/`console`.

## Consequences

- Unencrypted pools have no recovery code: `recovery/*` answers
  `recovery.not_encrypted` for them. "Encrypt later" is offered for Live's
  folder only; turning an installed pool's encryption on later is a later
  task.
- New VM test cases are needed (CI only): T-INST-03 keep-running with no data disk and a plain folder;
  T-INST-01/02 and T-IMMICH-03 with protection `console` (Btrfs without
  LUKS, no recovery step, mounts after restart); reopening an unencrypted
  archive on a new system disk.
- Not ported to the native Where page yet: reopening a Live archive folder
  made with another stick (password or words) and "Prepare (erase) this
  disk" for an unreadable disk. Both stay in alpd; tracked in
  `docs/qa/parity-0.2.7.md`.
