# Native screen vs the 0.2.7 web screen: parity list

Rule (owner, 2026-11-26): before every test build, every page, setup step
and setting that 0.2.7 had must exist on the native screen (`alp-screen`)
or be marked here as consciously dropped or moved, with the reason. The
first-start VM test (T-SCREEN-01 part "first start") must pass too.

Status: **ok** ported · **gap** missing (must be ported) · **later** moved
to a later version with the owner's agreement · **dropped** on purpose.

**0.2.86 walk** (2026-11-30, branch `ui-audit-0286`): the real `alp-screen`
against the mock alpd at 1280x800, 1366x768 and 1280x720. **pass** = the
page works and nothing is cut off at all three sizes; **fail** = a defect
is still open (named in the cell). Screenshots are in the shared folder
`code-orchestrator/0.2.86-ui/` as `after-<name>-<WxH>.png`; the cell gives
`<name>` (all three sizes unless one is named).

## First setup (0.2.7 order, with the 0.2.8 install step)

| 0.2.7 step | What it does | Native | Status | 0.2.86 walk |
|---|---|---|---|---|
| Welcome | hardware check list, date, time and time zone (zone picker, "which time is right" question), network line with "Connect to Wi-Fi" | `start.rs` welcome page | ok (2026-11-26) | pass: welcome, zone (Cancel and Confirm now stay in view) |
| Too small | under 4 GB memory: power off | — | ok | pass: toosmall (fixed in this pass: alpd says `fail`, the page looked for `bad`, so a 2 GB computer could go on; the reason now shows first and Continue is off) |
| Network | cable status, Wi-Fi list, password, WPA3→WPA2 note, Check again, skip with a note | `start.rs` network page | ok (2026-11-26) | pass: network, network-wifi (the password form now scrolls into view) |
| (0.2.8) Place | install on a disk, or keep running from the stick | install pages | ok | pass: install, install-disks (1280x720, 1366x768), install-confirm. Open: no step counter on the install page; the UX review's split into one question per page is not done |
| Protect / Password | protection level and password | setup protect page (yes / no with UNPROTECTED warning and slide) + password page ("console" password or "No password") | ok (owner chose to keep it, 2026-11-26). Installed version: no encryption makes the pool without LUKS (ADR 0029, 2026-11-29) | fail (words): encrypt, encrypt-no (1280x800). No Back on the encrypt choice, "You choose once, now." is still there, the 15 words are not mentioned, "ALP password" instead of "ALPArchive password" |
| Where / Progress | archive disks and making the archive | Installed: install page data disks + setup pool page. Running from the stick: `where_page.rs` after the password (ADR 0029): the folder `ALPArchive` on the disk's own file system, nothing erased (plain without encryption, encrypted with it); with encryption also "erase whole disks for a protected pool" (install disk list, stick kept); progress on the setup pool page; Later; disks above 2 GB, warning under 8 GB | ok (2026-11-29). Reopening a folder from another stick and "Prepare (erase) this disk": gap | pass: where, words-reopen ("Open my archive" stays in view). The Where page uses a tick box for a single choice (small) |
| Recovery | 15 words, type three back, skip with a reminder | setup recovery pages, only when the files are encrypted (`archive.encrypted`, else level `password`/`strong`; ADR 0029) | ok (2026-11-29) | pass: recovery, recovery-words, recovery-check, recovery-check-wrong (1280x720; the problem now scrolls into view, Enter moves through the three words). Open: the step asks for the password again right after it was set |
| Phone | connect a phone (pairing), skip | setup phone page + pairing pages | ok | pass: phone, pair-qr, pair-approve (1366x768), pair-immich-app, pair-immich-cert, pair-immich-connect (new Done button), pair-immich-pw |
| Done | "All set" | home | ok | pass: home (1280x800) |
| Reminders | skipped steps shown on home with "Do it now" | — | ok (Set up takes you to the right Settings page) | pass: reminders (1366x768) |

## Everyday pages

