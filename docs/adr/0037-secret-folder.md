<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0037 — Secret folder: always encrypted, optional own password

- **Status:** Requirements accepted. How it is built was settled on 2026-12-22 in ADR 0057 (gocryptfs, files on the Files page), which
  replaces the options and the build rules below, and requirement 2's default: the folder always has its own password, which
  nothing else opens; it is deleted with the ALP-OS Password in Settings, Advanced (owner, 2026-12-22).
- **Spec reference:** 0.2.89 spec 3.7; owner decisions 2026-12-12 (double encryption; default key and optional own password, 13:21-13:22).

## Requirements (owner)

1. Available and safe in both modes: unencrypted archive, and encrypted archive (then encrypted twice).
2. Locked by default with the ALP-OS Password (then the normal recovery, the 15 words or the ALP-OS Password, opens it too).
   The user may add a separate Secret Folder Password. With it the folder is truly secret: only that password opens it;
   not the ALP-OS Password, not the 15 words, not us. Lost = only deletable.
2a. Shown in its own colour used nowhere else in the product: neon purple with black diagonal stripes (caution tape),
   so it is never mistaken for a normal folder. Orange stays the warning colour.
3. Offered in Settings, never in setup. Files appear only in the gallery under "Secret folder" after an extra password screen.

## Options

| Option | Idea | For | Against |
|---|---|---|---|
| S1 LUKS loop file | one encrypted container file on the archive disk, opened with its own passphrase | mature (cryptsetup, same stack as the pool), no new crypto code | fixed size or a resize step; needs a root helper; the gallery cannot index inside it (acceptable) |
| S2 gocryptfs on one folder | FUSE view of an encrypted folder | grows with the data, file names encrypted | FUSE, new to the project, sizes visible |
| S3 per-file encryption in our own code | | | rejected: never invent cryptography |

Recommendation: **S1** (reuses cryptsetup already in the image); S2 only if a growing container is needed.
VERIFY before building: cryptsetup version in Debian trixie, loop-file resize while open, behaviour on Btrfs (preallocated file, no copy-on-write, dup profile), power-cut test in the VM harness.

## Rules for the build

- Default mode: the volume's key is held with the archive's other keys (opened by the ALP-OS Password or the 15 words).
- Own-password mode: adding the Secret Folder Password adds its LUKS keyslot, test-unlocks with it, then removes the
  default keyslot, in that order (a power cut in between leaves both, never neither). The passphrase derives only the
  secret volume's key (argon2id via cryptsetup); it is never stored, never logged, never wrapped by the 15 words.
- Wrong-password back-off shares the sign-in counter type.
- Delete = password + single-use confirm token (same mechanism as `reset/confirm`), then the container is overwritten and removed.
- The gallery shows the folder only while unlocked and locks it again after sign-out or idle time.
- Order: pure state machine first, then the daemon API behind a flag, then the screens after the flow is approved.

## Added after the security audit (2026-12-12): what must hold before any code

1. **Metadata must stay inside.** If the gallery shows Secret items, thumbnails, previews, search vectors, EXIF (places),
   file names, albums and face data would sit in the open archive's database and thumbnail folders. The Secret space
   therefore needs its own gallery storage (own library root and database) on the secret volume. Until that exists the
   folder is a file vault, not a gallery section, and the UI must not call it "double encryption".
2. **Lock means unmount.** Locking closes open files and stops services that hold them before it unmounts (a lazy
   unmount leaves access). While open it is visible to root and the photo service.
3. **Btrfs and a container file:** needs NOCOW for the file (no data checksums, no self-heal for it), fixed size or a
   resize step, no consistent snapshot while open. Check the real limits first.
4. **Key handling:** the passphrase travels only over the local socket (see the audit's API fix); swap and hibernation
   are off. Adding the Secret Folder Password asks it twice and test-unlocks before the default key is removed (no recovery exists).
