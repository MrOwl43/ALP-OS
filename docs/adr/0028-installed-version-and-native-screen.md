# 0028 — 0.2.8: the installed version, and a native screen instead of a browser

- **Status:** accepted (owner decisions, 2026-11-24)
- **Date:** 2026-11-24
- **Spec reference:** blocks 1, 2, 4, 7 and "Local console"; ADRs 0005, 0009, 0010
- **Overrides:** where spec v0.5 and this ADR differ, this ADR wins (spec header, v0.6 note).

## Context

Laptop tests of Live 0.2.7 showed that the Chromium kiosk can be broken or
escaped from the keyboard: F1 broke the screen, Ctrl+T opened a tab that
reached the Chrome Web Store, and the console switch did not work. The owner
judged that an operating system cannot rest on a browser kiosk. The owner
also set the scale target for the final system: tens of terabytes per home.

## Decisions

1. **Focus moves from Live to the installed system.** 0.2.8 is the first
   installed version. Live stays frozen at 0.2.7 and gets security fixes
   only. A later Live version copies files in an orderly way to a connected
   USB disk, so they can be viewed on another computer or backed up further.
2. **Boot from USB, then install.** 0.2.8 still starts from a USB stick.
   Its goal is to install itself to a local disk. The user may instead keep
   running from the USB stick, which then manages the data disks.
3. **Disks that hold an operating system are never offered.** During disk
   detection, a disk with an existing OS (any recognisable boot or system
   partition: ESP with a boot loader, Windows, Linux root, macOS) is shown
   greyed out with the reason, and cannot be chosen. Formatting such a disk
   (advanced mode only, after a warning screen and a slide to confirm) is a
   later version; 0.2.8 does not offer it. **VERIFY** the detection rules
   (partition type GUIDs, file system signatures through `blkid`) in the
   block 7 plan.
4. **Data protection by number of disks (spec block 4).** *One disk: changed
   by ADR 0055 (2026-12-22): data `single`, metadata `dup`.* As first decided: one
   disk: Btrfs `dup` for data and metadata (protects against damaged files,
   not a dead disk; the screen says so). Two or more: `RAID1`. `RAID1c3`
   and `RAID10` allowed by explicit choice. RAID5/6 forbidden.
4a. **Every connected disk is listed** (internal, USB, SD), each with its
   role or the reason it cannot be used (for example "holds Windows").
   Later versions add roles: which disk (or disk group) is the **main
   archive** and which are **local backups** of it (a separate copy on its
   own disk, kept with snapshots, not a RAID mirror: it survives a mistake
   or damage that a mirror would copy). Advanced users may then choose
   where snapshots live. 0.2.8 lists all disks and builds the main archive;
   the backup role is designed so it can be added without changing the
   pool layout.
5. **Native screen, no browser.** The local screen becomes a native
   application: GTK 4 with libadwaita, written in Rust (gtk4-rs), running
   alone under the `cage` Wayland compositor. It talks to `alpd` over the
   same API the web console uses today, so no logic is rewritten. Chromium
   leaves the image. The Immich gallery, itself a web app, is shown inside
   the native app through an embedded WebKitGTK view locked to the gallery
   origin (no tabs, no address bar, no navigation elsewhere, no file
   dialogs except a later removable-media-only picker). Phones are not
   affected: they talk to Immich and the pairing API, not to this screen.
   Debian versions in the pinned snapshot 20261016T023245Z (trixie main,
   amd64, read from its Packages.xz on 2026-11-24): libgtk-4-1 4.18.6+ds-2,
   libadwaita-1-0 1.7.6-1~deb13u1, libwebkitgtk-6.0-4 2.52.6-1~deb13u1,
   cage 0.2.0-2 (chromium 150.0.7871.181-1~deb13u1, to be removed).
   trixie-security not checked yet.
   This replaces the "kiosk browser engine" of spec block 1 and the
   localhost web front end of block 7 and "Local console". **VERIFY** the
   pinned Debian versions of GTK 4, libadwaita, gtk4-rs and WebKitGTK
   (6.0 API), their security update cadence, and that they run on the old
   test laptops' graphics (software rendering fallback).
6. **Built for tens of terabytes.** Every screen, list, upload path, scrub,
   snapshot and index job is tested with a large archive (hundreds of
   thousands of photos), not only a small test set. Lists page and stream;
   nothing loads a whole archive into memory.
7. **Unchanged:** remote access is in 0.2.9 (owner requirement); the phone
   connection and upload fixes (large files one at a time, resume after a
   stall) are in 0.2.8.

## Consequences

- Tests for the screen move from browser automation to an accessibility
  tree driver; **VERIFY** the tool (for example dogtail or AT-SPI directly)
  in the plan. The kiosk lockdown tests (T-SEC-KIOSK-01) are rewritten for
  the native app and must include F1, Ctrl+T, Ctrl+N, Alt+Tab and the
  console switch.
- The image loses Chromium (large) and gains GTK 4 and WebKitGTK.
- The web console code (`ui/live`) stays for the frozen Live line only.

## Addendum (2026-11-29)

ADR 0029: "no encryption" means readable files on the stick and on the
installed system (the installed pool is made without LUKS for protection
`none`/`console`); keeping the stick asks no disk in the place step, the
archive's place comes after the password on the Where page; the recovery
step shows only for encrypted files.
