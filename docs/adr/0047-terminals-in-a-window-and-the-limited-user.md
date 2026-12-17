<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0047 — Both terminals in a window on the screen; the Settings terminal as a limited user

- **Status:** Proposed 2026-12-17 (owner decisions of the same day after testing 0.2.92; the open
  points at the end need the owner)
- **Date:** 2026-12-17
- **Branch:** `M/b4-terminal`
- **Changes:** ADR 0043 (the maintenance terminal moves from tty3 into a window) and
  `docs/plans/live-terminal.md` (on the native screen, Settings > Advanced > Terminal becomes a
  shell of its own user with a home on the archive). The frozen Live line (Chromium kiosk) keeps
  ttyd and `alp-term` unchanged.

## Context

Owner's report on 0.2.92:

1. "Hidden terminal should appear in a window and not take over the screen. Shortcut works,
   back to GUI works but F3 fails, so no way to go back to an open terminal."
2. "Terminal option in settings should be a native terminal window logged in as a limited
   superuser with read-only access to system directories and no option to su to root. Users
   should be able to install and configure more services, but not tamper with the system."

**Why Ctrl+Alt+F3 failed** (from the code; no log line shows it): from the text console the
kernel itself handles Ctrl+Alt+F1, so going back to the screen works. On the screen, cage
handles Ctrl+Alt+F3 and asks logind to switch (`Seat.SwitchTo`, through libseat's logind
backend: seatd is not installed). logind lets a non-root caller switch only after asking
polkit (`org.freedesktop.login1.chvt`; Debian builds systemd with polkit), and the image has no
polkit, so logind refuses the screen user `alp-kiosk`. alpd's own switch to tty3 worked because
alpd is root, and root skips the polkit question. The same refusal most likely also blocks
Ctrl+Alt+F2 (the maintenance login) from the screen. VERIFY on CI or the laptop:
`runuser -u alp-kiosk -- busctl call org.freedesktop.login1 /org/freedesktop/login1/seat/seat0
org.freedesktop.login1.Seat SwitchTo u 2` answers "Access denied".

## Decision 1: both terminals are a window inside the screen

- **Look.** A terminal panel floats over the screen (alp-screen draws it in its own window, on
  a `GtkOverlay`): a title bar to drag it with, a Hide button and a Close button. cage shows
  each program full screen and cannot move windows, so the panel lives inside the screen's
  window; that is also what lets it be moved. Terminal widget: VTE (GNOME's terminal widget,
  `libvte-2.91-gtk4-0` 0.80.1 in the pinned trixie snapshot; Rust bindings `vte4` =0.10.0,
  built on gtk4 0.11, the version already used). No new protocol and no terminal code of our own.
- **Shortcut.** Ctrl+Alt+Shift+T as before (ADR 0043). When the maintenance terminal is open
  (or hidden), the shortcut shows it and puts it in front; when none is open, it asks the
  ALP-OS Password and opens one.
- **How the shell reaches the window (no fd passing, no pty code in alpd).** The screen makes
  the pseudo-terminal with VTE (`vte_pty_new_sync`), reads its number N from
  `/proc/self/fdinfo` (`tty-index`), keeps `/dev/pts/N` open itself until alpd answers, and
  sends `{password, pts: N}`. alpd checks the password, then that `/dev/pts/N` is a pty
  (character device, Unix98 slave major 136–143) owned by the screen's user `alp-kiosk`, and
  starts the template unit `alp-admin-shell@N.service` (or `alp-user-shell@N.service`) with
  `TTYPath=/dev/pts/%i`, `Type=exec` (active only once the shell runs on the pty). Only digits
  reach the unit name. systemd starts the shell exactly as it started it on tty3 (same user,
  same fixed bashrc, same one-time ticket, same journal lines). Closing the panel, the lock, an
  alpd restart or `exit` end it as before (ADR 0043); the shell's exit closes the panel.
- **Gone:** the switch to tty3, the switch back, the "tty3 in front" logic. sudo's account
  check gets its own file (`/etc/security/access-sudo.conf`: admin on local terminals, which
  is where admin can be at all: tty2's login and alpd's unit) instead of `+:admin:tty3`; the
  login rule (`access.conf`: admin on tty2 only) is unchanged.
- **Trust.** Whoever controls the screen process could already do everything the signed-in
  screen does; it now also holds the terminal's other end. The pty slave belongs to
  `alp-kiosk`, so another `alp-kiosk` process could open it. Accepted: every `alp-kiosk`
  process is part of the screen (the web windows run in WebKit's bubblewrap sandbox without
  `/dev/pts`). sudo still asks the ALP-OS Password.

## Decision 2: Settings > Terminal is the limited user `alp-user`

