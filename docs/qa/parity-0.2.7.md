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
| Welcome | hardware check list, date, time and time zone (zone picker, "which time is right" question), network line with "Connect to Wi-Fi" | `start.rs` welcome page | ok (2026-11-26) | pass: welcome, zone (Cancel and Confirm now stay in view). UX P1 setup 4 (branch `ui-p1-0286`, 1366x768): one line "This computer is ready" with the checks behind Details (welcome-details), a row only for what is wrong (toosmall), time zone as city and time, no Wi-Fi button, "Nothing on this computer has been changed yet." `ui-0287` (2026-11-30, `code-orchestrator/0.2.87-ui/`): lead "First, a quick check of this computer. Then we set things up together."; a Screen row opens resolution and scale (welcome, welcome-screen at 1366x768, 1920x1080-150). |
| Too small | under 4 GB memory: power off | — | ok | pass: toosmall (fixed in this pass: alpd says `fail`, the page looked for `bad`, so a 2 GB computer could go on; the reason now shows first and Continue is off) |
| Network | cable status, Wi-Fi list, password, WPA3→WPA2 note, Check again, skip with a note | `start.rs` network page | ok (2026-11-26) | pass: network, network-wifi (the password form now scrolls into view) `ui-0287` (2026-11-30, `code-orchestrator/0.2.87-ui/`): cable first ("You're connected with a cable." and "Use Wi-Fi instead"; network-cable); the Wi-Fi password in a small window over the list that keeps the typed password with a spinner while alpd joins and says a refused password plainly (wifi-connecting, wifi-failed, 1280x720); an older Wi-Fi job no longer moves the page. |
| (0.2.8) Place | install on a disk, or keep running from the stick | install pages | ok | pass: install, install-disks (1280x720, 1366x768), install-confirm. Open: no step counter on the install page; the UX review's split into one question per page is not done `ui-0287` (2026-11-30, `code-orchestrator/0.2.87-ui/`): split into one question per page: "Where should ALPArchive run?" (install-place), "Which disk should ALPArchive go on?" (install-disk), "Where should your photos be kept?" (install-photos: old archives on top as "Open your old archive", the mirroring note, the ALPArchive disk not offered again); disk lines in plain words ("512 GB · has Windows on it"); Refresh on both disk pages; same card width as the other setup pages; erase confirm unchanged (install-confirm, 1280x720). Owner's new order (password before the archive disk, encryption last): plan in `code-orchestrator/0.2.87-setup-order-plan.md`, not done. |
| Protect / Password | protection level and password | setup protect page (yes / no, then a calm "Keep your files open?" confirm with Back and a button) + password page ("console" password or "No password") | ok (owner chose to keep it, 2026-11-26). Installed version: no encryption makes the pool without LUKS (ADR 0029, 2026-11-29) | pass (`ui-p1-0286`, 1366x768): encrypt (the review's wording with the 15 recovery words, Back to Network or the place step, no "You choose once, now."), password ("ALPArchive password" everywhere, "Write it down" in the lead, live ticks: at least 8 characters, both match). Steps are named: "Step 4 of 7 · Password". encrypt-no (ded9314): two plain lines, Back and "Keep files open" in the footer, no slide; UX approved 2026-11-30 `ui-0287` (2026-11-30, `code-orchestrator/0.2.87-ui/`): "Keep your files open?" is the only title while the confirm shows (keep-open). |
| Where / Progress | archive disks and making the archive | Installed: install page data disks + setup pool page. Running from the stick: `where_page.rs` after the password (ADR 0029): the folder `ALPArchive` on the disk's own file system, nothing erased (plain without encryption, encrypted with it); with encryption also "erase whole disks for a protected pool" (install disk list, stick kept); progress on the setup pool page; Later; disks above 2 GB, warning under 8 GB | ok (2026-11-29). Reopening a folder from another stick and "Prepare (erase) this disk": gap | pass: where, words-reopen ("Open my archive" stays in view). The Where page uses a tick box for a single choice (small). `ui-p1-0286`: making-archive shows a spinner and "Starting…" at 0 % (alpd says "with a new key" only when encrypting) `ui-0287` (2026-11-30, `code-orchestrator/0.2.87-ui/`): Refresh button; the pool choice reads "Use the whole disk only for ALPArchive" with what it does. |
| Recovery | 15 words, type three back, skip with a reminder | setup recovery pages, only when the files are encrypted (`archive.encrypted`, else level `password`/`strong`; ADR 0029) | ok (2026-11-29) | pass: recovery, recovery-words, recovery-check, recovery-check-wrong (1280x720; the problem now scrolls into view, Enter moves through the three words). Fixed (`ui-p1-0286`): no second ask for the password set in this setup (kept in memory only until setup moves on); "Set up later" is a quiet link with "Without the words, a forgotten password means lost photos." (recovery, 1366x768) |
| Phone | connect a phone (pairing), skip | setup phone page + pairing pages | ok | pass: phone, pair-qr, pair-approve (1366x768), pair-immich-app, pair-immich-cert, pair-immich-connect (new Done button), pair-immich-pw. `ui-p1-0286`: "Back up your phone", "Show the code to scan", quiet "Later", and what the phone needs (free photo app, same home network) on the page (phone, 1366x768) |
| Done | "All set" | home | ok | pass: home (1280x800) |
| Reminders | skipped steps shown on home with "Do it now" | — | ok (Set up takes you to the right Settings page) | pass: reminders (1366x768) |

## Everyday pages

| 0.2.7 page | Native | Status | 0.2.86 walk |
|---|---|---|---|
| Lock / unlock (sign in) | lock page | ok | pass: lock (1366x768; fits, sign-in in view). `ui-p1-0286`: four facts in one centred row, temperature and last backup hidden until they have a value, live activity off unless "Show live activity" is on in Settings > Display (lock, lock-activity); "ALPArchive password" in the field |
| Home (tiles, gallery button) | home page | ok | pass: home (1280x800, 1366x768). Open (UX review P1): the Photos tile is large and mostly empty `ui-0287` (2026-11-30, `code-orchestrator/0.2.87-ui/`): status, one row of five equal tiles, then the Photos, Settings and Lock buttons (home). |
| Gallery (locked embedded view) | gallery page | ok | pass: gallery-wait (new: "Your photos are starting…" with a spinner, tries again by itself every 5 s; gallery-fail is the older shot and now only appears when the gallery refuses) |
| Status tray (network, disk, battery, clock) | top bar | ok, check items | pass: seen in every shot (address, disk, battery, clock, messages, settings, power) |
| Errors list behind (i) with codes | — | ok | pass: msgs (1366x768; the panel is now as tall as its messages) |
| Phone approve pop-up | pairing pages | ok | pass: pair-approve (1366x768) |
| Shut down / restart with steps | top bar power + alpd | ok (no step list: gap, small) | pass: power (1366x768; the ask before switching off) `ui-0287` (2026-11-30, `code-orchestrator/0.2.87-ui/`): one shared page "Restarting…/Switching off…" with alpd's progress bar and step, a plain error with Try again and Back when alpd refuses; used by the top bar, Settings > Power, the end of the install and the setup (power-restart). |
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
| Phones | list, add phone, disconnect, only paired phones | `phones.rs`, `dialogs.rs` | ok (2026-11-26) | pass: set-phones (1366x768). `ui-p1-0286`: "Add a phone" is the main blue button on top with what a phone needs; Disconnect is a quiet text button (red on hover) that still asks for the password first |
| Password | change password, recovery code check / make / replace (only for encrypted files, ADR 0029), serious encryption | `account.rs` (change password only when alpd announces `password_change`, which it does not yet; "serious" extra passphrase not ported, see notes) | ok (2026-11-26) | pass: set-password (1366x768). Open: "ALP password" instead of "ALPArchive password" |
| Disk | archive place, space bar, encrypt later | `disk.rs` ("Set up" opens the Where page while running from a stick, else says what to plug in; encrypt later for Live's folder only) | ok (2026-11-29) | pass: set-disk (1366x768). Open (UX review P1): no Check disk or Safely remove `ui-0287` (2026-11-30, `code-orchestrator/0.2.87-ui/`): "Check disk or safely remove" opens the Disks page (alpd `disks/check`, `disks/eject`) (settings-backupdisk). |
| Chain | show / leave / set up | `chain.rs` (alpd still has all chain routes) | ok (2026-11-26) | pass: set-chain (1366x768) |
| Network | status, change Wi-Fi | Network page (from settings) | ok (2026-11-26) | pass: network, network-wifi (same page). `ui-p1-0286`: set-network shows the address phones use and the Wi-Fi name (1366x768) `ui-0287` (2026-11-30, `code-orchestrator/0.2.87-ui/`): same page as the setup (cable first, Wi-Fi window) (settings-network). |
| Display | size, resolution, natural scrolling, background, lock after, lock screen shows, screen saver | `display.rs` (size applies as text size; natural scrolling and idle choice show only when alpd announces them) | ok (2026-11-26) | pass: set-display, set-display-b (1366x768; the text-size marks sit inside the card). `ui-p1-0286`: "Show live activity" (off by default, kept in the screen's own prefs file) `ui-0287` (2026-11-30, `code-orchestrator/0.2.87-ui/`): Screen group first: Resolution (list from alpd, 15-second "Keep this resolution?") and Scale (Automatic, 100-200%) chosen apart, replacing the text-size slider; alpd's automatic scale rounds down (a 14" 1080p panel: 150%, was 175%); card widths no longer scaled twice at 150% (settings-display). |
| Time | date and time, sync now, time zone | sync + zone | ok (2026-11-26) | pass: set-time (clock follows the chosen time zone, 11e5ed1) |
| Power | battery, shut down, restart | power | ok | pass: set-power (11e5ed1). `ui-p1-0286`: titles "Start the computer again" / "Turn the computer off" with one line each; buttons "Restart now" / "Switch off" |
| About | version, update | about | ok | pass: set-about (updates, hardware and credits, 11e5ed1). `ui-p1-0286`: the update line in plain words with the version ("You have the latest version (0.2.86).", "Version 0.2.90 is ready to install.") |
| Advanced | disks, files, terminal, reset, install | install | ok (10-minute password gate; install row kept) | pass: disks, files, terminal-starting, reset-1, install (see the rows above) |
