<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0041 — Recovery opens the archive with its own keys; nothing is re-keyed during recovery

- **Status:** Accepted 2026-12-12 (owner, option B), on the condition that it opens no new way to dump files or keys.
- **Related:** ADR 0011 (index), 0013 (recovery words), 0032/0034 (setup order), 0037 (secret folder), 0038 (no TPM),
  0.2.89 spec 4.1 ("existing archive found: open with password or 15 words").

## Owner requirements

1. When setup finds an old archive, it is opened with what the user already has: the 15 words or the ALP-OS Password.
   Each of the two must open the whole archive on its own.
2. No new password and no new words during recovery. The system's settings come back from the archive itself.
3. Changing the words or the ALP-OS Password is offered only in Settings, and only after recovery has fully finished
   (changing keys in the middle of a recovery risks losing everything).
4. Settings > Advanced security: replace the 15 words; replace the ALP-OS Password. Replacing the password asks for
   3 words from the recovery sheet. An archive without encryption has no words: there the current password is asked.

## What the code does today (checked 2026-12-12)

- Encrypted pool members (LUKS2): slot 0 holds a random pool key; the pool key lives in the index on the system disk.
  The recovery words have their own slots on every member, so **the words alone open the archive**.
- The index (LUKS2 on the system disk) has only a password slot. It also holds Immich's database and thumbnails.
  **The ALP-OS Password alone does not open the archive when the system disk is lost**: it only ever opened the index.
- `archive/reopen-pool` runs after a NEW password was set, checks the words, then replaces slot 0 on every member with a
  new pool key (`rekey_with_recovery`). That is the re-keying during recovery the owner wants gone.
- Immich already writes a nightly database dump to `backups/` on the archive (kept 14 days).

## Options

| | Idea | For | Against |
|---|---|---|---|
| A | Password slot on every pool member too (cryptsetup argon2id), next to the recovery slots | simple; password and words each open the pool | settings, phone pairings and Immich state are not restored; password change must touch every member |
| B | **System backup on the archive**: a small LUKS2 container file holding a copy of the index's secrets and settings, with two key slots (ALP-OS Password, recovery words); the index header is backed up beside it | either key restores the same system; no new keys; uses cryptsetup only (luksFormat, luksHeaderBackup/Restore) | one more thing to keep in step (written at idle after each change) |
| C | Ask a new password first, then the words (today) | no work | against requirements 1 to 3 |

**Recommendation: B.** Both keys reach everything; the old password keeps working after recovery because the restored
index header carries the same password and recovery slots (same volume key).

## Design (option B)

- **Backup container:** `/.alp-system/backup.luks` on the archive (top-level, not shown in Files), LUKS2 made by
  cryptsetup, key slot 1 = ALP-OS Password, key slot 2 = recovery words (encrypted archives only). Inside: pool key,
  settings, phone pairing records, the index header backup, a pointer to the newest Immich database dump.
- **Kept in step:** written atomically (new file, fsync, rename) at idle time after any change to keys, settings or
  pairings, and nightly. A version number inside; recovery uses the newest complete copy.
- **Unencrypted archive:** the container still exists with the password slot only (pairings and settings are private
  even when photos are not encrypted).
- **Recovery flow (setup):** location > old archive found > "Open your archive" (ALP-OS Password or 15 words) >
  open backup container > make the new index with the restored header (same keys) > restore its contents and the
  newest Immich dump > open the pool with the original pool key > Phone. No password page, no words page.
- **Order and power cuts:** nothing on the archive disks is written until the backup opened and checked; the new
  index is made on the new system disk only. A cut restarts recovery from the start; the archive is never changed.
- **Changing keys later (Settings, after recovery finished):** add the new slot, test it, remove the old one, in that
  order, on the index and on the backup container (and pool members for the words). A cut leaves both, never neither.
- **Secret folder (ADR 0037):** default mode is inside the restored keys; with its own password it stays unrecoverable.

## Security (owner condition)

- Everything in the container is encrypted by cryptsetup (LUKS2, argon2id); nothing readable is stored beside it except
  what a LUKS header already shows. No key, password or setting is ever written in the clear.
