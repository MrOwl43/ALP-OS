<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0054 — Change the ALP-OS Password with three recovery words

- **Status:** Accepted by the owner 2026-12-22 (option A). **Unverified on real cryptsetup** until the
  owner's test list `docs/qa/0.3-password-change-tests.md` passes on a real computer (only command mocks
  have run; VM runs are not used for this). Amends ADR 0013 ("the words are never stored": a
  check of them is now kept inside the encrypted index) and builds on ADRs 0041, 0048 and 0053.
- **Date:** 2026-12-22

## Context

Settings > "Password and recovery" > "Change password" (clickable demo 0.28):

- Encrypted archive: "To change it you need 3 of your 12 recovery words and the slide bar." The current
  password is **not** needed: the person may have forgotten it. Settings needs the archive open, so the
  index is open when this runs (it was opened with the password earlier, or by a planned restart, ADR 0053).
- Not encrypted: "To change it you need your current password and the slide bar."

Three words cannot open LUKS (the words' key slots need all 12), so alpd needs (1) a way to check three
words, and (2) the authority to add a key slot for the new password to the index without the old one.
The owner chose option A for (1): keep a protected check of the words inside the encrypted index,
readable only while it is open, rate-limited like password tries.

## Decision

### 1. The word check (what is stored)

- **Where:** inside the open index, `keys/words.check` (`/var/lib/alp-index/keys/words.check`), file mode
  0600, owner root, written atomically (temporary file, fsync, rename, fsync of the folder).
- **Format** (text, one item per line):

      alp-words-check 1
      salt <64 hex: 32 random bytes from /dev/urandom, new for every code>
      <64 hex: tag of word 1>
      …
      <64 hex: tag of word 12>

  `tag_i = HMAC-SHA256(key = salt, message = "alp-words-check-v1" 0x00 <i in decimal> 0x00 <word i>)`,
  with the word in lowercase as BIP-39 lists it. Only primitives already in the tree: `bitcoin_hashes`
  0.14 (HMAC-SHA256, RFC 4231 vectors in its own tests) and `zeroize`. No own cryptography.
- **Checking:** the three typed words are tagged the same way and compared with the stored tags in
  constant time (every byte, all three, no early exit). A wrong answer counts in the same back-off as a
  wrong password (5 free tries, then 30 s doubling up to 1 hour; shared with every password check).
- **Honest limit:** this is a proof of knowledge at the console, **not** a lock. Each tag covers one word
  (2048 possibilities), so anyone who can read the open index can find all 12 words from this file in
  well under a second. It is protected **only by the index encryption** (the ALP-OS Password's argon2id
  slot). That adds nothing to what such a reader already has: the index also holds `keys/pool.key`,
  which opens every archive disk by itself. No other design with three random positions does much
  better: any check of three words is a check of 33 bits, which a fast hash cannot protect. With serious
  encryption the words alone still do not open anything (the extra passphrase is not in the check).
- **Bound to the archive:** the file names the archive it belongs to (`archive pool:<fs uuid>`, or
  `archive folder:<fs uuid>:<id>`). A check of another archive (forgotten with "choose again", a reset that
  keeps the disks, a restore or adoption that replaced the record) never counts and is removed when read;
  forgetting an archive or a pool also removes it.
- **Kept in step with the words:** the check is removed (synced) **before** a recovery code is committed
  and written **after** the commit succeeded: in Settings ("Get new words", `recovery/commit`) and in
  setup v3 (`install/words/commit`, whose helper receives the words on stdin next to the password).
  A power cut in between leaves no check (never the check of words that no longer open the archive);
  the next change then asks for all 12 words. Start over removes it before the index is erased (the
  erase destroys it anyway). An archive opened from another stick (restore) has none until new words.

### 2. Which mode applies (said by alpd, never chosen by the client)

`GET live/password/change` answers `mode`:

| mode | when | what is asked |
|---|---|---|
| `words` | encrypted, index open, a valid check exists, a change key works | the 3 positions alpd chose |
| `words_all` | encrypted, index open, words exist but no check (archives made before this) | all 12 words (and the extra passphrase with serious encryption), or the current password |
| `password` | not encrypted (console password), or no recovery words, or no change key works yet | the current password |

The three positions are drawn by alpd from kernel randomness (as for `recovery/commit`), kept in alpd's
memory and returned again by every `GET` until a change succeeds or 30 minutes pass without use; a
wrong answer does not draw new ones (so a person who knows only some words cannot wait for "their"
positions). alpd restarting forgets them, and so does 30 minutes without use: a person who knows only
some of the words could then hope for other positions, at most once per restart or half hour, and every
wrong answer still counts in the back-off. Accepted (keeping positions across restarts would put them on
disk for little gain). In `words_all` the 12 words are checked against the archive's
real recovery slots (`archive::check_recovery`, cryptsetup), the same check as "Check my words".

### 3. The authority to add a key slot without the old password

A **dedicated index key slot, slot 29 (the change slot)**: a random 256-bit key (`UnlockKey`,
`/dev/urandom`) kept inside the index (`keys/change.key`, 0600), made exactly like the restart slot 30 of
ADR 0053: after the typed password opened the index (sign-in, setup, unlock), with that password as the
proof (`luksAddKey`, both secrets on stdin, PBKDF2 with 1000 iterations because the key is random).
Unlike slot 30 it is also made with serious encryption: it never leaves the index and never opens
anything by itself at start (no ticket), so it does not weaken "password at every start". With serious
encryption, 3 words **without** the extra passphrase can set a new password on a system that is open and
signed in; the passphrase protects the words' own key slots, not this console step. Accepted by the owner's
choice of option A (the same person could already use the open archive).
If slot 29 is not there yet (nobody typed the password since this version and the index was opened by
a planned restart), slot 30's kept key is used as the proof instead. If neither works, the mode is
`password` and the typed current password is the proof.

Rejected: reading the volume key (`luksAddKey --volume-key-file`): an active LUKS2 mapping keeps it in
the kernel keyring, and copying it out would put the master key in alpd's memory and on a file path.

### 4. The new password replaces the old one everywhere, in this order

The ALP-OS Password is used by: the index password slot; the console check (`index::check`, which asks
cryptsetup, so it follows the index; with the unencrypted "console" level a SHA-512-crypt hash in the
index); the maintenance login (`admin.pwd`, ADR 0043); the folder archive's password file (older
archives, ADR 0016 level 3); the password slots 3/4 of every pool member (ADR 0041). Not used by: the
phones (their own random passwords, unchanged), the restart slots 30/31 and the change slot 29 (random
keys; unchanged), serious mode (its flag and its passphrase are separate; unchanged).

