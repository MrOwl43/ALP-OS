<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0043 — Maintenance terminal behind a key shortcut and the ALP-OS Password

- **Status:** Proposed 2026-12-14 (owner request after testing 0.2.89; owner
  decision: in every build, only after the ALP-OS Password, off without one)
- **Changed by:** ADR 0047 (2026-12-17): the session runs in a window over the
  screen on the screen's pty (`alp-admin-shell@N.service`), not on tty3; no
  console switch any more (Ctrl+Alt+F3 from the screen never worked: logind
  refuses the switch without polkit). The rest below still holds.
- **Changed by:** ADR 0062 (2026-12-22): nothing typed is logged, sudo writes no log, and what PAM
  says in this session is not kept. Where the text below says otherwise, that is how it was.
- **Date:** 2026-12-14
- **Spec reference:** block 8 (local console); docs/security/admin-account.md;
  docs/plans/live-terminal.md (the unprivileged Terminal, unchanged)

## Context

For troubleshooting on the computer itself the owner wants a hidden way to
open a real terminal with administrator (sudo) rights: a four-key shortcut,
in every build, usable only after the ALP-OS Password is typed, and off when
no ALP-OS Password was ever set.

What exists:

- Settings > Advanced > Terminal: ttyd as the unprivileged `alp-term`, in a
  tight sandbox, cut off from local services by the firewall. It must stay
  as it is (it is the safe door for curious users).
- The maintenance login `admin` on tty2 (Ctrl+Alt+F2, `cage -s`):
  `pam_pwdfile` against `/var/lib/alp/live/admin.pwd`, which alpd writes from
  the ALP-OS Password; `sudo` for `admin` asks the same password;
  `pam_faillock` (5 tries, 5 minutes). Nobody knows the user name `admin`,
  and nothing records that the door was used.

## Options considered

1. **Shortcut only switches to tty2.** No new privileged code, but the
   person must know and type the user name, alpd never sees the opening
   (no activity record, no orange message), and the session does not end
   with the screen lock.
2. **A root (or admin) ttyd on loopback, shown in the screen's terminal
   window.** Reuses the Terminal window, but puts a privileged shell behind
   a TCP port that every local process can reach (only a secret path in
   the way), and sudo's `pam_access` would have to accept pseudo-terminals.
3. **A terminal widget inside alp-screen (VTE) fed by alpd over the socket
   (passed pty).** Best looks, but a new library, file-descriptor passing
   and pty code in alpd: the most new code on a root path.
4. **alpd starts an `admin` shell on its own text console (tty3) and
   switches the screen to it** — chosen.

## Decision

- **Shortcut:** Ctrl+Alt+Shift+T on the screen (alp-screen, a capture-phase
  key controller on the main window), only while the screen is signed in.
  It collides with nothing: cage's only keys are Ctrl+Alt+F1…F12 (`-s`),
  GTK 4 and libadwaita bind no Ctrl+Alt+Shift+T, and the Linux text console
  binds none. With no ALP-OS Password the screen says so and offers to set
  one; nothing else happens.
- **Password:** the usual password dialog (it signs in again, with the
  shared wait after wrong tries), then `POST live/admin-shell/start
  {password}`. alpd refuses before anything else when there is no ALP-OS
  Password (setup, or protection level "none": `409
  admin_shell.no_password`), then checks the password in the same counter
  and back-off as sign-in (a wrong one is `403`, then `429`).
- **The session:** alpd starts `alp-admin-shell.service`: bash as `admin`
  on tty3 (`TTYPath=`; no `PAMName=`: only root can start the unit, and
  `pam_systemd` would move the shell out of the unit's cgroup, so stopping
  the unit would not end it, as seen with the screen in T-SCREEN-02), fixed
  settings
  (`/usr/lib/alp/alp-admin.bashrc`: no history file, every command line to
  the journal under `alp-admin-shell`). Then alpd asks logind to switch the
  screen to tty3 (`busctl … Seat SwitchTo 3`: no new package, no unsafe
  code). Root rights come from `sudo`, which asks the ALP-OS Password again
  (the existing `pam_pwdfile` + `pam_faillock` stack); `access.conf` gains
  `+:admin:tty3` for that. No getty ever runs on tty3 (`NAutoVTs=0`), so the
  line opens no new login. Before each start alpd writes the admin password
  file again from the password it just checked, so sudo matches the current
  ALP-OS Password even when the file was missing or older.
- **Only alpd's starts run** (review B1): alpd writes a one-time ticket
  (`/run/alp/admin-shell.ok`, root, 0600) just before `systemctl start`;
  the unit's first step deletes it and fails without it. A restart passed
  on by `PartOf=alpd.service`, or a plain `systemctl start`, therefore never
  gives a shell. At its own start alpd ends a leftover session and brings
  tty1 back before it serves anything.
