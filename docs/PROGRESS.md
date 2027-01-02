# ALP-OS — Progress

Short state for the next session. Details: ADRs, `docs/streams/*.md`, PRs.

**0.70, the approved demo in code (2027-01-02, not built, the owner says when):** part 1 (the look: landscape, paper, glass, ADR 0102) and part 2 (the
setup: one flow from Welcome to the phone, three warnings, one icon table, the time by hand, ADR 0103 to 0107) are written. Unit tests, the walk with
the keyboard and the widths of every page pass; no VM run (`t-screen-01.sh` was changed and has not run), nothing on a real computer.
Written at the same time on another branch: Files, Import and Export. **Next:** the boot menu and the loading screen, Home and the lock screen, Settings, the gallery.

**Safe delete shows its progress, warnings corrected (2026-12-31, `M/0.3.7-notes`; not pushed, not built):** the reset page stays in front, also
when the screen locks, and says not to switch off; a quick delete no longer says that files cannot be restored (ADR 0097). Not seen in a VM yet.
**Open:** alpd does not refuse a shutdown while a delete runs.

**0.3.65 notes fixed (2026-12-30, branch `M/0.3.7-notes`; not pushed, not built):** setup may erase old archives and old ALP-OS installs, Disks
screen, setup flow and messages, Secret folder waiting, review findings (partly failed Safe delete, second-disk add, CodeQL pins). Tests pass in
Docker; no VM run, nothing on real hardware. **Open:** no VM scenario for the new erase
paths; `check-commit-messages.sh` fails on two older commits (14a4099, 7d452be). Decided and
in the code: a USB hard disk or SSD may hold the second copy (ADR 0058), files of unused internal disks are checked (ADR 0022). Secret folder: to be confirmed on the owner's machine.

**0.3.7, state of 2026-12-29 (not built, the owner says when):** in the code since yesterday: the picture of an external SSD (ADR 0098), a faster
import (ADR 0099), long texts with the rest behind a "?" (ADR 0100), Files coming back to where it was left (ADR 0077), the gallery search (ADR 0076),
no code on the screen during the start (ADR 0090), one name for the password. CI is green without the VM tests. None of it has run on a real computer.
**Next: the owner's yes for demo 0.55, then its screens in code:** Files and Import as one finder (one click marks a file, Space shows it, a double click
opens it; a Select mode; a side menu that can be edited; tags), the Archive (files that the gallery does not show), one tile for the archive disk on
Home, the boot menu, the waiting page of the phone, Trackpad settings, and the older ones: phone by cable, details of a photo, merging people.

**0.3.7 (2026-12-28; not built, the owner says when):** `M/0.3.65` is merged with the fixes of the owner's findings on 0.3.6, and with four
older fixes that were left on `M/base-0.3.5` (a `.ts`, `.mod` or `.dv` file hid the rest of its folder from an import; the way back when the first
disk of a mirror does not open writable; two of tests). Not in, as before: the screen that ends itself, update addresses per product.
"Replace a hard disk", use without a mouse and the gallery question stay hidden. More changes to the screens may come first.
The loading screen is made to come at once and to stay until the first page can start quickly (ADR 0075, change of 2026-12-28), and the
boot log says which way the computer started (ADR 0090). Neither has run on a real computer.
Backups pause while the Secret folder is made (ADR 0057), and an import skips what a phone sent already (ADR 0077).
**Open: on the owner's computer making the Secret folder still never ends, also with an idle disk. Cause not known.**
"Destroy archive" ends with a choice, safe or quick; every other disk is only formatted quickly (ADR 0097, demo 0.48, T-SAFEDEL-01). Times on real disks are not measured.
Demo 0.47 (phone by cable, details of a photo, merging people) waits for the owner; the merge itself is in alp-faces already.

**Audit of 0.3.65 (2026-12-29, `M/0.3.65-audited`, merged into 0.3.7 on 2026-12-30, no new version):** all 20 findings and the 12 points of its code review are
fixed: setup and erase survive a power cut (ADR 0101), one address may hold 128 web connections, a photo's edit file goes beside it,
removing a person with very many faces is finished by the next run, a damaged gallery backup is not read again and again.
CI: all green at `0280abc4` (run 52412494692, all 12 VM groups; no image kept). Open: no end-to-end test for a damaged gallery backup; a `data` folder that lost its id before this (ADR 0101).

**Audit of 0.3.6 (2026-12-27, `M/0.3.6-audited`):** a list of files that could not be read to its end now says so instead of
looking complete; a revoked phone is cut off at once by a restart of the web server, other settings let a running upload finish;
unused code is out (Health screen, sample pages, `spikes/`). An installed computer still takes no new version (`docs/plans/installed-updates.md`);
T-REMOTE-02 runs on CI. Open for the owner: the update file is 2.7 GB and a GitHub release file stops at 2 GiB, so a release now
fails with a clear message until the file is smaller or kept elsewhere; the unused storage interfaces the spec names stay.

**0.3.65 (2026-12-27, `M/0.3.65`):** the second outside review plus the audit fixes, built as a test image. Checklist: `docs/qa/test-0.3.65-checklist.md`.
Tests brought up to date: a restart is now seen by the VM ending (`ALP_RESTART_WAIT` in `run-vm.sh`; it was
stopped too early before), T-LIVE-04 asks for the archive to be erased (Start over keeps it otherwise), T-LIVE-05, T-PHONEPW-01, T-MIRROR-02.
Found by T-LIVE-04 and fixed (`80414a1b`): Start over could leave the old maintenance password (`admin.pwd`) on the stick, because
a sign-in's key work wrote it again; the reset now takes the same lock. CI run 52137091622: all 12 VM groups and all checks pass.
On the Mac (emulated) the image passes T-LOCAL-SCREEN, T-BOOT-04, T-NET-01 and T-API-01. T-PAIR-01 and T-UI-01 cannot run there
(no `sfdisk`, `mkfs.ext4`, `socat` or GNU `mktemp`); both pass on CI. The image is in `builds/0.3.65/` on the owner's Mac. Next: the owner's laptop test. `M/0.3.6-audited` does not have this fix.

**Second outside review (2026-12-27, for the build after 0.3.6, not merged):** all 1,099 findings are fixed, answered with a reason, or wait
for the demo (texts and looks). ADR 0096. Only unit tests, the screen tests and stand-ins ran; T-REMOTE and `cargo deny` did not. Real
computers have to show: two archive disks with one pulled out, a power cut, a full stick, a card pulled out during an import.

**Next test build (after 0.3.5; nothing built yet, 2026-12-25):** the owner's findings on 0.3.5. ADR 0081 (the archive opens
sooner), 0082 (no check by itself), 0083 (no message moves the tiles), 0084 (a search has an end), 0085 (a full file manager,
T-FILEMAN-01), 0086 (keys in Files, system log), and additions to 0057 and 0076. The code review is done and its findings
are fixed (T-FILEMAN-01 passes again). A real image build still has to prove `trim.sh`. Left: the owner's yes
for the build. Open: a computer refused to start once; no cause found, its log is asked for.

**Review fixes for 0.3.6 (2026-12-25, merged):** every finding of the outside code review is fixed or
its reason to stay is written down (ADR 0087). Only unit tests, the display test and stand-ins ran. Real hardware has to show: the
screen waking on a laptop and over DisplayPort, a USB disk that hangs or drops out, a full disk, the older MacBook, memory on a
4 to 8 GB computer, an NVIDIA card. Open: the owner's yes for the new words.

