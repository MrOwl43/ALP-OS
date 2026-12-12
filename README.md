<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# ALP-OS ALPHA DEVELOPING | ALPArchive Project 

***!PLEASE DO NOT USE THIS OS WITH YOUR REAL FILES, Alpha Version - DEV TEST ONLY!****

ALP-OS is the operating system of ALPArchive: an open source, immutable appliance
Linux that turns a dedicated PC into a private home archive server. The first
product is automatic phone backup over the home network, with a photo gallery
([Immich](https://immich.app)) as its engine. Encryption of the archive is the
user's choice.

**Status: alpha, 0.2.89 in development.** Releases so far are Live alphas that run
from a USB stick (latest release: 0.2.7). The 0.2.8 line adds the installed system
(install to disk, disk management, mirrored disks, a native screen). 0.2.89 work:
a clearer setup (ALP-OS Password first, then an explicit question about
encrypting the ALP-Archive; it stays unlocked by default), two kinds of reset with confirmations checked by the
daemon, an overview of phone backups, a disk rule for real computers (no operating system: usable;
another one: erase only after warnings; Windows or macOS on the internal disk: not in first
setup), a planned always-encrypted Secret folder, and a review-driven pass on wording and
accessibility. Not for real photos yet.

## Principles

1. Stability and reliability above everything.
2. Simple for a non-technical user.
3. Security and privacy by construction: the project never holds a user's key.
4. Mature open source components, no home-made cryptography.

## Where to look

- `docs/spec.md`: the implementation specification (split copy in `docs/spec/`).
- `docs/adr/`: architecture decisions.
- `docs/adr/0036-file-encryption-verify.md`: the open choice on how files are encrypted.
- `docs/qa/`: parity and test checklists.
- `docs/COLLABORATION.md`: how to work on the code.
- `justfile`: `just check` (lint and unit tests), `just build-image` (the Live image).

## License

AGPL-3.0-or-later, see `LICENSE`. Contact: alparchive@proton.com.
