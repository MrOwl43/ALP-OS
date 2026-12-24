<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0047 — Both terminals in a window on the screen; the Settings terminal as a limited user

- **Status:** Accepted 2026-12-18 (owner decisions of 2026-12-17 after testing 0.2.92; the four
  open points decided by the owner on 2026-12-18: "use your recommendations", see Decision 3)
- **Date:** 2026-12-17, decisions 2026-12-18
- **Branch:** `M/b4-terminal`, decisions `M/term-decisions`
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
org.freedesktop.login1.Seat SwitchTo u 2` answers "Access denied". (cage 0.2.0's source,
`seat.c` `handle_keybinding`: with `-s` it takes every Ctrl+Alt+F<n> for its own switch and
never passes it on, whether the switch works or not; Decision 3, point 4.)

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
- **The pty cannot change hands (review S1).** The screen keeps its own hold on `/dev/pts/N`
  until alpd has answered, even when the window is closed while the start is on its way: as
  long as one end is open, the kernel gives number N to no other program. Each terminal unit
  also checks again, as its first step after the ticket and right before the shell
  (`alp-pty-check`, as root): the other end of `/dev/pts/N` (the `/dev/ptmx` side, which sees
  the output and types the input) must be held only by `alp-kiosk`. It checks the holder, not
  the owner of `/dev/pts/N`, because systemd makes the unit's user the owner for every step
  of the unit. A pty another user made, even one handed to `alp-kiosk` afterwards, is
  refused. Passing the file descriptor itself was not chosen: `systemctl start` cannot take
  one, and it would mean pty code in alpd.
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
- **Home on the archive.** `/var/home/alp-user` is the user's own file system, kept in the
  file `alp-user.img` in the pool subvolume `@apps` (`docs/contracts/disk-layout.md`:
  "`@apps` (application databases)"); its top is owned by 58415, mode 0700. alpd creates
  `@apps` and the file when the pool opens, mounts it, and unmounts it before the pool closes.
  Its size is the user's limit (Decision 3, point 3). It lives and dies with the archive:
  copied with it, encrypted when the archive is, gone with "Delete everything".
- **The Terminal opens only with an open archive.** No home bound (no archive disk, archive
  locked, a mirror opened read-only, or an archive that is not an ALP-OS pool): alpd answers
  `409 user_shell.no_archive` and the screen says why; nothing opens.
- **No route to root.**
  - no sudoers entry, no polkit (not installed), no group with rights;
  - root has no password, so `su` cannot succeed; in addition `su`, `sudo` and every other
    set-user-ID, set-group-ID or file-capability program except `newuidmap`/`newgidmap` are
    hidden in the user's shell and in its user manager (`InaccessiblePaths=`). The list
    comes from the image's own packages (review B2: every package of the Live and installed
    manifests downloaded from the pinned snapshot, its files' modes and its install scripts'
    `chmod`/`setcap`/`dpkg-statoverride` read; the result is in
    `docs/security/terminal.md`). The two helpers stay because rootless podman needs them to
    map the subordinate ids above; they only ever write the ranges `/etc/subuid` allows. The
    VM test, run as the user in both the shell and the manager, lists every set-ID file on
    every file system that honours set-ID bits and every file capability under `/usr`,
    `/etc` and `/opt`, and fails on anything but those two;
  - no capabilities (`CapabilityBoundingSet=` empty would also stop newuidmap, so it is not
    set; the user simply has none as a normal user).
- **Read-only system.** `/usr` is the verified read-only image. `/etc` and the rest of `/var`
  are root's: the user cannot write them by file permissions, and in its units
  `ProtectSystem=strict` makes every path read-only except its home and its runtime folder
  `/run/user/58415`. Both units (the shell and the manager) also get a private `/tmp` and
  `/var/tmp` (`PrivateTmp=`), a private IPC namespace (System V and POSIX message queues,
  `PrivateIPC=`), their own 64 MB `/dev/shm` and no `/dev/mqueue` (review S5): nothing the
  user puts in shared memory outlives the session or pins the system's memory, and what it
  uses counts against its memory ceiling. The archive's photos (`/var/lib/alp-pool`), the stick's
  state, the index, Immich's data and image store, `/run/alp` and admin's home are hidden.
- **Network.** Outgoing: like `alp-term`, it may open no new connection to this computer's
  own services (nftables, output chain, by uid 58415 and its subordinate ids), with two
  exceptions: the local DNS stub (127.0.0.53:53, needed to pull images) and loopback ports
  20000–29999, where its own containers can listen (no system service uses that range; the
  VM tests check no other program listens there). Incoming: 20000–20099 (TCP and UDP) are
  open to the home network (Decision 3, point 2); the rest of the range is loopback only.
  Listening (review B1): a firewall rule by
  uid cannot stop a program from *taking* a port, and two ports the system relies on are
  free at times: Immich's 127.0.0.1:2283 while the photo service is down (nginx would then
  pass the phones' traffic, also through remote access, to whatever listens there: a fake
  server that answers "backed up" would make "free up space" delete photos), and the UDP
  ports the home network reaches (5353 mDNS with address reuse, 8415 remote access when it
  is off). Both units therefore have `SocketBindDeny=` for tcp 2283, tcp 8410–8414, udp 5353
  and udp 8415: systemd refuses `bind()` on them for every process of the unit and of the
  user's manager (cgroup BPF, inherited by every child cgroup, so also by pasta, which
  publishes containers' ports, and by the containers themselves). Ports below 1024 need root
  anyway. Not chosen: "deny everything but 20000–29999", because systemd applies the rule in
  every network namespace, so a container could then not listen on its usual port (80, 8080)
  even inside its own network. With these rules the home network reaches nothing of the user
  but its own 20000–20099 (the input chain also opens 80/443 to nginx, 5353 and 8415, and
  DHCP).
- **Containers (rootless podman), storage per user.** Today `/etc/containers/storage.conf`
  sets one global `rootless_storage_path = "/var/lib/alp-store"` for Immich, which every
  rootless user would share. That file is **not** changed here (another change is fixing the
  photo store). Instead the user gets its own `~/.config/containers/storage.conf` (podman uses
  a user's own file instead of the global one): store in `~/.local/share/containers/storage`
  on the archive, run root in `/run/user/58415/containers`, native overlay. `alp-user-prepare`
  writes that file when it is missing. It runs **as the user**, as the first step of its
  user manager and of each Terminal session, inside those units' sandbox and time limits
  (review S3: never by alpd or as root), and writes each file in full next to its place and
  links it in only when the name is free, so it never follows a link or waits on a pipe the
  user put there. Follow-up: the global setting should
  become Immich-only (Immich's own `~/.config/containers/storage.conf`) so the global file
  goes back to podman's default.
- **Services that keep running.** The user's systemd manager (`user@58415.service`) runs while
  the archive is open: alpd starts it after binding the home, and it does not start without
  the home (`ConditionPathIsMountPoint=`). Containers started with `podman run -d` or as
  Quadlet units in `~/.config/containers/systemd` live under that manager, not under the
  terminal: closing the Terminal or locking the screen **does not** stop them. They stop when
  the archive closes (the manager is stopped before the home is unbound) and at shutdown;
  after a restart they come back when the archive opens, if the user enabled them.
- **Closing the archive never fails because of the user (review S4).** Binding, unbinding and
  a Terminal start take one lock (a file lock in `/run/alp`, since the archive closes in
  `alpctl` while alpd starts the Terminal), so a start cannot bring the manager back while
  the archive closes. The closing stops the sessions and the manager, kills every process
  still running as uid 58415 or one of its container ids, unbinds the home (retried; as a
  last resort detached) and logs each step; it never returns an error of its own. No linger file
  (it would start the manager before the archive is there).
- **The Terminal session itself** ends like today's: on Close, `exit`, the screen lock, an
  alpd restart and after one hour; the password is asked every time; start and end go to the
  journal under `alp-user-shell`. Commands typed are not logged (it is the user's own space;
  the security does not rest on a log).

## Accepted risks and notes

- **sudo for admin "on local terminals"** (`access-sudo.conf`: `+:admin:LOCAL`): in pam_access
  `LOCAL` means any terminal that is not a network login, so any local tty or pty. admin
  can only be on tty2's login and in alpd's window, so this is the same set today; a future
  way for admin to get a local pty would also get sudo (still with the password).
- **Other programs' command lines are visible** to the user (`/proc/PID/cmdline` of every
  process, as for any Linux user). Rule kept for all of ALP-OS: never put a secret in a
  command's arguments (environment, a file or a pipe instead).
- **The system D-Bus is reachable** from the user's shell and manager (needed by systemd's
  user manager and podman). What it allows a normal user is small: avahi lets it publish
  names on the home network (mDNS), logind lets it take an inhibitor lock (delay suspend or
  shutdown for a few seconds). No polkit, so nothing that needs an "administrator" answer.
- **User namespaces** are allowed for this user (rootless podman needs them), so the kernel's
  user-namespace code is reachable by it: accepted attack surface, the same as any desktop
  Linux with rootless containers; kernel updates come with the image.

## Out of scope (not in this change)

- Reaching the user's services from the phones away from home (remote access carries only
  the photo service) or from the internet.
- Seeing or changing the photos from the Terminal.
- The Chromium kiosk's web Terminal (frozen Live line): unchanged, and so is its cage `-s`.

## Decision 3: the four open points (owner, 2026-12-18: "use your recommendations")

1. **Folder archives** (running from the stick with a USB photo disk): **no Terminal there.**
   An exFAT, NTFS or ext4 photo folder has no room for a Linux home with containers. The
   Terminal stays closed and says why in one line: it keeps the user's files on an archive
   disk prepared by ALP-OS, so it works after installing ALP-OS or with a disk ALP-OS erased
   for the archive, not with a photo folder on another disk (`user_shell.no_archive`).
2. **Services on the home network: TCP and UDP 20000–20099, home network only.** Two input
   rules (`ALP_USER_LAN_PORTS`): from the private ranges `$LAN4`/`$LAN6` only (like 443), to
   this computer's own addresses only (`fib daddr type local`, no broadcast), new
   connections. Not from the internet; not through remote access (alp-tunnel may open only the
   tunnel door on this computer, output chain, so nothing behind 8414/8415 reaches the user).
   20100–29999 stays loopback only. The user may bind the whole range already (no
   `SocketBindDeny=` covers it), so its own programs and the ports pasta publishes for its
   containers (`podman run -p 20000:80`) answer. A system service on 20000–20099 would also
   be reachable: none is there, and the VM tests check that only the user's programs listen
   on 20000–29999. Settings and the shell's greeting say: "Services you run here can use
   ports 20000-20099 on your home network." Checked by `check-network.sh` (the reviewed rule
   list), `check-terminal.sh` and T-TERM-01 (a network namespace behind a veth pair, so the
   input chain decides as for a real device: 192.168.77.2 reaches TCP and UDP 20000 and
   pasta's 20002; 20100, and 20000 from 100.64.77.2, do not).
3. **Size limit: a hard limit of 10 % of the pool, fixed when the home is made.** The home is
   an ext4 file system in a sparse file `@apps/alp-user.img` (root's, 0600), made with `mkfs.ext4 -m 0 -E
   root_owner=58415:58415,lazy_itable_init=1,lazy_journal_init=1` and mounted with
   `loop,nosuid,nodev,noatime,discard,errors=remount-ro`. It takes from the pool only what the
   user stores (sparse; `discard` gives freed blocks back). At the limit the user's writes fail
   with "No space left on device" and nothing else is affected; the photos keep the rest of
   the pool. `@apps` is not snapshotted (no snapshots yet; spec block 4 plans them for the
   user data, `@archive`). The size is never changed later
   (a later "make it bigger" would be a new decision). Settings shows "Your space: X of Y
   used" from `user_shell.space` in alpd's state. T-SCREEN-02 fills the home and checks that
   the write fails with ENOSPC while the pool still has room and the photos still write.
   - **Not chosen: btrfs simple quotas (squota).** The pinned kernel (6.12.111) and
     btrfs-progs (6.14) support them (kernel 6.7+, `btrfs quota enable --simple`; btrfs-progs
     6.14 `Documentation/ch-quota-intro.rst`, `btrfs-man5.rst` "simple_quota (since: 6.7)").
     But enabling them sets an incompatible feature (`simple_quota`) on the **whole archive
     pool**: a rescue system or another Linux older than 6.7 could no longer mount the
     photos. They account every write of the pool, photos included; data written before
     they are enabled is not accounted (existing pools); and the btrfs status page lists them
     as a "specific use case". The owner asked for no pool-wide feature that touches the
     photos, so the limit lives in a file instead.
   - **Migration:** a home folder `@apps/alp-user` from a test build of this ADR (no real user
     data yet) is removed when the pool opens and replaced by the file. Only that one path is
     touched; `@archive`, `@immich` and every other subvolume are not.
   - **Changed 2026-12-23:** the file was `chattr +C` (nodatacow) at first. Such a file has no
     checksums, so after one disk of a mirror dropped out a repair cannot tell its old blocks
     from the new ones (ADR 0067). New homes are copy-on-write; one made by a test build keeps
     `+C` until the next "Start over" that erases the archive.
   - **Accepted:** if the pool itself runs full before the home does,
     the home's writes fail with I/O errors and `errors=remount-ro` makes it read-only until
     the archive opens again; the photos are already stopped by the full pool then, and the
     health check warns well before.
4. **Ctrl+Alt+F2 (maintenance login on tty2): kept as the way in when the screen is broken,
   and fixed.** cage runs without `-s` (`alp-screen.service`), so it passes Ctrl+Alt+F<n> to
   the screen instead of swallowing it. alp-screen catches Ctrl+Alt+F2 (key name
   `XF86Switch_VT_2` or `F2`, or the F2 key's place) on any page, signed in or not, and asks
   alpd (`POST live/console/tty2`); alpd, as root, asks logind (`Seat.SwitchTo 2`, as it
   did for tty3 before). No polkit, no seatd. The route needs no sign-in: it only shows the
   login, which still asks admin's password (`access.conf`: admin on tty2 only). Ctrl+Alt+F1
   on tty2 comes back (the kernel's own key on a text console). When the screen program is
   gone altogether, the text screen (`alp-live-screen`) holds tty1 and the kernel handles
   Ctrl+Alt+F2 itself. Not chosen: a polkit rule for `alp-kiosk` (polkit is not in the image
   and would be a new privileged daemon), seatd (another seat manager beside logind), or the
   screen switching through its own tty (needs an ioctl, and the code forbids `unsafe`).
   T-SCREEN-02 types Ctrl+Alt+F2 on the VM's keyboard: tty2 comes to the front with its
   login prompt, and Ctrl+Alt+F1 returns to the same screen process.

## Consequences

- One new library in the installed image (VTE 0.80.1 from the pinned snapshot) and one crate
  (`vte4` =0.10.0). The terminal widget is GNOME's, as in GNOME Terminal and Console.
- The maintenance terminal no longer takes the screen; going back to it is the shortcut.
- Settings > Terminal changes from "cannot change anything" to "your own space on the archive,
  with containers"; it still cannot change the system or become root.
- Tests: unit tests for the pty number, the pty check, the panel position and the leftover
  processes; a config check (`tests/ci/check-terminal.sh`) for the user, the units (bind
  rules, private `/tmp`/IPC/`/dev/shm`, hidden programs, the pty re-check), sudo and the
  firewall; T-TERM-01 runs both shells on a real pty made by a test helper and runs the
  limited-user probe in the session and in the user's manager (no sudo or su route, set-ID
  and capability list, `/etc` and `/usr` not writable, the home writable, bind and firewall
  rules, podman's ids, pasta); T-SCREEN-02 closes a real pool with the user's things running
  and a Terminal start racing it. VM tests need a CI run (vm_groups `ui` and `installed`).
- Decision 3: the Terminal's home is a file system of its own (10 % of the pool); 20000–20099
  are reachable from the home network; Ctrl+Alt+F2 works from the screen again. T-TERM-01
  checks the home-network ports, T-SCREEN-02 the size limit and Ctrl+Alt+F2/F1.