- **It ends** when: the person types `exit`; the screen locks (Lock button,
  the photo frame, or the console's own "Lock after" running out); nothing
  was typed on tty3 for the "Lock after" time (alpd reads tty3's access
  time, which the kernel moves on input, in 8-second steps); one hour has
  passed (`RuntimeMaxSec=3600`); alpd stops or restarts (`PartOf=`, the
  ticket, and the cleanup at alpd's start). These limits apply even while
  a command still runs (only typing counts as use): the banner says not to
  start long repairs or copies here (review S1). The stop sends SIGHUP
  (bash ignores SIGTERM), so a normal end leaves no failed unit. Typing on tty3 counts as use of the
  console, so the screen does not lock under a working session, and the
  screen's photo frame waits while the session runs. When it ends alpd
  switches back to the screen (tty1) if tty3 is still in front. `TMOUT=1800`
  in bash is a last stop that needs no alpd.
- **Record:** every start and end is an alpd event (`admin_shell started` /
  `stopped`, an `ALP-EVENT` line in alpd's journal) and a journal line under
  `alp-admin-shell`; sudo logs every root command. Command lines go to the
  journal, except a line whose first word is no command (most often a
  password typed at the prompt by mistake, review S2) and a line that
  starts with a space. The screen adds an orange
  "important change" message (`admin_shell.open`, ADR 0035) that stays until
  the signed-in owner closes it.
- **Lasting record, interim step** (owner decision 2026-12-15): every
  opening and closing is also one line in `/var/lib/alp/live/admin-shell.log`
  on the stick's state partition (root, 0600, appended and synced; never
  truncated by alpd): UTC time, `opened` or `closed`, and a fixed reason
  (`ALP-OS Password checked`, `screen locked`, `no typing`, `exit or the
  one-hour limit`, `stopped from the screen`, `did not start`, `left by an
  earlier alpd`, `ended with alpd`). Never anything typed, never the
  password. No opening without its line: if the line cannot be written,
  the terminal does not open. It stands in for the audit ledger, which
  does not exist yet (spec block 6: `alp_crypto::ledger::append` and the
  node identity of block 5 are still `todo!()`, so alpd must not call
  them). `LedgerEvent::AdminShellOpened` and `AdminShellClosed { reason }`
  are added now; when block 6 is built, alpd writes them there and this
  file is read into the ledger once (or kept as its history).
- One session at a time (`409 admin_shell.running`; Ctrl+Alt+F3 goes back
  to it). In every image: the unit, the shell files and the PAM lines live
  in the shared `units/` and `extra/` trees. The frozen Live kiosk has no
  shortcut (its Chromium page is frozen), but the route and unit are there.

## Evidence

- cage 0.2.0 key handling: only VT switching with `-s` (image notes in
  `alp-screen.service`, ADR 0028). VERIFY on the laptop that the shortcut
  reaches GTK (cage passes every other key to the client).
- Kernel `tty_update_time()` (drivers/tty/tty_io.c, 6.x) updates the
  device's access time on every read, rounded to 8 seconds (the reason `w`
  shows IDLE). VERIFY on real hardware: typing keeps the session open past
  "Lock after". Without it the session ends early (fails safe).
- logind `org.freedesktop.login1.Seat.SwitchTo(u)` (systemd 257, D-Bus API
  docs) switches seat0's VT; root may call it.
- T-TERM-01 (CI VM) checks: 409 before any password; the ticket; the VT
  switch; bash as admin on tty3; sudo on tty3 with keys pushed in as root
  (TIOCSTI), which also proves the access-time rule (typing keeps the
  session open past a 60-second "Lock after"); the lock, idle and `exit`
  ends; tty1 back; tty3 clear; an alpd restart ends it for good. Needs a CI
  run.

## Consequences

- A root-capable door that is only as strong as the ALP-OS Password and
  the person at the keyboard. Acceptable: the same password already opens
  tty2's admin login and sudo, and whoever is at the signed-in screen can
  already delete everything.
- The unprivileged Terminal is untouched.
- **Spec note** (review S7): spec block 8, "Local console" rule 2, says
  physical access is not full access and that unlock tries are written to
  the ledger. This door gives full access to whoever knows the ALP-OS
  Password at the keyboard (owner decision, 2026-12-14). The owner chose
  (2026-12-15) to record each opening and closing lastingly: in the file
  above now, in the ledger once block 6 exists. The file is not signed or
  chained: root can change it, which the signed ledger will fix.
- Not decided here: whether "Reset ALP-OS Settings" or "Delete
  everything" keep this file (today it lives with the other files in
  `/var/lib/alp/live`).
- Inside the session `admin` reads the whole journal (groups `adm`,
  `systemd-journal`) without sudo, and sudo stays open for 5 minutes after
  the password (`timestamp_timeout=5`), also when the person went back to
  the signed-in screen.
- The screen does not yet show alpd's own event log (ADR 0035 gap): the
  orange message is added by the screen that opened the session; the
  journal keeps alpd's record. Showing alpd events on the screen is a
  separate task.