Encrypted index, one change at a time, refused while "Encrypt later" runs or was cut off:

0. Refused while a marker of an interrupted change exists (`password.change_pending`): the next typed
   sign-in settles it first. Refused while another change runs (`password.change_busy`); one lock covers
   the whole change, including the follow-up work below, and a sign-in's key work.
1. Write the marker `keys/password-change` (`alp-password-change 1`, `slot N`) inside the index.
   N = the lowest free slot from 0 to 28.
2. `cryptsetup luksAddKey --batch-mode --force-password --disable-external-tokens --key-file=-
   --keyfile-size=<proof length> --key-slot=<29|30> --new-key-slot=N --pbkdf argon2id --pbkdf-memory 262144
   <dev>`; stdin = the proof key's 64 hex bytes, then the new password and a newline.
   If luksAddKey fails, the header is read again: a slot N that is there anyway is removed with the
   proof; the marker goes only when slot N is known to be gone (else the next sign-in settles it).
3. `cryptsetup open --test-passphrase --disable-external-tokens --key-slot=N --key-file=- <dev>` with the
   new password. If it does not open: slot N is removed again (proof as below), the marker goes, and the
   old password still works.
4. Remove every other password slot (0 to 28 except N; slots 29, 30, 31 are never touched):
   `cryptsetup luksKillSlot --batch-mode --disable-external-tokens --key-file=- --keyfile-size=64 <dev> <k>`
   with the proof key on stdin. cryptsetup then requires the proof to open another slot, so the last way
   in can never be removed.
5. Remove the marker.
6. The unencrypted parts follow, none of which can lock the archive: the maintenance login, the folder
   archive's password file (re-wrapped from the archive key kept in the index), then
   `pool::password_changed()` and `pool::password_sync(new)` in the background (adds the new password's
   slot on every disk, tests it, then removes the old one; slot 0 and the words always stay). A sign-in's
   sync that runs late first checks that its password still opens the index, so it can never bring an
   old password back onto the disks. The current password typed for a change is checked without the
   sign-in's follow-up work for the same reason.

