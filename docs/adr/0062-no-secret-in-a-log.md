<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0062 — No secret in a log

- **Status:** Proposed 2026-12-22 (owner: a password must never appear in a log; blocks 0.3)
- **Changes:** ADR 0043 (what the maintenance terminal and sudo record), `docs/plans/live-terminal.md` rule 4 (T4)
- **Spec reference:** block 8 (local console); CLAUDE.md, "Never log secrets"

## Context

A secret here is a password, the recovery words, a key, a session or a pairing token. A log is
anything written for later: the journal, the kernel's audit log, the boot log and the other files
on the ALP-REPORT drive of the USB stick, the files in `/var/lib/alp`, and the terminal's log page.

Three ways led from one to the other. Each was run with a made-up password and found in the log:

| Way | Reaches | Since |
| --- | --- | --- |
| A terminal window logged each whole line that was typed: `curl -u name:password`, and in the plain Terminal also a password typed at the prompt | journal, the terminal's log page | plain Terminal 0.2.5; maintenance terminal after 0.2.7 |
| `sudo` logged the whole command line, and a refused one as an alert | journal, kernel audit log; an alert also goes to `boot-log.txt` on the stick | 0.2.5 |
| nginx's error log wrote the request with its query, where a phone's session key can stand, while the photo service was not up yet. Its access log kept any path somebody typed | journal, `boot-log.txt` on the stick | 0.2.5 |

ALP-OS's own programs were clean: no secret in an argument, the environment, an event or an error.

## Decision

**Closed where the line is written, not filtered afterwards.** A filter has to know every shape a
secret can take. A writer that never had the secret cannot leak it.

1. **Terminals** log the name of the program that ran, and for `sudo` the program after it. Never
   anything else of the line, and nothing when the first word is no program. The limited user's
   shell keeps no history file.
2. **sudo** writes no log and sends no mail (`!syslog`, `!mailerpath`). PAM still logs wrong
   passwords, and alpd each opening of the maintenance terminal.
3. **The kernel's audit log is off** (`Audit=no`): it has no reader here, and sudo sends its command
   line there as well.
4. **nginx**: the error log keeps only `emerg`; the access log names the path only for addresses
   that are ALP-OS's own, `(other)` for the rest, and gains the upstream's status, which says what
   the error log used to.
5. **No memory dumps**: `core_pattern` leads nowhere, and the screen has `LimitCORE=0`.
6. **What another program says** goes through `alp_crypto::hide::hide` with what it got on its
   input. None repeats it today; an update could.
7. **A panic** logs its place, and its message only when that is a fixed text (`quiet_panics`).
8. **Types that carry secrets** have no derived `Debug`: `Zeroizing` prints nothing by itself, and
   requests and answers print only their size.
9. **"Save log" to a USB disk** writes only known sentences and codes, never free text. That is the
   right design for a file that leaves the computer; no filter is added to it.

## What keeps it so

- `tests/ci/check-no-secret-prints.py`: no print, argument, environment or derived `Debug` with a
  secret in the sources. What builds a line for a program's input stands in `no-secret-prints.allow`.
- `tests/ci/t-nolog-01.sh`: the image's own terminals, nginx and sudo, asked with made-up secrets.
- `tests/ci/t-nolog-02.sh`: the real alpd in four states, every route that takes a secret, right and
  wrong; then every log, answer, argument and file is searched for the secret, also as base64, hex
  and in an address.
- `tests/vm/t-term-01.sh` on a whole system.

## Consequences

- Finding a fault has less to go on: the record of a terminal session says `program: apt`, not what
  was installed. The owner put secrecy first.
- alpd's own activity record and the opening and closing of the maintenance terminal stay as they were.
- journald still keeps with each line the arguments of the program that wrote it. That is in memory,
  gone at the next start, and in none of the text files. A secret typed as an argument of a program
  that itself logs can be there until then.
- **Not solved by this:** what a program the person runs writes into its own files.

## Logs of older versions (open, the owner decides)

- **On the computer:** nothing to do. The journal is in memory; the start into the new version is the
  end of the old one.
- **On the stick:** `boot-log.txt`, `boot-log-previous.txt` and `boot-log-2.txt` to `-4.txt` can hold
  a refused `sudo` line or a phone's session key. The new version writes a new one at each start, so
  the last old one is gone after five starts. `diag-*.txt` files stay until somebody deletes them.
- **In the limited user's folder:** `.bash_history`, in test builds after 0.2.7 only.
- **Proposed:** after the update, one important message on the screen says what the old logs can hold,
  with a button that deletes them, and advises a new password for somebody who typed one in a terminal.
  Nothing is deleted without that press. Not built.
