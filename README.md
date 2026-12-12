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
(install to disk, disk management, mirrored disks, a native screen). Not for real
photos yet.

### Setup in 0.2.89

Setup asks first and changes nothing until the end:

1. **Hello:** a check of the computer (a working Wi-Fi card counts as a good
   network, a cable is not required), the network, and the city and time.
2. **Decide:** where ALP-OS lives (this computer or the USB stick), where the
   photos are kept, the ALP-OS Password, and whether to encrypt.
   - Every disk shows what it is and what can be done with it. Any disk can be
     erased and prepared for ALPArchive, except the disk ALP-OS runs from and
     a computer's own disk with Windows or macOS on it.
   - An ALPArchive from before can be opened again instead.
   - Files stay unlocked by default. Encryption is offered only when the photos
     go on a whole disk that is erased and prepared; a folder added to a disk
     that keeps its files is never encrypted. An encrypted archive asks for the
     ALP-OS Password at every start and gives 15 recovery words. Typing three
     of them back is offered as a check, and can be skipped.
3. **Ready to set up:** one summary of every answer in words (what is erased,
   whether the files are encrypted). Only this page starts the work; disks
   that hold files are confirmed here with a slide.
4. **Connect:** pair a phone. Its address and QR code show at once, with a
   line that says when the gallery is ready and a Check connection button; the
   phone's own password appears once the gallery is ready. The gallery never
   waits forever: after 10 minutes it offers Restart gallery.

For now the standard Immich phone app connects over the home network ("Allow
the Immich app" in Settings > Advanced, on by default, plain HTTP on the local
network only). It will default to off when the ALPArchive app ships, which
connects only over a paired, encrypted connection. Each phone gets its own
password; the ALP-OS Password is never stored on a phone.

Also in 0.2.89: two kinds of reset with confirmations checked by the daemon,
Wi-Fi driver installs for some older computers (downloaded on the device, never
shipped in the image), a Security row in Settings > About that shows whether the
archive is encrypted, a planned always-encrypted Secret folder, and a
review-driven pass on wording and accessibility.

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