**Power cuts.** Before step 2 ends only the old password opens; from step 2 to step 4 both open; after
step 4 only the new one. The archive is never openable by neither. A marker left by a cut is settled the
next time a password is typed and opens the index: **the password that was typed wins**. If it opens slot
N, the other password slots are removed (the change is finished); if it opens another slot, slot N is
removed (the change is undone). Either way the person keeps the password they just used. Pool disks left
on the old password are brought in step by the same sign-in (`password_sync`); slot 0 (the pool key in
the index) and the words open them meanwhile. Until that sign-in the old password can still open the
archive disks without the system disk: this is stated, not hidden.

Unencrypted "console" level: the current password is checked, then the new SHA-512-crypt hash replaces
the old one atomically, then the maintenance login. Level "none" has no password to change (refused).

### 5. API and errors

- `GET live/password/change` → `{mode, positions?: [3 numbers], words: 12, passphrase: bool}`.
- `POST live/password/change {words?: {"<pos>": "<word>"}, password?, passphrase?, new_password, confirm}`
  → `{}`. `confirm` must equal `new_password`; the new password follows the index rules (8 to 128,
  no control characters). Error keys: `password.wait`, `password.wrong`, `password.words_wrong`,
  `password.mismatch`, `password.change_none`, `password.change_again`, `password.change_failed`
  (catalog code ALP-KEY-200).
- The maintenance login follows every right typed password (also after a settled change), so a change
  cut before step 6, or a failed `mkpasswd`, heals at the next sign-in. A settled change also resets the
  disks' and the folder archive's "in step" flags, so they follow the password that won.
- Never logged: words, passwords, keys. They are held in `Zeroizing` buffers; error texts never contain
  them (tested).

## Verified (VERIFY items)

- The image's cryptsetup is Debian's 2.7.5-2 (ADR 0001; `image/mkosi.conf.d/a-live.conf` installs
  `cryptsetup-bin`). The development machine has no cryptsetup binary (`cryptsetup --version`: command not
  found), so the upstream v2.7.5 sources and man pages were read instead (gitlab.com/cryptsetup/cryptsetup,
  tag v2.7.5: `man/cryptsetup-luksAddKey.8.adoc`, `man/cryptsetup-luksKillSlot.8.adoc`,
  `man/common_options.adoc`, `src/cryptsetup.c`, `src/utils_password.c`):
  - `luksAddKey` with `--key-file=-` reads exactly `--keyfile-size` bytes as the existing key and checks
    it with `crypt_activate_by_passphrase(…, keyslot_old, …)`, where `keyslot_old` is `--key-slot` when
    `--new-key-slot` is given; the new passphrase is then read from the same stdin up to the newline
    (`CRYPT_KEYFILE_STOP_EOL`). `--pbkdf`, `--pbkdf-memory`, `--force-password`, `--new-key-slot` (0 to 31
    for LUKS2) are luksAddKey options.
  - `luksKillSlot` in batch mode with `--key-file` still runs `verify_keyslot`, which tries the given key
    on every **other** active slot and refuses (`-EPERM`) when none opens; so the proof key of slot 29
    or 30 allows removing slot k only while slot 29/30 stays.
  - `open --test-passphrase` verifies without activating; exit code 2 means "no key available" (as
    already used by ADRs 0053 and the index code).
- Still to run on a real computer (owner's list `docs/qa/0.3-password-change-tests.md`): changes on a real
  LUKS2 index with cryptsetup 2.7.5, including a power cut after step 2. Until then this is unverified.

## Consequences

- A person who forgot the password but still has an open Settings session and their paper can set a new
  password. Without the paper, or with the archive locked, nothing changes (the words reopen the archive
  through restore, ADR 0041).
- Anyone who can read the open index can read the words. Before, only the pool key was there; both give
  full access to the archive, so the exposure of the data does not change, but ADR 0013's "never
  stored" no longer holds for the index's contents. A future copy of the index's files (the ADR 0041
  backup container) must not carry `keys/words.check` unless it is opened only by the words, and must
  never carry `keys/change.key` (it opens the index; a backup opened with the password would hand it out).
- One more reserved index slot (29). Start over's `cryptsetup erase` destroys it with the rest.
- Needs a crypto review before it reaches users (word check, slot handling, the resume rule).