**An installed system starts from its own disk (2026-12-25, ADR 0088):** the start stick may stay in. Tested with the real udev and
virtual disks; a real image build and T-INST-01 have to show it in the start file, real computers the firmware part.

**Boot and base review (2026-12-25, ADR 0089):** the installer reads the copied system back, safe graphics leaves NVIDIA's driver
out, time limits add up, and the small ones. Open: B13 and B14 for a log of a real computer.

**Since then (2026-12-26):** setup can erase a disk with encrypted Linux (B4, in ADR 0089). ADR 0090 (B1 and the owner's new wish): the
menu's ALP-OS icon picks the way by the firmware, and a start that fails early restarts, three times at most. The start stick's
message is in the bottom bar (owner's yes, also for the new pictures). Open: `alp-start.efi`, and `alp-menu.efi` before it (ADR 0108),
have not run on any computer; T-BOOTMENU-02 is written for both and has not run either.

**Install on this computer keeps the archive (2027-01-02, ADR 0109):** from a stick whose archive is open, only ALP-OS moves. T-INST-07 is
written for the whole way (CI group `installed-h`) and has not run: it waits for the owner's word, as T-BOOTMENU-02.

**From the test of 0.3.5 on a real computer (2026-12-26, ADR 0092):** an unplugged archive disk is told in the bottom bar of
every screen and stops the photo service; waiting words and centred pages stay in the middle; no text says "server".
Only a real disk proves the unplugging.

**Wi-Fi on 2.4 GHz (2026-12-26, ADR 0093):** reported refused with the right password while 5 GHz joins. Cause not known (no log). A third,
oldest way to sign in is tried, the password is blamed only when it was checked, and the saved report has the reason. Open: that router.

**Search and transfers (2026-12-26):** right-to-left searches repaired and measured with the real models at each run of T-GALLERY-01
(ADR 0084); import waits for the disk once a group, Wi-Fi does not save power (ADR 0091). Open: the speed of a phone's backup was
never measured on a real computer.

**Smart search (2026-12-26, ADR 0094, demo 0.45 approved):** true counts, stop and start, status in Settings > Gallery and the
notifications window, the graphics card's driver offered there, the gallery's search page says how many photos were searched. Heat
counts above 91 °C for a minute. Open: an independent review; real computers have to show speed, heat, memory and an NVIDIA card.

**Disks, setup and keys (2026-12-26):** the outside audit's serious findings about erasing, setup and encryption were read one by one;
the real ones are fixed with tests. Open: words on the export page when the chosen disk is unplugged (the list is then empty and the
button grey; needs the demo), and a way out of a damaged recovery-code note. The first two 0.3.6 builds stopped in their own check
of the start file: `check-uki.py` did not know this image's plain archives between the compressed ones; fixed, and tried on a
made-up start file with the same parts. Open: why the state answer took over 3 s in a test on the build server.

**Home at 75% on 1280 x 800 (2026-12-26):** a gallery that did not start made the page wider than the screen; fixed, T-WIDTH-01 looks at it.
Why the gallery did not start on that computer is not known (no log).

**Earlier (2026-12-24): read `docs/plans/0.3-handoff-0.3.3.md` first** (0.3.3 test builds,
what the owner still tests, open items), then `docs/plans/0.3-boot-next.md` (next boot steps).

## Rules of the owner for every screen (2026-12-24 and 25)

- **No message moves the tiles** (ADR 0083). A message goes to the status window on Home, floats at the lower edge of any
  other page (`style::with_messages`), and only a too hot computer or a wrong password at the lock screen uses the bottom
  bar. The display test (`no_message_moves_the_tiles`) stops the build when a message moves something.
- Check list for every build: each changed screen as a picture at 1366 x 768, with and without a message; no button whose
  whole path was not run; the build stops when a file a feature needs is missing.

## The second developer's work merged (2026-12-24)

- What is in, what waits for a demo and what stays out: `docs/plans/0.3-second-developer-merge.md`.
- Only unit tests, the screen smoke test and an image build ran; no VM test. **Before a release, on a real photo
  service:** import, bin, empty the bin: only that file may go (VERIFY list in ADR 0070).
- Every phone has its own gallery password (ADR 0073, T-PHONEPW-01): not yet tried with a real photo service or phone.
- "Reverse scroll direction" now works everywhere (ADR 0074, T-SCROLL-01): not yet tried with a real touchpad or mouse.
- Test build 0.3.5 holds all of it, and: photos under the phone that sent them (ADR 0077), the gallery loaded with the
  screen and its live line (ADR 0076, T-GALLERY-01 presses every button with the real photo service), a white loading
  screen (ADR 0075), smart search repaired, the photo on the lock screen (ADR 0078), the outside test report's findings
  (ADR 0079, 0080). Not yet tried on a real computer or with a real phone.
- Open: no test covers a power cut in the first database start, or going on with one disk; T-LIVE-05 and 06 have not run
  in CI yet.
- Added on branch M/base-0.3.5, after the 0.3.5 image, so not in it: import no longer loses the rest of a folder after a
  `.ts`, `.mod` or `.dv` file (musl only; CI now tests with musl too); going on without the newest files is taken back
  when the first disk does not open writable (ADR 0068, third addendum); T-LIVE-04 and the mirror tests repaired.

## 0.3 (2026-12-21, branch claude/project-thread-fytyq7)

- Base: M/combined-0.2.93 + M/term-decisions (holds all 0.2.89 work). Reference for screens:
  clickable demo 0.27; plan `docs/plan-0.3` in the GUI repo.
- Done: `alp_hw::inspect::disk_rules` (what setup offers per disk, all-combinations safety test,
  not wired yet); recovery code 12 BIP-39 words, old 15-word papers still open, three-word check
  mandatory (ADR 0048); two disks: second copy by default, "use all the space" option in the
  installer and API (ADR 0049; screen waits for the demo). cargo test/clippy and T-UI-SMOKE pass;
  VM tests not run (owner rule).
- Also done: per-disk `offers` in `alp-installer disks` (delete offered only when the install would
  take the disk); Windows/macOS delete guard `--delete-os` checked again at execute time; delete
  wizard logic (`alp-screen::delete_wizard`) and GTK pages (`delete_page`, preview page
  "delete-wizard"; STOP icon waits for the icon pack). Two review rounds, no blockers.
- Also: "empty" disk = wipefs finds no signature (plan and execute time); hardware rating 1-10
  (ADR 0050, not on a screen yet); "Find the best option" advice (`best_option`, `best` in
  `alp-installer disks`); screen model reads the offers. Review round done, fixes applied.
- Owner decided 2026-12-21: Settings > disk format deletes Windows/macOS only through the same
  three screens. Waits for the demo; today it is still one red warning (`os_erase`).
- No secret in a log (ADR 0062, branch claude/0.3-no-secrets-in-logs): terminals, sudo and nginx
  closed; `hide`, `quiet_panics`; T-NOLOG-01/02 and a source check in CI. Test tasks:
  `docs/qa/0.3-no-secrets-in-logs-tests.md`.
- Next: put the wizard and offers into the 0.3 disk pages (S6/S7) once the demo is approved; then
  the other screens in plan order.

## 0.2.92 field fixes (2026-12-18, branch M/combined-0.2.93)

- State: batches 1-4 from the owner's "ALP-OS test 0.2.92.docx" merged; full CI green
  (run 50236654456, all VM groups incl. new installed-d / T-SCREEN-04).
- Batch 4: two-disk copy back in first setup (off by default); installed photo store on the
  pool (not the 1 GiB index; Live told apart by seed/pool record); ALP-REPORT FAT 512-byte
  sectors; neutral first screen page; shutdown stops alp-immich-images before closing the
  archive; both terminals in a VTE window, Settings terminal as limited user alp-user
  (ADR 0047, security review fixes). run-vm.sh fails fast on a probe over the SMBIOS limit.
- Open: boot text starts big (cause unknown; boot log now lists console/graphics lines);
  ADR 0047 open points 1-4 wait for the owner (folder-archive home, LAN ports, size cap,
  tty2 login); T81 (photo service ready to run) and T82 (add a disk later) after this.
- Owner rule: no new image (0.2.93) until the owner finishes the 0.2.92 checklist; ask then
  how to number it. Main still has the stale libheif 1.21.2-3ubuntu0.7 pin.

## 0.2.9 combined test (2026-12-15, branch M/combined-0.2.89)

All fixes for the owner's 0.2.89 report in one branch: PRs #15–#23 (photo start, maintenance terminal, Start over,
remote access, network settings, boot/report/stick-free start, locked disks, Live archive on internal disks, setup
Back/names), the base fixes, plus M/combined-photo-fix (unpack onto the pool on installed systems, one alp-live-tls
run at a time, T-LIVE-02 at 4 GB) and M/combined-screen-fix (text screen only after systemd gives up,
`RestartMode=direct`). Test image 0.2.92 (CI run 49552812939); laptop checklist `docs/qa/test-0.2.92-checklist.md`.
App test APK from Alparchive-mobile M/remote-access-fixes (run 49514267417). T-SCREEN-01 was blank once (run
49543285827 attempt 1) and passed on re-run: watch it.

Owner decisions 2026-12-15: ADR 0046 accepted; "Delete everything" resets the network to automatic (in
FIRST_SETUP_FORGETS here; PR #19 has its own reset_network(): keep one when landing, and make PR #17's "Reset ALP-OS
Settings" reset the network too); advanced network settings later (T80); land on main as fresh commits under the
ALP-OS author, one per fix area (older commits carry the old identity), after a clean laptop test of 0.2.92.

Next: owner's 0.2.92 laptop test, then squash per fix area onto main and close PRs #15–#23 as superseded.

## Family account fix (2026-12-15, branch M/basefix-immich)

Phones never got their phone password and the console gallery never opened (T-IMMICH-01, T-IMMICH-03, T-GAL-01 since
CI run 48923960849): the family key's rights list held `asset.create`, which Immich v3.3.3 does not have (commented out
in its `Permission` enum), so every key request got 400 and the 30 s retry failed the same way. Removed; a unit test
checks every right against Immich's own list (`crates/alp-live/src/immich-permissions.txt`, tied to images.lock).
`phone/pair` now gives the password in the same answer that made the account. T-IMMICH-01/02/03 and T-FORMAT-01 sign in
with the phone password from the pairing answer (`qa_phone_pw_probe`/`qa_phone_pw` in tests/lib/qa.sh, masked in the
log). Checked: cargo fmt/clippy/tests, shellcheck 0.11.0. NOT run: the VM tests (CI only).

## 0.2.89 state (2026-12-12)

Console API on Unix sockets (ADR 0040): alpd serves `/run/alp/api/console.sock`
(0660, group alp-kiosk: the screen, `alpctl` health check, tests) and `phone.sock` (0660, group www-data: nginx; only
`pair/v1/request`, `pair/v1/status`, `gallery/gate`, else 404). nginx uses `proxy_pass http://unix:...`. TCP 8411 exists
only with `ALP_CONSOLE_TCP` (loopback; set only by the frozen Live profile's drop-in, its Chromium kiosk needs it).
Tests: cargo fmt, clippy, workspace tests, shellcheck pass. NOT run: VM scenarios and `nginx -t` (no /dev/kvm and no
nginx on the build VM): T-TERM-01 (new socket checks), T-PAIR-01, T-SCREEN-*, T-IMMICH-*, T-INST-*, T-UPD-*, T-LIVE-*
and the other scripts switched to `curl --unix-socket` need a CI run.

Decisions (owner, 2026-12-09 to 2026-12-12):
- The archive is **not encrypted by default**. Setup steers to "Keep my files unlocked"; encrypting is an explicit
  button with a locked padlock: explanation window > slide > ALP-OS Password > 15 recovery words. The words exist
  only on that path (tested). Home shows an open-padlock banner that explains the trade-off and offers "Encrypt the
  archive". Disk encryption (LUKS) stays; no "encrypt later without formatting" promise until a method is proven
  (ADR 0036; gocryptfs or the newer kernel feature may come later).
- **Secret folder** (planned, ADR 0037): always encrypted, own password, in both modes (twice inside an encrypted
  archive), never recoverable, only deletable.
- **Disk rule** (tests move to real computers): no operating system found: usable. Another operating system: erase only
  after warnings (names what is on it). Windows or macOS on the computer's own internal disk: refused in first setup;
  later only via Settings > Advanced (not built yet). ALP-OS itself and start media are never erased.
- **No TPM** (ADR 0038): an encrypted archive always asks for the ALP-OS Password; old TPM slots are removed at the
  next sign-in.
- Audit fixes done: Delete everything needs the single-use last-chance token by default (screen and web console send
  it at the final slide); the kiosk gallery origin refuses key, session, share-link and oauth routes; abuse limits count
  an IPv6 /64 as one client. Open: local API without a password (socket and presence token), per-route policy table,
  alpd sandbox, one password for everything (phones), identity keys of an open archive.
- Vocabulary: ALP-OS (system), ALP-Archive (photos), "ALP-OS Password" (test `tests/vocabulary.rs`).
- Two resets (plan in `resetplan.rs`): Reset ALP-OS Settings (yellow) and Delete everything (red). alpd checks the
  password in the same request; Delete everything also needs a single-use last-chance token (`reset/confirm`,
  switched on when the screen sends it).
- Accessibility: names for every top bar button, 40 px targets, better contrast, hold Enter or Space for two seconds
  as a keyboard way to confirm a slide.

Done in code: pure logic with tests (setup flow, resets, privacy line, overload, minimal lock screen, first screen,
settings privacy, update check, top bar layout), Home never shows a green figure it does not have, setup default
unlocked, disk policy in `alp-hw`.
Open: wire the pure modules into the screens, Home banner and the encrypt-later path, verb buttons, error texts with a
next step, token rewrite of `style.rs`, secret folder code, parity checklist, first-start VM test, security scan.
Gate list: `docs/qa/release-gates-0.2.89.md`.

## Photo service start speed (2026-12-14, branch M/photo-start-speed)

Laptop 0.2.89: phones got 502 for ~19 min on first boot. Now (ADR 0015 addendum 2026-12-14): the image unpack
starts when the index opens (`alp-immich-images.service`, before the archive exists), at full speed (no idle I/O
class), with a real percentage on the setup phone step and the gallery page; the 10-minute "stuck" clock waits
while it unpacks; Postgres/valkey are ready ~25 s sooner (startup health check); nginx answers 503 "starting"
instead of 502. Checked: cargo tests/clippy, shellcheck 0.11.0, nginx -t + 503 answer in Debian trixie. NOT run:
laptop timings (see the addendum). CI run 49393969576: unpack 40 s on the runner, started before the archive;
T-IMMICH-03 found a pod/loader race ("layer not known"), fixed (pod after the loader, one retry); T-IMMICH-01 now
waits for the phone password. T-PAIR-01 (QR vs identity) and T-SCREEN-01 (screen restart) also failed there:
not in this branch's files. Run 49442535435 (after the fix): the photo service starts in both; both tests then
stop on the family account: no phone password in the pairing answer (T-IMMICH-01), T-IMMICH-03 still signs in with
the ALP-OS Password. Pre-existing on the 0.2.89 line (run 48923960849, T-GAL-01 gu=0): needs its own fix.
## Maintenance terminal (2026-12-14, branch M/dev-terminal, ADR 0043)

Ctrl+Alt+Shift+T on the signed-in screen > ALP-OS Password > alpd starts `alp-admin-shell.service` (bash as `admin`
on tty3, sudo with the same password) and switches to tty3. Off without an ALP-OS Password. Ends on exit, screen lock,
"Lock after" without typing, 1 h. Event + journal + orange message + lasting record
`/var/lib/alp/live/admin-shell.log` (interim until the audit ledger, block 6, exists). Tests: alpd unit tests; T-TERM-01 extended (CI
run needed). VERIFY on the laptop: the shortcut reaches the screen under cage; typing keeps the session open.

## Remote access (T79, was T73 before the merge with the Files plan; 2026-12-01, branch claude/remote-access off claude/alp-0.2.87)

- Done: ADR 0033 (iroh tunnel inside the app; one name alparchive.local; tunnel door
  127.0.0.1:8414, always strict; UDP 8415 home network only). `tunnel/` workspace (alp-tunnel,
  test phone alp-tunnel-sim, deny.toml), pairing fields (tid/r, tunnel_id, signed tunnel block
  from alp-live-tls), alpd `POST tunnel` + watcher, Settings > Phones switch, unit, user, nginx,
  nftables, CI job `tunnel`. App side: Alparchive-mobile branch `remote-access` (Rust door +
  Kotlin wiring + cargo-ndk build).
- Checked: alp-screen builds (GTK container); tunnel tests (Mac); alp-live/alp-core tests 233 ok (x86_64 container);
  check-live-tls and check-network (Debian container); T-REMOTE-01 14/14 (tests/ci, image
  nginx + dev relay + alp-tunnel + test phones); app core-tests 48 ok (Gradle container);
  end to end on a Mac (phone door -> local iroh-relay -> alp-tunnel, home address dead: 30 MB
  byte for byte, revoke closes the open tunnel at once). Review round 1 fixed, round 2: merge
  (notes in ADR 0033 "Review round 2").
- Not yet: image build, VM test with the real firewall and unit (T-REMOTE-02), APK build
  (manual Android CI) and a real phone (needs owner DECISION 11, relay host).
- Base commits of 0.2.87 (eedf913, 980cd21: merges naming a claude branch) fail
  check-commit-messages.sh; not from this branch.
## Remote access fixes 2026-12-14 (branch M/remote-access-fixes, field report 0.2.89)

- Uploads away from home: tunnel door limit 16 -> 64 (503s), alp-tunnel closes its side to
  nginx when the phone's stream ends (aborted uploads held a slot 10 min). App branch
  M/remote-access-fixes: door opens streams without the lock and fails fast after a failed
  connect; base OkHttp timeouts 30 s; calls the §15 identity refresh at start and resume.
  Numbers in the PR text (harness kept outside the repo, in the session notes).
- One phone, one row (ADR 0033 §17): nginx tags the photo sign-in with the verified
  certificate serial; alpd links it; "paired" = pairing + sign-in; revoke signs it out.
- Setup phone step: remote access under Advanced; warning to pair again only when a listed
  phone has no tunnel id (§18); any relay change needs the password.
- Not yet: image build, VM tests (T-REMOTE-*, T-SCREEN-*, T-PAIR-01), a real phone. Open: QUIC
  congestion control (Cubic) is slow on lossy links; BBRv3 is experimental upstream (owner).
- Owner decision 2026-12-22 (app branch M/bbr-one-sign-in, on M/gallery-starting): one forced
  sign-in after the app update so each phone is one row. APKs build on the Mac
  (`scripts/build-apk-local.sh`).
- Owner decision 2026-12-23 (app branch M/upload-slow-link): back to Cubic, BBRv3 got stuck on a
  busy processor. The same branch fixes uploads on a slow uplink (ADR 0033, last update); next: a
  test on a real phone over mobile data. Home side of the audit fixes: M/audit-fixes.

## Local test VM, macOS and Windows (2026-12-22, branch M/vm-testing)

`tests/vm/run-vm.sh` works on macOS; `run-local.py` (macOS, Windows,
Linux) + `tests/lib/vmctl.py` drive the screen; scripted walk `tests/vm/t-local-screen.py`, on
Windows in `.github/workflows/windows-vm.yml`
(`docs/streams/local-vm.md`). Screen findings on 0.2.94: `docs/streams/f-ui-walk-0.2.94.md`
(not yet in TASKS.md). Open: scenarios that need Linux disk tools still run on CI only.
In 0.3 (branch claude/0.3-m-sync): the walk's points are for the 0.3 screens, and the findings'
state is in that file. Open: what held the pool at Start over is fixed in three places, not proven in a VM (`docs/streams/start-over-pool-hold.md`).

Add a hard disk in Settings (2026-12-22, ADR 0058, branch claude/0.3-add-backup-disk): an archive on one disk gets a second
one that keeps a full copy, in the background, over restarts and power cuts. Proven on real btrfs with files as disks; the
encrypted way and real disks are in `docs/qa/0.3-add-disk-tests.md`.

Live panel (2026-12-22, ADR 0061): everything that runs in the background is one list in alpd
(`alp_live::work`, `state.work`) and a small panel under Home. Wiring for main.rs: `docs/plans/0.3-live-panel-main.patch`; open
checks and the list of background work: `docs/plans/0.3-live-panel.md`; tests: `docs/qa/0.3-live-panel-tests.md`.

One disk keeps one copy (2026-12-22, ADR 0055, branch claude/0.3-one-copy): a new archive on one disk has the whole disk as room,
setup recommends a second disk, Backup Disk and the damage alert say what one disk means. Not run in a VM yet (`t-inst-04` expects it).

Secret folder (2026-12-22, ADR 0057, branch claude/0.3-secret-folder): an encrypted folder of its own in every archive, on the Files page,
in Settings and from the gallery's window. Unit tests run the real gocryptfs; T-SECRET-01 (CI, `only=fileman`)
makes, locks and opens it through the real alpd in its unit on btrfs, ext4, exFAT and NTFS. On a real computer (0.3.6) the page
turned round for ever. Reproduced: a disk busy with writing keeps `create` waiting for minutes, the screen gives up after three and
then only sees "creating". Now the request ends after 60 s, the work goes on, the page says why and ends (15 s, 10 min), and what is
new is synced together. Whether this was the cause on that computer is not proven.

## Setup flow fixes 2026-12-05 (branch claude/setup-flow-fixes, laptop report 0.2.88)

- The photos' disk list (`archive/candidates`) answers before the password is saved (it was
  "type your password first", so a plugged-in disk never showed). While the password is saved
  the screen shows "One moment, please" on the encrypt page instead of the empty password form,
  and a state read that has not caught up no longer changes the page or drops the answers
  (`model::setup::password_page`). No phone step or pairing code until the archive is open
  (alpd `pair.no_archive`; nginx and the photo service start only then): after "Later" setup
  waits on Home and comes back to the phone step once an archive is made. T-SCREEN-01 checks
  the list; VM run not done yet.

## State 2026-12-01 (0.2.87 branch, before the test build)

- Done: screen fixes, Home tiles + Health page, Photos/Terminal crash fixed (hidden session
  bus killed WebKit's D-Bus proxy; web windows now run in their own process), text screen says
  the system runs and offers "s" to bring the screen back, stable DHCP identity + alparchive.local
  (ADR 0031), older-Macs boot entry (ADR 0030), missing icons, new setup order on the stick,
  "No password" with open files. Last full VM run green at 22f09fc.
- Open: the install path of the new order (photos disks chosen after the restart, contract change;
  unfinished patches outside the repo), "Open your old archive" on the stick, UX Lead review, the
  0.2.87 test build. Shell CI job fails only on two old merge messages (cleared by a squash merge).
- Next: finish and review the install-order change, CI, UX gate, test build 0.2.87.

## 0.2.88 list (2026-12-05, after the owner's 0.2.87 test)

0.2.87 (run 46727665552, head 9b1b4e3) was a clear step up. The MacBookPro8,1 now starts.
In order of value:

P0 bugs (fix first, each with a test):
1. Clock "Sync now" kills the screen. Cause found: `TimeUi::say` (alp-screen pages.rs) holds
   `last.borrow()` through `if let` while `update` does `last.borrow_mut()` (RefCell panic, also
   in edition 2024). Fix: clone first, then call update; scan for the same pattern.
2. Disks page offers Eject (and Format) for the start stick itself. `DiskItem::can_eject` allows
   lock "stick"; alpd `external_disk` only checks "external". Block in both: never eject or format
   the disk the system started from or runs on (alpd check is the real guard; screen hides it).
3. Pairing shows no QR code; Photos button not found. The Photos button is hidden until Immich is
   ready and the family key exists, with no word why; pairing needs Immich's certificate. Likely one
   cause (Immich not ready on that run). Fix: Photos always visible, greyed with the reason ("The
   gallery is starting..."); QR page always shows the reason when no code. Ask owner for the report
   file to see why Immich was not ready.
4. Old Mac Wi-Fi not found: MacBookPro8,1 has a Broadcom BCM4331 (kernel b43 driver: 2.4 GHz
   only, slow). Its firmware is Broadcom's alone, with no redistribution licence (only cut locally
   from Broadcom's driver by firmware-b43-installer, contrib); broadcom-sta (wl) is non-free, taints
   the kernel and needs a rebuild per kernel. Research 2026-12-05: do not ship either in the public
   image. 0.2.88: say "This Wi-Fi chip is not supported yet. Use a cable." (T72); later maybe an
   opt-in download over a cable. VERIFY trixie CONFIG_B43/BCMA and the licence text before an ADR.
5. exFAT USB disk not listed: not reproduced; owner retests on another laptop. Add a VM case with an
   exFAT stick (T-DISK) to rule out our side.

P1 setup (screen flow approval first, replaces the 2026-12-03 v2 card):
6. The main password is the ALP-OS system password; every screen says so.
7. "Continue without a password" for everyone, after a confirm page with a slide.
8. Encryption is offered only after the archive disk is chosen, on its own page, with a slide.
   Encrypting asks the system password again and gives the 15 words (the only recovery path).
   Not encrypting: files stay plain and readable on another computer; the password only locks the
   system, settings and remote access. Encryption needs a password (no password = no encryption).
9. Going back never loses a choice ("System password already set" with a green check).
10. Time zone on its own page right after the network (system language joins it later).
11. Keep from v2: all choices before installing, one loading screen, words, restart, "All ready".

P1 screen:
12. Scale from 50%; Settings shows both resolution and scale (check the 0.2.87 page works).
13. One colour + icon per message type: light cyan recommendation, navy technical note, red error and
    deletion, yellow needs your approval, orange significant change. Legend in the notifications
    window, Clear, and a full activity log reachable from notifications and from Settings.
14. Recovery words "Replace": security review 2026-12-05 says keep it (removing it means a lost
    sheet can never be revoked) but log it, raise an orange message, slide to confirm, offer only for
    an encrypted archive. Waits for the owner's decision.

P2 carried over: universal start entry (T72), 2.4 GHz Wi-Fi, plain-HTTP LAN option (ADR + review),
"Open your old archive" on the stick, UX list (gallery top bar, stick disk list words, empty space),
local model commits 51a4425, 95bd703, 9133ee1 (Local LLM thread) to review and include.

## 0.2.87 list (2026-11-30, after the 0.2.86 test build)

0.2.86 (branch head edb6775, CI run 46378061994): all VM groups green
(the shell job fails only on two old merge commits), UX review approved,
parity list all pass. Next, in this order of value:
- Advanced setting (off by default): the photo app may connect over plain
  HTTP on the home network only, for people who back up only at home and do
  not use the ALPArchive app. Clear warning (anyone on the same network can
  see the password and photos); never reachable from outside the home
  network; ADR and security review before code.
- Install page: one question per page; disk lines in plain words.
- Network step: cable first, Wi-Fi behind "Use Wi-Fi instead".
- A confirm button instead of the slide on desktop pages.
- Home: status, a row of equal tiles, then the Photos button.
- One product name on screen: ALPArchive.
- Backup Disk actions (Check disk, Safely remove); Time page shows the clock.
- "Keep your files open?" as the only title on that confirm page.
- Live keep-running plain-folder VM case (T-INST-03); VERIFY items in ADR 0029.
- Welcome title says it is a check of this computer and the start of
  setup (e.g. "Welcome: checking this computer and starting setup").
- Settings > Display: resolution and scale chosen separately (like the
  usual desktop display settings), replacing the single text-size slider;
  the screen sometimes opens at too small a scale. alpd's auto scale
  should round down, not up (14" 1080p panels came out at 175%).
- Not before the beta: a tool to open the archive disk on Windows.
- Owner test of 0.2.86 (2026-11-30): 2.4 GHz Wi-Fi networks seem
  unreliable (investigate); Wi-Fi page feels buggy (the password vanishes
  after Enter, the page does not respond); install page: a Refresh for the
  disk list, and the archive's place on its own next page (later with
  RAID when the disks allow); resolution and scale also on the first page.
- Setup order (owner, 2026-11-30): where ALP-OS runs (system disk), then
  the ALP-OS password, then the archive disk, and only then whether to
  encrypt the archive.
- MacBookPro8,1 "ZSTD-compressed data is corrupt": the kernel stub puts the
  LoadFile2 initrd above 4 GB; an "older Macs" entry using the kernel's
  own initrd= path (docs/research/macbook-uki-initrd-corrupt.md).
- Setup order v2 (owner, 2026-12-03; replaces ADR 0032's "photos disks after
  the restart"; flow sent for approval, not built): every choice first
  (place, system disk, password, photos disks, encrypt or open), then one
  loading screen (install the system if chosen, then prepare the archive,
  still from the stick, so the password never crosses the restart), then
  the 15 words (encrypt only), restart, "All ready! Connect a phone?" with
  Skip. Home's phone card gets an X to hide it. Needs a new ADR.
- Universal start (owner, 2026-12-01; with T72, target 0.2.88): people never
  pick a special entry. The "older Macs" entry is a test aid only. Once the
  MacBook test shows which way works, one default entry works on every
  computer: the initrd= way for all if it passes the VM tests, the ASUS and
  the Mac, else the start menu picks the way by the computer's model
  (SMBIOS). Drivers load by themselves for the hardware found (udev, as in
  Ubuntu); T72 adds the missing ones to the start files. Safe graphics and
  "show start errors" move into a hidden advanced part of the menu.

## 0.2.8 (decided 2026-11-24, ADR 0028)

- Focus moves to the installed version: boot from USB, install to a local disk or keep running from the
  stick; disks with an OS greyed out (formatting them comes later); dup on one disk, RAID1 on two or more;
  native GTK 4 screen (gtk4-rs, cage, WebKitGTK view locked to the gallery), Chromium removed; built and
  tested for tens of TB. Live frozen at 0.2.7 (security fixes only). Remote access stays in 0.2.9.
- Done: pairing race fix (approved request reads pending 3 s while nginx reloads); mobile app retries after
  pairing and shows the real reason (mobile branch claude/project-thread-6e05pr; APK not built yet).
- Open field bugs (0.2.7 laptop tests): uploads stall; shutdown did not power off; old laptops (2013/2016)
  do not boot; Wi-Fi on TP-Link Smart Connect; old archive refused the ALP password; kiosk escapes (moot
  once Chromium leaves). Home screen "All good" text; gallery "Upload more photos" blocked by kiosk policy.
- Done since: installer disk list, plan and executor (`alp-installer`, mocks only; T-INST-01 written, not
  yet in CI); pool plan digest (`alp-hw`, SHA3-256, golden test); alpd `install/disks|plan|start` +
  `state.install`; native screen (`crates/alp-screen`): sign-in, home, settings, install pages (disk list
  with greyed reasons, confirm with warning and slide, progress). App: files over 80 MB one at a time.
- Owner's 0.2.7 test notes (2026-11-24), to carry into the 0.2.8 screens: (1) Wi-Fi wrong password takes a
  full minute; answer as soon as the router answers. (2) Backup USB disk (installed system only; Live keeps other formats): no NTFS option; default and only
  choice is format to exFAT; an empty ext4 disk may become an archive without formatting. (3) Recovery
  code check said "No new recovery code is waiting" right after generating; on return the flow restarted
  (bug in recovery/create -> check state). (4) Phone steps: say a restart of the phone is needed after
  installing the certificate. (5) Phone scan: the message blinks every 1-1.5 s; keep one steady
  "Looking for your phone..." with a spinner. (6) Home dashboard too crammed in the middle; spread the
  panels, uneven grid.
- 0.2.7 ALP-REPORT (2026-11-24): uploads stopped because the laptop suspended 18:06-21:15 (lid); fixed:
  logind/sleep.conf.d never sleep (T-LIVE-01 checks). Shutdown: alpd steps ok (immich 34 s); the report
  was cut during the stop, so what hung later is still unknown. Postgres/valkey health checks time out
  (slow stick I/O). Fixed too: Wi-Fi wrong password fast fail; recovery check window 30 min + clear
  "expired" answer (cause not in the log).
- Done since: notes (1), (3), (4), (5) fixed; (6) native home is an uneven grid of tiles (screenshot
  checked); (2) rule written (`installed_backup_disk`) and the backup-disk plan changed to exFAT, the
  backup job itself comes with the backup role. Image profiles `live` / `installed` build in CI;
  T-INST-01 passes in CI (2026-11-25): Windows disk greyed and unchanged, the target gets the contract
  layout, slot 1 filled by repart CopyBlocks=auto, systemd-boot + the running UKI on the new ESP.
  T-INST-01 part 2 passes (2026-11-25): the installed disk starts alone (stick out), root from slot 1,
  seed on its alp-state (alp-live-state now settles udev itself; alp-live-protect is masked there).
- First start of the installed system (plan `docs/plans/0.2.8-first-start.md`, 2026-11-25): layout gains
  `alp-index` (contract); the seed carries the whole pool plan (contract, reader in `alp_hw::firstboot`);
  `alp_storage::seed_check` + `alp_storage::pool` (LUKS2 per member, Btrfs dup/raid1, resumable, degraded
  = read-only); `alp_live::pool` (key in the index, @archive at the archive place, @immich at Immich's
  data folder); API `POST live/archive/create-pool`, state `pool`. T-INST-02 passes in CI (2026-11-25,
  run 45641929679): two data disks become RAID1, file written, reopens after restart with the TPM,
  read-only and readable with one data disk missing.
- 0.2.8 item: old laptops (2013/2016) do not start the stick. Cause unknown, not reproduced; likely
  candidates: firmware with legacy BIOS only or 32-bit UEFI (we ship 64-bit UEFI only), or the
  graphics driver hanging at start. Owner: one is a MacBook A1278 (13", 2009-2012, Apple 64-bit EFI,
  boot menu by holding Option; NVIDIA 9400M/320M or Intel HD 3000/4000); an ASUS laptop starts by EFI
  and stays on a blinking cursor (30+ min). No kernel text seen, so the kernel may never get control:
  suspects are the 241 MB start file (UKI) on old firmware, or the hand-over to the graphics driver.
  Step 1 done: `earlycon=efifb` shows the first kernel messages. Step 2 (2026-11-25): the initrd
  had every kernel module and all their firmware (mkosi's default without `KernelInitrdModules=`);
  now only disks, USB, SD/eMMC, keyboards, TPM (T-BUDGET-01: start file within 128 MiB); a "safe
  graphics" (nomodeset) entry in the same start file (UKI profile); the boot menu shows 3 s; the
  installer copies loader.conf to the installed ESP (before: no `editor no` there). Next: the owner
  tries the next build on both laptops and sends a photo of the screen.
- Home screen names a missing pool disk (2026-11-25): the pool record keeps each disk's name from
  the installer (by-id + size), `state.archive.missing_disks`, alert `archive.disk_missing`
  (ALP-STO-001); T-INST-02 part 4 checks it.
- Recovery code on the pool (2026-11-25, server side): `alp_storage::pool` add/remove/test of LUKS
  recovery slots 1 and 2 (key and secret only on stdin), `alp_live::pool` two-step with a state file
  in the index (`pending N` / `commit N`, finished after a restart); `recovery/create|commit|check`
  work on the installed system; T-INST-02 part 3 checks it. Not yet: opening the pool with the words
  after the system disk is lost (needs a "recover" flow on a fresh install).
- Native setup screens (2026-11-25, `crates/alp-screen/src/setup.rs`, step from `model::setup::step`):
  password -> archive progress (starts `archive/create-pool`, retry on failure) -> recovery code (password,
  15 words, three typed back) -> phone (pairing pages) -> Done (`setup/finish`); checked against a mock
  alpd under Xvfb. The screen now starts on the sign-in page (it used to show the install page first).
- Code review of installer + pool (2026-11-25, one round): fixed the blocker (confirm token: the
  disks erased are the ones the Confirm page showed, ALP-INST-401) and items 2, 3, 6-10 (probe errors
  never mean empty; LUKS header without key slot is formatted again; missing-disk alert follows the
  degraded mount; pool key made only at creation; recovery refuses both slots used; more initrd
  drivers; T-BOOT-01 checks the UKI profile and initrd drivers; installed CI group runs T-CORE).
  Open from the review: (4) a failed install leaves disks greyed (no retry path); (5) stick left in
  after install: root/state may come from the stick (same partition UUIDs) - needs LoaderDevicePartUUID
  or a "remove the stick" step; T-INST-01 does not check the dup pool.
- CI green 2026-11-25 on 246294d: base (run 45665874922) and installed (run 45671094955): T-BOOT-01
  (safe-graphics profile, initrd drivers), T-BUDGET-01 (UKI 56.7 MiB, was 241 MB), T-INST-01,
  T-INST-02 (recovery slots, ALP-STO-001 alert). Fixed on the way: blkid -p on an empty partition
  exits 0 with no TYPE (treated as empty, else the pool was never made).
- Stick left in after install (review item 5, 2026-11-25): the system disk is the one holding the
  ESP named by systemd-boot's LoaderDevicePartUUID (alp-hw inspect), so state, index and keys come from
  the disk that started even when udev reads the identical root from the stick; the home screen then
  says to remove the stick and restart (ALP-BOOT-002). T-INST-01 part 3 starts with the stick in.
- Failed install (review item 4): the ESP is labelled `alp-installing` until the last install step;
  such a disk (installer partitions only, nothing encrypted) is offered again with the strong confirm.
- CI green 2026-11-25 on 44c49dd (installed run 45704305606, base green on 7583abf): T-INST-01 part 3
  reproduced the root read from the stick; state still came from the installed disk.
- Design pass from the UI/UX thread waits on branch claude/project-thread-2tu0xs (fast-forwards here)
  for the owner's OK.
- 2026-11-25 late: owner approved the new look (merged); lock screen always shows temperature, disks,
  phone count (`system.temperature_c`); first setup step on the stick is the place (`setup.place`:
  choose / installed / done; before the password, nothing secret moves to the new disk); install also
  under Settings > Advanced (dev option). CI on a6f77d5: base + installed green; the shell job fails
  only on two merge commits from the design branch (default "Merge branch 'claude/…'" message):
  squash-merge the PR so main stays clean.
- Owner (2026-11-25): no interim laptop build; he tests the finished product on old and new laptops.
- 2026-11-26: reopen an old archive with the 15 recovery words after losing the system disk (owner:
  in 0.2.8; plan `docs/plans/0.2.8-reopen-archive.md`): installer `--reopen` (never erased), seed
  `reopen = true`, `state.pool = "reopen"`, `POST archive/reopen-pool` (job `archive.reopen`,
  ALP-STO-126, wrong words = `recovery.wrong`, nothing changed), slot 0 moved to the new pool key
  only after the words open a recovery slot; screens from the design thread. One review round:
  blocker (empty slot 0 after a cut) and 5 items fixed; follow-ups in the plan's Risks.
  T-INST-02 part 5 passes. Black native screen fixed (cage socket in /run/alp-kiosk; `%U` in a
  system unit is 0): T-SCREEN-01 passes with a real picture. Also merged: modern look, Settings in
  categories, lock screen with status in the middle and live network/disk graphs, SSD/HDD/USB
  disk kinds (installer `kind`/`long_term`), short advice with a "?" bubble.
- CI green 2026-11-26 (run 45723498838, 5749f66): base + installed; shell job only on the two old
  merge commits (squash-merge).
- 2026-11-26: clock security item done (ADR 0024 addendum: no certificate on a clock before the
  image's date; the CA is never replaced because the clock says it expires; host test
  `tests/ci/check-live-tls.sh`). AI search licence check: `docs/research/ai-photo-search-licences.md`
  (faces: InsightFace models need a paid licence, keep off; search: LAION OpenCLIP MIT, later).
- Later (TASKS T69, T70): user-chosen server name; lock / screen-off timeouts (5 min default).
- Next: PR with the owner's OK (squash); `/claude-security` scan before release; Immich admin
  password after a reopen (plan VERIFY).

## Alpha 0.2.7 (started 2026-11-15, same branch, on top of 0.2.61)

- Owner's choice: one version with (1) the gallery back on a new stick, (2) a new version without erasing
  the stick, (3) remote access through our own relay; plus a format test set (RAW of many makers, video
  codecs) for the second beta.
- (1) written: `crates/alp-live/src/immich_restore.rs`, ADR 0025, T-IMMICH-02. Uses Immich's own restore
  flow and `immich-admin reset-admin-password`. Only CI can prove it (needs the photo service in a VM).
- (1) green in CI. Format test set part 1 done (`docs/qa/formats.md`); camera RAW needs a session on the
  "ALP-OS" cloud environment (raw.pixls.us allowed there).
- (2) ADR 0026, `docs/plans/live-update.md`: layout (slots + `alp-boot`), sysupdate transfer files,
  `crates/alp-live/src/update.rs` (`alpctl live update bless|check|apply`), `tools/update-files.sh`,
  T-UPD-01/02 in the CI group "update" (builds a second image as version 9.9.90; green 2026-11-16),
  Public history (2026-11-16): 14 commits of 2026-11-10 (in main, live-alpha and both release tags) carry
  co-author and session lines; whether to rewrite the history is the owner's open decision.
  `tests/ci/check-commit-messages.sh` (CI job shell) refuses such lines in every commit since 2026-11-11.
  Security review 2026-11-16 (clock, gallery restore, updates): fixed in code: signing key in the
  environment `release` (main only), unknown-key test, restore retries and keeps its backup aside,
  bless waits for the lock, no switch-off while writing, version names. Open: owner's decision on
  restore from an archive that is not encrypted (ADR 0025); links on a plain archive (immich.rs
  ensure_dir/bind follow them); clock set far ahead by the network (certificate dated in the future).
  alpd feature `update` (`state.update`, `update/check`, `update/apply`), Settings > About > Updates, release
  job step "Update files (signed)" (rolling release tag `updates`; skipped until the Actions secret
  `UPDATE_SIGNING_KEY` and `image/keys/update-signing.asc` exist: the owner needs steps for that). Still to
  do: restart button after an update, T-UPD-04 (power cut; T-UPD-03 rollback and T-UPD-05 bad signature
  pass in t-upd-02.sh, with the restart of an unhealthy counted start), bump
  `image/extra/usr/lib/alp/release` to 0.2.7 at release (the release job checks it).
- (3) trial step 1 done: `docs/plans/remote-access.md`, `spikes/iroh-tunnel` (in git history up to 0.3.6; iroh 1.4.1 + own iroh-relay on
  one machine: direct, relay-only, refusal of an unapproved phone). Product design there (own unprivileged
  `alp-tunnel`, never inside alpd). Step 2 needs the owner's phone and a relay server on the internet
  (owner decision), and the app repository.
- Next: the owner's update key and relay decision; T-UPD-04; security check of ADR 0024/0025/0026.

## Alpha 0.2.61 (2026-11-15, branch claude/project-thread-o9ostf off live-alpha)

- On the branch, no PR yet (needs the owner's OK): the phone's own certificate dated back; name lookup
  (systemd-resolved) so the clock is set from the network; the hardware clock is never written
  (`/etc/adjtime` LOCAL); `clock/sync`, `clock/base`, `prefs.lock_hide` (ADR 0024,
  `docs/plans/live-alpha-api.md`); the time zone window; lock screen options; the gallery stays during a
  video backup; Time & Language; gallery link cleanup; field-log fixes. Notes: `docs/ALPHA-0.2.61.md`.
- Open: security review of ADR 0024 and of the 0.2.6 gallery / T62 / T63 before the beta; hardware test by
  the owner; T67 (Wi-Fi rules file at early start).
- Next after 0.2.61: remote access through our own relay, then backup between homes.

## Live UI 0.2.5 owner feedback (2026-11-08, branch claude/project-thread-ptxu5r off stream-a/live-alpha)

- T53-T59 and the one-QR phone step, UI side: `docs/plans/live-ui-0.2.5-feedback.md`. New server calls are
  behind the features `prefs`, `display_modes`, `status_levels` and `disks` (Storage Engineer). T-UI-SMOKE passes.
- Next: security review of the patch, design review of the screenshots, then a PR with the owner's OK.

## Live UI 0.2.5 stage F, Files and Disks (2026-11-04, branch claude/project-thread-ptxu5r off stream-a/integrate-0.2.5)

- Files: a read-only browser of external disks (feature `media_files`). Disks: every disk is listed, and the
  refused ones show their reason; format uses the estimate's texts and shows the time left. Plan:
  `docs/plans/live-ui-0.2.5-stage-f.md`. T-UI-SMOKE passes.
- Terminal: only a plan so far (`docs/plans/live-terminal.md`); it waits for the Security Expert's OK.
- Server work for the Lead: `media/open|list|file|eject` and `media_files` (the shapes are in the plan).

## Live UI 0.2.4, console screens (2026-11-03, branch claude/project-thread-ptxu5r)

- UX spec stages A-E, UI side (plan: `docs/plans/live-ui-0.2.4.md`): system
  bar and full-screen layout, error manager behind (i), setup progress kept by
  alpd, recovery code intro / Replace (password, warning, slide, 3 words),
  strict-off and password-change warnings, settings in nine categories with
  the new wording, Immich only in the phone step and Credits, Photos full
  screen, Import picker, reset job polling, quick/secure format (T52).
  New server capabilities are gated by `features` in state, so the UI runs on
  today's alpd. `just check-ui` / CI job `ui` (T-UI-SMOKE over the mock) pass.
  Not pushed: needs the owner's OK and the Security Expert's review. Open: the
  Lead's server side (features list in the plan).

## Alpha 0.2.3 (2026-10-29)

- T31 About, T32 OS-like Back, T33 connected devices, T34 page on 443,
  T35 protection levels (ADR 0016: unprotected file pipe, levels 1, 2, 4
  done; level 3 password-bound reopening still open). Two reviews, fixes
  in. T-UI-02 passes (tpm, password, plain). `out/ALP-OS-Live-alpha-0.2.3.raw`,
  notes `docs/ALPHA-0.2.3.md`. Local commits only. Next: level 3 reopening,
  Strong-protection shortcut (owner's blocker), T36, build-tools lock.

## Alpha 0.2.2 (2026-10-28)

- T28 alpd answers before the hardware check, battery and Wi-Fi reads (all
  in the background); T29 boot log on ALP-REPORT every minute; T30 VM test
  T-UI-02 (passes, TPM and password). QA review: 4 must-fix found and fixed.
  `out/ALP-OS-Live-alpha-0.2.2.raw`, notes `docs/ALPHA-0.2.2.md`. Local
  commits only (not pushed). Open: build-tools lock vs host systemd 259.9;
  owner's laptop test and boot logs.

## Alpha 0.2 (2026-10-25)

- Storage v2 (ADR 0014, gocryptfs folder, disk checks, repair, prepare),
  recovery words bound to new archives, Immich in the image (ADR 0015;
  images unpacked by the immich user on first start because mkosi 26 builds
  without root). QA review fixed 9 bugs. `just check` passes; one image
  build: `out/ALP-OS-Live-alpha-0.2.raw`. Nothing run on hardware or VM:
  `docs/ALPHA-0.2.md` lists what is untested. Next: owner's hardware test
  (T01), T-IMMICH-01 on CI, T04 gallery.

## T02 passwords and codes (2026-10-24)

- 15-word recovery code (`alp_live::recovery`), 8-word chain code with
  SHA-256 checksum and rate-limited joins, serious encryption (TPM slot of
  the index removed, flag inside the index). ADR 0013. Unit tests only (no
  VM run). Open: storage v2 must implement `recovery::bind/open`; until
  then `recovery/create` answers `recovery.not_ready` and T-LIVE-02's
  recovery part SKIPs.

## State (2026-10-18)

- Branch `stream-a/live-hwtest` (local, not pushed; owner approves push/PR):
  ALP-OS Live hardware-test image. `alp_hw::inspect`, `alpctl live report`
  / `protect-disks`, report partition `ALP-REPORT`, ADR 0007, owner guide
  `docs/LIVE_HWTEST.md`. T-LIVE-01, T-BOOT-01/03, T-BUDGET-01 pass
  (system image 382 MiB, idle memory 239 MiB). Waiting for real-laptop
  reports. `just repro-check` not rerun yet.
- First real laptop (ASUS VivoBook K3402ZA) passed; no wired port, Wi-Fi
  firmware missing. Report now names network chips without a working
  driver. Owner: Live may write files to the computer's disks, never delete
  or format (decisions.md 2026-10-18).
- Live step 1, network: DHCP on wired ports, timesyncd, nftables default
  drop, screen shows cable state and address (`alpctl live screen`).
  `docs/streams/g-network.md`; firewall needs code-reviewer before merge.
  Next: encrypted archive as one container file in an `ALPArchive` folder
  on an existing partition (refuse hibernated/Fast Startup Windows and
  BitLocker), fallback on the stick; then Immich and phone backup.
- Wi-Fi (ADR 0008): iwd + non-free firmware, network chooser on the Live
  screen (Enter). Image file 1.13 GiB, system image 728 MiB. Joining a real
  network is tested by the owner on hardware.
- Owner Live decisions (ADR 0009): 4 GB image limit, writes but never
  deletes/formats, key file on the stick, seed only for the sync chain.
  Root EROFS zstd-compressed (system image 531 MiB).
- Encrypted archive (`alpctl live archive`, `archive.rs`): partition
  chooser on the screen (type a), `ALPArchive/archive.alp` = fixed-size
  file, LUKS2 + Btrfs dup, key on the stick's `alp-state` partition, opens
  at start-up; one partition writable, the rest of that disk read-only.
  T-LIVE-02 passes (create, reopen after restart, other partition intact).
  Needs code-reviewer approval before merge (encryption, storage). NTFS
  (ntfs3) and the Fast Startup check are verified only by unit test so far.
  Next: Immich (docs/plans/live-immich.md), then the graphical UI.

## State (2026-10-17)

- `main`: block 1 core (reproducible, verified EROFS image; VM tests
  T-BOOT-01/03, T-BUDGET-01; CI builds and boots it), shared contracts
  (ADR 0004), owner decisions (ADR 0005), two images (ADR 0006), spec v0.5
  (split copy in `docs/spec/`), stream rules and machine locks.
- No open owner decisions except a low-priority spec wording fix
  (`docs/DECISIONS-NEEDED.md` item 9).

## Plan (owner, 2026-10-17: usage is the bottleneck)

1. **Now: stream A only**, first deliverable = ALP-OS Live hardware-test
   USB image (notes: `docs/streams/a-image.md`). Tell the owner as soon as
   it is ready.
2. Then streams B and C, one or two at a time; then D, E, F, G.
3. Fresh session after each finished task.

## Open problems

- Dev VM is short of memory (~1 GB free with desktop apps open): a VM test
  right after an image build can time out; rerun once the load settles.

- Builds are identical on one machine, not yet between the dev VM and CI
  (pinned tools tree; ADR 0003).