- Someone holding an encrypted archive disk can already try guesses against the pool's recovery slots; the container
  adds a password slot of the same strength (argon2id, same memory cost as the index), so it adds no easier way in.
- Unencrypted archive: the container makes the ALP-OS Password guessable offline from the archive disk, where today it
  is only on the system disk. Photos there are readable anyway; the settings and pairings inside are what it protects.
  The setup text keeps saying "use a password you do not use anywhere else".
- The container is opened only by alpd during recovery or a key change, over the local socket; never served by the API.

## VERIFY before building

- cryptsetup `luksHeaderBackup`/`luksHeaderRestore` onto a partition of another size (index sizes differ); else
  `luksFormat --volume-key-file` from the stored volume key, inside the encrypted container only.
- Immich v3.3.3 database restore from its own dump into a fresh instance (ADR on Immich restore already tested `podman exec`).
- Power-cut tests in the VM harness (when VM runs are allowed again).

## Consequences

Setup gains one page ("Open your archive") and loses the new-password and words pages on the recovery path. The
`archive/reopen-pool` re-keying is removed once B works; until then 0.2.89 keeps today's path.

## Amendment 2026-12-22 (owner decision): a password key slot on every archive disk

Option B as written has a gap: every member of an encrypted pool is LUKS2 as a whole, so a container
"on the archive" cannot be reached with the password alone (only the pool key or the words open a
member). The owner chose on 2026-12-22 to give every member a key slot for the ALP-OS Password.

- **Slots:** 0 = pool key (kept in the index), 1 and 2 = the words, 3 and 4 = the ALP-OS Password.
  Words and password slots use argon2id with 256 MiB (`--pbkdf-memory 262144`), the index's cost.
- **Kept in step:** `pool::password_sync` adds the password's slot on every member, tests it, then
  removes an older password's slot; slot 0 and the words' slots are never touched. Run after the
  archive is made (an error then fails setup) and when the password is typed (older archives).
  One run at a time. With several disks a power cut can leave some disks on the old password and
  some on the new; the next sign-in finishes it, and slot 0 and the words always open every disk.
- **Restore:** `archive/reopen-pool {password}` (behind the sign-in check and back-off): the old
  password opens the password slots, slot 0 gets the new index's key. Disks made before 0.3 with no
  password slot answer "use the 12 words", not "wrong password".
- **Security, new exposure:** the ALP-OS Password can now be guessed offline from every archive
  disk, also a USB disk kept elsewhere; before, only the system disk exposed it. The words slots had
  the same exposure already, and the slots use the same argon2id cost as the index. The setup text
  keeps saying "use a password you do not use anywhere else".
- The restore screens, the settings' backup and the paired phones in it are built (below).
  No marker yet records "the password opens this archive"; a later step adds one.

## Amendment 2026-12-22: how the settings' backup is kept (`alp-live` `sysbackup.rs`)

- **Encrypted archive:** `/.alp-system/settings.json` at the pool's top level, inside the archive's own
  LUKS2 encryption. The amendment above lets the password, the words and the index's key each open every
  disk, so each of them also reaches this file. No container of its own: it would add a key slot to guess
  against and nothing else.
- **Archive without encryption:** `/.alp-system/backup.luks`, the LUKS2 container of the design. Slot 0 is
  a random key kept in the index, so the backup follows a changed setting without asking; slot 1 is the
  ALP-OS Password (argon2id, 256 MiB). It is made when the password is typed, and made again, with a new
  key, after a password change. A system without an ALP-OS Password keeps no backup: nothing is ever
  written readable.
- **Never in it:** the ALP-OS Password, the phones' password, the words, any key of the archive, Wi-Fi passwords, and anything
  about the Secret folder or faces. Left out too: what belongs to one computer (screen size and mode,
  its hardware clock).
- **No index header and no database pointer:** the new index gets the archive's key by the restore path
  above, and `immich_restore` finds the newest database backup by itself.
- **Written** within a minute after a setting changed, to a new file that then takes the old one's name.
  Reported on Home while it is written (ADR 0061).
