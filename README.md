<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# ALP-OS | ALPArchive Project

> **ALPHA, for testing only. Do not use ALP-OS with your real files yet.**

ALP-OS is the operating system of ALPArchive: an open source, immutable appliance
Linux that turns a dedicated PC into a private home archive server. The first
product is automatic phone backup over the home network, with a photo gallery
([Immich](https://immich.app)) as its engine. Encrypting the archive is the
user's choice.

**Status: alpha, 0.3 in development.** The published releases, up to 0.2.7, are Live
alphas that only run from a USB stick. Version 0.3 can also be installed on the
computer's own disk and has its own full-screen interface; it is not released yet.

## What 0.3 does

- **Runs two ways:** installed on a disk inside the computer, or from the USB stick
  without installing anything.
- **Phone backup and gallery:** phones send their photos and videos over the home
  network, and the gallery opens on the server's own screen.
- **Files:** every file in the archive, by kind, device, year and month, with search
  and filters.
- **Smart search:** finds photos in the gallery by what is in them, such as "beach", on
  this computer only. On by default where the computer is strong enough; it can be turned
  off in Settings > Advanced. An NVIDIA or AMD graphics card can do this work faster.
  NVIDIA's driver is downloaded only after you accept its licence and needs a restart;
  without a usable card the processor does the work.
- **People in photos:** finds family members by their faces, on this computer only.
  Off until someone turns it on in Settings > Advanced.
- **Secret folder:** an encrypted folder that opens only on the server's own screen, with a
  password of its own. Its files do not show in the gallery, in search or on phones. If
  that password is lost, nobody can open the folder. Someone who examines the disk can
  still see how many files it has and roughly how large they are.
- **Import and Export:** copies photos and videos from a memory card or an external
  disk into the archive, and copies files from the archive to another disk. The
  source is never changed, each copy is checked, and an interrupted copy goes on.
- **One disk or two:** one disk keeps one copy of the files. With two disks, each
  file is kept on both by default, or the space of both disks can be joined. A second
  disk can also be added later in Settings, for an archive that has a whole disk of its
  own; until the copying is done there is still one full copy.
- **Damage check:** disks prepared for the archive are checked about once a month, while
  the computer is idle, or when you ask. With a copy on two disks, a damaged file can be
  repaired.
- **Nothing hidden:** a small panel on Home shows the work that runs in the background.
- **Restore:** an archive from an earlier installation can be opened again. For an archive
  on disks of its own, most settings and the paired phones come back with it. If one of two
  disks that hold the same files is lost for good, the other one opens for looking and
  copying out; nothing new is saved there.
- **Settings for the computer:** brightness, screen-off time, sound, keyboard layouts,
  colours and background, a fixed network address, an internet speed test and disk health.
  Where a computer lacks what a setting controls, the page says so.
- **Updates in place:** where the start disk has room for it, a new version is written
  next to the running one, and the computer goes back to the old version if the new one
  does not start properly.

### Not proven yet

0.3 has unit tests, but its full test run on a finished image is still to come. These
parts have not been shown to work on real hardware:

- a graphics card at work, with NVIDIA's real driver or on an AMD card;
- adding a second disk to an encrypted archive, and a power cut while it copies;
- opening an archive with one disk lost, on real disks;
- phones that go on after a restore;
- the Secret folder on a real disk, together with the running photo service;
- sound, brightness and screen-off on different computers.

The test lists are in `docs/qa/`.

## First setup

Setup asks everything first. Nothing is erased before the last page.

1. **This computer:** a hardware check with a rating, the network, the time and language.
2. **Where ALP-OS runs:** install on this computer, or run from the USB stick. An old
   archive can be restored here instead. "Find the best option" suggests a choice.
3. **Disks:** every disk shows what is on it and what can be done with it. Deleting a
   disk that holds files, Windows or macOS takes its own warning pages. The disk ALP-OS
   started from cannot be chosen.
4. **Lock or not:** files stay unlocked by default. Encryption needs a whole disk that
   is erased and prepared; a folder on a disk that keeps its files is never encrypted.
5. **Name and ALP-OS Password.**
6. **Ready to set up:** one summary of every answer. Only its Continue button starts
   the work.
7. **Recovery words, for an encrypted archive only:** 12 words to write down, with a
   check of three of them that cannot be skipped. The archive opens only with the
   ALP-OS Password or these words; nobody else can open it, not even the project.
8. **Phone:** connect a phone now, or later in Settings.

An encrypted archive asks for the ALP-OS Password at every start. The exception is a
restart that ALP-OS makes itself: the archive then opens once on its own.

## Phones

For now the standard Immich app connects over the home network. "Allow the Immich app"
in Settings > Advanced is on by default and uses plain HTTP, on the local network only.
The ALPArchive app, which connects over a paired, encrypted connection, is not
released yet. Phones sign in with a separate password that ALP-OS makes; the ALP-OS
Password is never sent to the photo service.

Access from outside the home is off by default. It needs the ALPArchive app and the
address of a relay server.

## Principles

1. Stability and reliability above everything.
2. Simple for a non-technical user.
3. Security and privacy by construction: the project never holds a user's key.
4. Mature open source components, no home-made cryptography.

## Build and test

Run `just` for the full list of commands.

| Command | What it does |
|---|---|
| `just check` | Format check, lints and unit tests |
| `ALP_PROFILE=installed just build-image` | The current image: installer and native screen |
| `just build-image` | The older Live image, frozen at 0.2.7 |
| `just test-vm-installed` | The first group of virtual machine tests for the current image |

To start an image in a virtual machine on your own computer, see
`docs/streams/local-vm.md`.

## Where to look

- `docs/spec.md`: the implementation specification (split copy in `docs/spec/`).
- `docs/adr/`: architecture decisions. Where they differ from the specification, the
  specification's header says which one applies.
- `docs/plans/`: plans, with what is built and what is still open.
- `docs/qa/`: test plans and checklists.
- `docs/security/`: security reviews, with what is still open.
- `docs/COLLABORATION.md`: how to work on the code.
- `crates/`: the system's programs. `ui/`: the web interface and all screen texts.
  `image/`: the image build. `tunnel/`: access from outside the home.

## License

AGPL-3.0-or-later, see `LICENSE`. Contact: alparchive@proton.com.