- **The user.** `alp-user`, uid and gid **58415** (fixed: the firewall names it by number;
  58413 is `alp-term`, 58414 `alp-tunnel`), shell `/bin/bash`, no password (sysusers' locked
  `!*`), **no supplementary groups** (not in sudo, wheel, adm, systemd-journal, disk,
  alp-kiosk). Subordinate ids for its containers: `alp-user:200000:65536` in `/etc/subuid` and
  `/etc/subgid` (outside Immich's 50001–55096).
- **Home on the archive.** `/var/home/alp-user` is a bind of the folder `alp-user` in the
  pool subvolume `@apps` (`docs/contracts/disk-layout.md`: "`@apps` (application databases)"),
  owned by 58415, mode 0700. alpd creates `@apps` and the folder when the pool opens, binds
  it, and unbinds it before the pool closes. It lives and dies with the archive: copied with
  it, encrypted when the archive is, gone with "Delete everything".
- **The Terminal opens only with an open archive.** No home bound (no archive disk, archive
  locked, a mirror opened read-only, or an archive that is not an ALP-OS pool): alpd answers
  `409 user_shell.no_archive` and the screen says why; nothing opens.
- **No route to root.**
  - no sudoers entry, no polkit (not installed), no group with rights;
  - root has no password, so `su` cannot succeed; in addition `su`, `sudo` and every other
    set-user-ID program except `newuidmap`/`newgidmap` are hidden in the user's shell and in
    its user manager (`InaccessiblePaths=`). The two helpers stay because rootless podman
    needs them to map the subordinate ids above; they only ever write the ranges
    `/etc/subuid` allows. A check run as the user (VM test) lists every set-user-ID or
    set-group-ID file it can still execute and fails on anything but those two;
  - no capabilities (`CapabilityBoundingSet=` empty would also stop newuidmap, so it is not
    set; the user simply has none as a normal user).
- **Read-only system.** `/usr` is the verified read-only image. `/etc` and the rest of `/var`
  are root's: the user cannot write them by file permissions, and in its units
  `ProtectSystem=strict` makes every path read-only except its home, `/tmp` (private) and its
  runtime folder `/run/user/58415`. The archive's photos (`/var/lib/alp-pool`), the stick's
  state, the index, Immich's data and image store, `/run/alp` and admin's home are hidden.
- **Network.** Like `alp-term`, it may open no new connection to this computer's own services
  (nftables, output chain, by uid 58415 and its subordinate ids), with two exceptions: the
  local DNS stub (127.0.0.53:53, needed to pull images) and loopback ports 20000–29999, where
  its own containers can listen (no system service uses that range). From the home network
  nothing of it can be reached (the input chain is unchanged); see the open points.
- **Containers (rootless podman), storage per user.** Today `/etc/containers/storage.conf`
  sets one global `rootless_storage_path = "/var/lib/alp-store"` for Immich, which every
  rootless user would share. That file is **not** changed here (another change is fixing the
  photo store). Instead the user gets its own `~/.config/containers/storage.conf` (podman uses
  a user's own file instead of the global one): store in `~/.local/share/containers/storage`
  on the archive, run root in `/run/user/58415/containers`, native overlay. `alp-user-prepare`,
  run **as the user** before its shell and before its user manager, writes that file when it
  is missing (never as root inside the user's home). Follow-up: the global setting should
  become Immich-only (Immich's own `~/.config/containers/storage.conf`) so the global file
  goes back to podman's default.
- **Services that keep running.** The user's systemd manager (`user@58415.service`) runs while
  the archive is open: alpd starts it after binding the home, and it does not start without
  the home (`ConditionPathIsMountPoint=`). Containers started with `podman run -d` or as
  Quadlet units in `~/.config/containers/systemd` live under that manager, not under the
  terminal: closing the Terminal or locking the screen **does not** stop them. They stop when
  the archive closes (alpd stops the manager before unbinding the home) and at shutdown; after
  a restart they come back when the archive opens, if the user enabled them. No linger file
  (it would start the manager before the archive is there).
- **The Terminal session itself** ends like today's: on Close, `exit`, the screen lock, an
  alpd restart and after one hour; the password is asked every time; start and end go to the
  journal under `alp-user-shell`. Commands typed are not logged (it is the user's own space;
  the security does not rest on a log).

## Out of scope (not in this change)

- Reaching the user's services from the home network or the phones (the firewall stays
  closed; see the open points).
- Seeing or changing the photos from the Terminal.
- A size limit for the user's folder (it can fill the archive disk; Immich would then stop
  taking new photos).
- Archives that are a folder on an exFAT, NTFS or ext4 disk (ALP-OS Live's "USB photo disk"
  when running from the stick): no Unix owners or no overlay there, so no home; the Terminal
  says why and does not open.
- The maintenance login on tty2 from the screen (Ctrl+Alt+F2 is refused the same way as F3).
- The Chromium kiosk's web Terminal (frozen Live line): unchanged.

## Open points for the owner

1. **Folder archives** (running from the stick with a USB photo disk): no Terminal there
   (above), or a home in a file on that disk (a growing disk image with Linux inside, encrypted
   when the archive is). Recommendation: no Terminal there for now.
2. **Services on the home network:** keep them local (now), or open a fixed port range
   (for example 20000–20099) to the home network only, the same way 443 is open today.
   Recommendation: the fixed range, home network only, as the next step.
3. **Size limit** for the user's folder. Recommendation: none for now, a warning when the
   archive disk is 90 % full (the health check already watches free space).
4. **Ctrl+Alt+F2** (maintenance login on tty2): keep it as a fallback (needs polkit with one
   rule, or a small change) or drop it now that the maintenance terminal is a window.
   Recommendation: keep tty2 for the case where the screen itself is broken; fix the switch
   in a separate change.

## Consequences

- One new library in the installed image (VTE 0.80.1 from the pinned snapshot) and one crate
  (`vte4` =0.10.0). The terminal widget is GNOME's, as in GNOME Terminal and Console.
- The maintenance terminal no longer takes the screen; going back to it is the shortcut.
- Settings > Terminal changes from "cannot change anything" to "your own space on the archive,
  with containers"; it still cannot change the system or become root.
- Tests: unit tests for the pty number, the pty check and the panel position; a config check
  (`tests/ci/check-terminal.sh`) for the user, the units, sudo and the firewall; T-TERM-01
  runs both shells on a real pty made by a test helper and runs the limited-user probe
  (no sudo or su route, `/etc` and `/usr` not writable, the home writable, set-ID list).
  VM tests need a CI run.