- **Whose backup it is:** the index notes that it made the backup or took it back. Without that note the
  backup is from an earlier system and is never written over. It is taken back by itself on an encrypted
  archive, and on one without encryption when the typed password opens it. With another password Home and
  Settings > Password and recovery offer to bring the settings back with the password from before, or to
  go on without them.
- **Taking back:** each setting is checked like a request; one that was already chosen on the new system
  stays as chosen there.

## Amendment 2026-12-22 (owner decision): paired phones go on after a restore (`alp-live` `phonekeys.rs`)

The owner decided that phones which were paired keep working on the new system without pairing again, and that the data in the
archive comes first: a phones' part that is damaged or fails is left out, and the phones are paired again.

- **What is kept,** in the same backup as the settings and encrypted like them: the server's identity key, its CA (key, certificate and
  number), the remote access key with its number and relay, the signed list of phones, "only paired phones", and whether remote access was on.
- **No password:** the ALP-OS Password and the phones' password are not in it. A phone stays signed in at the photo service because its
  sign-in comes back with the gallery's own database. The new system makes its own phones' password for phones that are added later;
  that no longer signs out the ones that came back.
- **Taking back:** the keys are checked with openssl first (each is the kind it should be, and the CA's certificate fits its key), then they take
  the place of the new system's own, the list of phones last. A power cut before that starts it again. A new system that has a
  phone paired already takes nothing back: its phones know its new identity.
- **A removed phone stays out.** The list of phones is newer than the gallery's database can be, so a sign-in of a removed phone that came back
  with an older database is ended. Signing a phone out also asks for a new backup of the database.
- **Not on the way to the archive:** the photos and files are opened before and without it; settings are taken back even when the phones' part cannot be.
- **Security, new exposure:** who opens the backup can pose as this server to its phones and let a phone in. On an encrypted archive that needs
  what opens the archive itself. On one without encryption it needs the ALP-OS Password, which can be guessed offline from the
  container (argon2id, 256 MiB); the photos on such a disk are readable anyway. The CA can only vouch for `alparchive.local` and private addresses.

## Amendment 2026-12-22: restoring an archive that is on more than one disk (`alp-storage` `whole.rs`)

- **The person picks one disk;** the others of the same archive are found by themselves, and every disk of it is opened again
  together. "Ready to set up" names them all.
- **First it is proven that they belong together,** before a key, a record or a disk is changed: every member carries the archive's
  own id, the number of its disks and its own number in it (the Btrfs superblock). An encrypted member is opened read-only for that
  moment. Asked with `archive/test-old`, and once more right before the disks are taken.
- **Refused, with nothing changed:** a disk is missing or does not open ("connect every disk"); two disks say that they are the same
  one (a copy of a disk: which is newer cannot be told).
- **A disk that is lost for good:** the next amendment.

## Amendment 2026-12-22: an old archive whose other disk is lost for good (`alp-storage` `look.rs`)

- **Each disk of a safe pair holds every file,** so what is left opens on a new system: to look at the files and to copy them to another disk.
  Nothing is saved on it, and the gallery stays off (its database is on the archive).
- **Only when the person says that the disk is lost.** The screen first asks to connect it, and offers "Open without that disk" beside that. `without_lost`
  goes to `archive/create-pool` or `archive/reopen-pool`; no other answer opens an archive that is not whole.
- **Nothing is written to the disk that is left,** neither file system nor key slot. The kernel is told that the partition is read-only, an
  encrypted one is opened read-only, and Btrfs plays back no log (`rescue=nologreplay`), which a plain read-only mount writes to the disk. A test
  compares every byte of a disk image before and after, with such a log on it.
- **Its price:** what was saved in the last seconds before a power cut may not show. It is still on the disk.
- **Encrypted:** no key slot is added, so the disk's volume key is read with the password or the words and kept in the new system's encrypted index
  (never in one that is not encrypted). The disk keeps its old password and words; a new ALP-OS Password is for this system only.
- **Refused** when what is left does not hold everything (two disks used as one large space): "the missing disk held files that are on no other disk".
- **Start over** keeps this disk; erasing it is refused, because it may be the only copy. Settings and phones are not taken back.
- **Later:** a new archive is made with Start over and the files are copied to it. Making the old one whole again with a new second disk is not built.
