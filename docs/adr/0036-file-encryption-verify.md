<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0036 — Encrypt files, not the disk: VERIFY result and open choice

- **Status:** Accepted 2026-12-12 (owner): option B now; A1/A2 re-examined later.
- **Date:** 2026-12-11
- **Spec reference:** 0.2.89 spec section 2; security review item S2.

## Context

The owner decided (2026-12-09) for file-level encryption: "encrypt later" never
formats or deletes, a disk with other files stays usable, whole-disk
encryption is a later PRO tier. Today the pool is LUKS2 plus Btrfs, and a
LUKS container can only be created by writing a new layout.

## VERIFY result (2026-12-11, web search; re-check package versions before building)

- **fscrypt on Btrfs is not in the kernel yet.** The patch series "btrfs: add
  fscrypt support" was still in review (v7, mid 2026) and a kernel-side
  cleanup for it was queued for Linux 7.3. The Debian trixie kernel is 6.12,
  so fscrypt on Btrfs is **not available** for the 0.2.x images. It also would
  not be power-cut tested by us.
- **gocryptfs** (FUSE, packaged in Debian) can encrypt a folder tree on any
  filesystem, encrypts file names, and wraps its master key with a password;
  the key can also be sealed a second time (the 15 words). Costs: FUSE
  overhead at tens of TB, file sizes stay roughly visible, Immich must see
  the plain view through the mount, and "encrypt existing files" = copy
  into the new view (needs spare space or a folder-by-folder move).
- **Immich database and thumbnails** must also live inside the encrypted
  area, or captions, places and faces leak.

## Options (owner decides)

1. **A1 gocryptfs now.** Keeps the promise "files are encrypted, never
   formatted". Needs a pilot: speed on a large archive, power-cut test of
   encrypt-in-place, Immich on the mount, a Debian version pin (VERIFY).
2. **A2 wait for fscrypt on Btrfs.** Cleanest, but not before a newer kernel; no encryption promise until then.
3. **B LUKS as today.** Mature. Encryption at setup formats an empty disk;
   "encrypt later" = new volume plus copy; needs free space; slow at tens of TB.

Recommendation: A1 as a time-boxed pilot (one week of tests on a virtual
disk), fall back to B if it fails. Until accepted: setup keeps the working LUKS
path, "encrypt later" stays a screen mock, and no text says "encrypted" for
a file-level archive.

## Consequences

Keys: the ALP-OS Password wraps the key, the 15 words are an independent
second wrapper, never derived from the password. No key material and no
words when the user chooses no encryption.

## Decision (owner, 2026-12-12)

- Keep today's LUKS path (option B) for archive encryption. Gocryptfs (A1)
  and later fscrypt on Btrfs (A2) are examined again later.
- The default archive is **not encrypted**; encryption is a feature only for
  users who want it. The setup UI and wording guide the user to keep the
  archive unencrypted (the encrypt question stays explicit, with the plain
  consequence text, and the 15 words exist only on the Yes path).
- "Encrypt later" is not promised as a no-format feature until A1 or A2 is
  accepted. Screens must not claim it.
- **Secret folder (planned, beta):** always encrypted with its own password,
  in both modes, so an encrypted archive holds it twice (double encryption).
  It needs its own mechanism that does not depend on the archive choice
  (design task for the next ADR; candidates: gocryptfs on that folder only,
  or an encrypted container file). It must be available and safe, never
  recoverable by the ALP-OS Password or the 15 words.