| 0.2.7 page | Native | Status | 0.2.86 walk |
|---|---|---|---|
| Lock / unlock (sign in) | lock page | ok | pass: lock (1366x768; fits, sign-in in view). Open (UX review P1): the live activity panel takes half the screen; "ALP password" in the field |
| Home (tiles, gallery button) | home page | ok | pass: home (1280x800, 1366x768). Open (UX review P1): the Photos tile is large and mostly empty |
| Gallery (locked embedded view) | gallery page | ok | pass: gallery-wait (new: "Your photos are starting…" with a spinner, tries again by itself every 5 s; gallery-fail is the older shot and now only appears when the gallery refuses) |
| Status tray (network, disk, battery, clock) | top bar | ok, check items | pass: seen in every shot (address, disk, battery, clock, messages, settings, power) |
| Errors list behind (i) with codes | — | ok | pass: msgs (1366x768; the panel is now as tall as its messages) |
| Phone approve pop-up | pairing pages | ok | pass: pair-approve (1366x768) |
| Shut down / restart with steps | top bar power + alpd | ok (no step list: gap, small) | pass: power (1366x768; the ask before switching off) |
| Import from a USB disk | — | later: alpd has no import routes (media/browse, import) yet | n/a (later; nothing to walk) |
| Files (USB disks) | — | ok: read only; photos and text open; videos are not played yet | pass: files, files-text ("1 name" grammar fixed) |
| Disks and format (danger + slide) | — | ok | pass: disks (Offline on one line), format, format-confirm, format-progress (1366x768). The mock's time text is said twice, real alpd text is not |
| Terminal (advanced) | — | ok (locked viewer on the local terminal port) | pass: terminal-starting, terminal-fail (1280x720) (no more browser error page; it waits and tries again) |
| Reset everything (danger + slide) | — | ok (password, two warnings, slide, progress) | pass: reset-1, reset-1-open (1280x720), reset-2, reset-3 (no "encrypted" or "recovery key" for open files). The progress page was not captured (the mock finishes at once) |
| Chain (8-word code, join, leave) | `chain.rs` | ok (2026-11-26) | pass: set-chain (1366x768; join and leave dialogs not opened) |
| Screen saver | `saver.rs` (starts after the lock time, locks, any touch ends it; the choice is kept in a small file) | ok (2026-11-26) | pass: saver, saver-touched (1280x720, 1280x800) |

## Settings (0.2.7 had ten categories)

| Category | 0.2.7 rows | Native | Status | 0.2.86 walk |
|---|---|---|---|---|
| Phones | list, add phone, disconnect, only paired phones | `phones.rs`, `dialogs.rs` | ok (2026-11-26) | pass: set-phones (1366x768). Open (UX review P1): Disconnect buttons are loud, "Add another phone" sits at the bottom |
| Password | change password, recovery code check / make / replace (only for encrypted files, ADR 0029), serious encryption | `account.rs` (change password only when alpd announces `password_change`, which it does not yet; "serious" extra passphrase not ported, see notes) | ok (2026-11-26) | pass: set-password (1366x768). Open: "ALP password" instead of "ALPArchive password" |
| Disk | archive place, space bar, encrypt later | `disk.rs` ("Set up" opens the Where page while running from a stick, else says what to plug in; encrypt later for Live's folder only) | ok (2026-11-29) | pass: set-disk (1366x768). Open (UX review P1): no Check disk or Safely remove |
| Chain | show / leave / set up | `chain.rs` (alpd still has all chain routes) | ok (2026-11-26) | pass: set-chain (1366x768) |
| Network | status, change Wi-Fi | Network page (from settings) | ok (2026-11-26) | pass: network, network-wifi (same page) |
| Display | size, resolution, natural scrolling, background, lock after, lock screen shows, screen saver | `display.rs` (size applies as text size; natural scrolling and idle choice show only when alpd announces them) | ok (2026-11-26) | pass: set-display, set-display-b (1366x768; the text-size marks sit inside the card) |
| Time | date and time, sync now, time zone | sync + zone | ok (2026-11-26) | pass: set-time (clock follows the chosen time zone, 11e5ed1) |
| Power | battery, shut down, restart | power | ok | pass: set-power (11e5ed1). Open: titles repeat the button words ("Restart now · Restart now") |
| About | version, update | about | ok | pass: set-about (updates, hardware and credits, 11e5ed1) |
| Advanced | disks, files, terminal, reset, install | install | ok (10-minute password gate; install row kept) | pass: disks, files, terminal-starting, reset-1, install (see the rows above) |
