<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0062 — No secret in a log

- **Status:** Proposed 2026-12-22 (owner: a password must never appear in a log; blocks 0.3)
- **Changes:** ADR 0043 (what the maintenance terminal and sudo record), ADR 0047 (where
  the limited user's containers log), `docs/plans/live-terminal.md` rule 4 (T4)
- **Spec reference:** block 8 (local console); CLAUDE.md, "Never log secrets"

## Context

A secret here is a password, the recovery words, a key, a session or a pairing token. A log is
anything written for later: the journal, the kernel's audit log, the boot log and the other files
on the ALP-REPORT drive of the USB stick, the files in `/var/lib/alp`, and the terminal's log page.

These ways led from one to the other. Each was run with a made-up password and found in the log:

| Way | Reaches | Since |
| --- | --- | --- |
| A terminal window logged each whole line that was typed: `curl -u name:password`, and in the plain Terminal also a password typed at the prompt | journal, the terminal's log page | plain Terminal 0.2.5; maintenance terminal after 0.2.7 |
| `sudo` logged the whole command line, and a refused one as an alert | journal, kernel audit log; an alert also goes to `boot-log.txt` on the stick | 0.2.5 |
| PAM logs from inside `sudo` and `login`, and journald stores the sender's whole command line with each line (`_CMDLINE`). What is typed at `login:` is an argument of `login` until it wipes it | journal, only in its full formats | 0.2.5 |
| A shell started inside a terminal, and the login on Ctrl+Alt+F2, kept `.bash_history` | a file in the home folder: in memory for `admin`, on the archive for the limited user | 0.2.5; limited user after 0.2.7 |
| nginx's error log wrote the request with its query, where a phone's session key can stand, while the photo service was not up yet. Its access log kept any path somebody typed | journal, `boot-log.txt` on the stick | 0.2.5 |

The system bus writes the first 50 letters of a sender's command line when it refuses a message:
`iwctl --passphrase ...` typed without sudo. By reading only: `podman run -e PASSWORD=...` in the limited user's Terminal (podman tells the journal
of each step). ALP-OS's own programs were clean: no secret in an argument, the environment, an event
or an error.

## Decision

**Closed where the line is written, not filtered afterwards.** A filter has to know every shape a
secret can take. A writer that never had the secret cannot leak it.

1. **Terminals** log nothing that is typed and keep no history, also in a shell started from them. The
   name of the program alone was tried and dropped: the first word of a passphrase can be one (`more`,
   `make`). alpd still records each opening and end.
2. **sudo** writes no log and sends no mail (`!syslog`, `!mailerpath`). What PAM says from inside it
   does not reach the journal: `LogLevelMax=emerg` on the maintenance terminal's unit, no journal socket
   and no `btmp` for the login on tty2. `sudo -i` and `su` stay in the unit too (no `pam_systemd`).
   The system bus logs only errors (`dbus.service.d`). Wrong passwords are still counted (`faillock --user admin`).
3. **The kernel's audit log is off** (`Audit=no`): it has no reader here, and sudo sends its command
   line there as well.
4. **nginx**: its own troubles are logged; what goes wrong with a request is not (that line has the
   query). The access log writes only the parts of a path and the methods that stand in a fixed list,
   `(other)` for the rest, and the upstream's status, which says what the error log used to.
5. **No memory dumps**: `core_pattern` leads nowhere, and the screen has `LimitCORE=0`.
6. **What another program says** goes through `alp_crypto::hide` with what it got on its input. No
   program whose words are logged repeats it today; an update could. It knows the secret as text and
   as bytes, its single words, hex, web and escaped forms; not a word cut off after a few letters.
7. **A panic** logs its place, and its message only when that is a fixed text (`quiet_panics`): alpd,
   alpctl, the installer, faces, the tunnel. The screen needs one line in its `main.rs`
   (`docs/plans/0.3-no-secrets-main.patch`).
8. **Types that carry secrets** have no derived `Debug`: `Zeroizing` prints nothing by itself, and
   requests and answers print only their size.
9. **The limited user**: podman keeps its events and its containers' output on the archive, and
   nothing under the user's manager writes to the journal.
10. **The boot log on the stick** has no descriptions of units and no list of the login's processes:
   a command handed to systemd (`systemd-run`) has its whole line there.
11. **"Save log" to a USB disk** writes only known sentences and codes, never free text. That is the
   right design for a file that leaves the computer; no filter is added to it.

## What keeps it so

- `tests/ci/check-no-secret-prints.py`: no print, argument, environment or derived `Debug` with a
  secret in the sources. What builds a line for a program's input stands in `no-secret-prints.allow`.
  It goes by names: a secret under another name passes.
- `tests/ci/t-nolog-01.sh`: the image's terminals, nginx, and sudo with a real journald, all fields.
- `tests/ci/t-nolog-02.sh`: the real alpd in four states, every route that takes a secret, right and
  wrong; then every log, answer, argument and file is searched for the secret, also as base64, hex,
  bytes and in an address. Not covered: steps after a program that has to succeed first, such as
  making new recovery words.
- `tests/vm/t-term-01.sh` on a whole system.

## Consequences

- Finding a fault has less to go on: nothing says what was run in a terminal, and systemd's own lines
  about the maintenance terminal's unit are gone too: alpd logs what fails when it asked for the start, a start by hand fails silently. Secrecy comes first.
- A disk mounted in the login on tty2 is mounted for that login only.
- The limited user's own services leave no lines in the journal; `podman logs` works.
- journald still keeps the arguments of every other program that logs, in memory until the next start
  and in none of the text files. ALP-OS passes no secret as one.
- **Not solved by this:** what a program the person runs writes into its own files, and a command
  line somebody hands to systemd (`sudo systemd-run ...`, `run0`), which systemd logs as the unit's
  description: in the journal, in memory until the next start, not on the stick.

## Logs of older versions (open, the owner decides)

- **On the computer:** nothing to do. The journal is in memory; the start into the new version is the
  end of the old one.
- **On the stick:** `boot-log.txt`, `boot-log-previous.txt` and `boot-log-2.txt` to `-4.txt` can hold
  a refused `sudo` line or a phone's session key. The new version writes a new one at each start, so
  the last old one is gone after five starts. `diag-*.txt` files stay until somebody deletes them.
- **In the limited user's folder on the archive:** `.bash_history`, from test builds after 0.2.7 only.
- **Proposed:** after the update, one important message on the screen says what the old logs can hold,
  with a button that deletes them (the `.bash_history` too), and advises a new password for somebody who typed one in a terminal.
  Nothing is deleted without that press. Not built.
