<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0053 — The archive opens by itself after a planned restart (one-time unlock)

- **Status:** Accepted 2026-12-21 (owner: "E now, D in the future"). Amends ADR 0038; changes spec block 5
  "Unattended unlock" for this version (see the end).
- **Date:** 2026-12-21

## Context

ADR 0038 made an encrypted archive ask for the ALP-OS Password at every start: with Secure Boot off (every test
build), a key sealed in the TPM would open for any system booted on that computer. The cost: a server that restarts
stays locked until someone types the password, so a routine weekly restart takes it offline. The owner chose option
E: when ALP-OS itself restarts on purpose, the archive opens by itself once; an unexpected power cut or crash still
asks for the password (like BitLocker's "suspend protection for one restart"). Option D (a TPM seal tied to a signed
ALP-OS boot) comes later with image signing. The owner also asked for a scheduled restart, which E makes useful.

Only the **index** needs unlocking. It is the LUKS2 partition on the stick or the system disk (ADR 0011) and holds the
archive's keys: the pool key (`keys/pool.key`) opens every member of a one- or two-disk pool, and Live's folder
archive key is there too. So E adds nothing to the data disks; a two-disk pool opens with its own key as today.

## Decision

Two LUKS2 key slots of the index, reserved by number, both made only with cryptsetup (no own cryptography):

- **Slot 30, the restart slot (permanent).** A random 256-bit key (`UnlockKey`, `/dev/urandom`) kept **inside the
  index** (`keys/restart.key`, 0600). Made once, after the ALP-OS Password was typed and opened the index (sign-in,
  setup, unlock), with that password as the proof (`luksAddKey`, both secrets on stdin). It never leaves the index;
  it only authorises the one-time slot, so restarts keep working after a start that nobody typed a password for.
- **Slot 31, the one-time slot.** Made at the very end of a planned restart, after the photo service, the archive
  and the index were closed: a fresh random 256-bit key, authorised by slot 30's key. Its key goes into a **ticket**
  on the plain state partition (`/var/lib/alp/live/restart-unlock`, 0600, root), with the index's LUKS UUID, the
  boot id and the time. Then `sync` and the restart.
- Both are random keys, so their slots use PBKDF2 with cryptsetup's minimum of 1000 iterations (spec block 5:
  "keyfile-based slots need no expensive KDF"; systemd-cryptenroll does the same for its TPM2 and FIDO2 keys). The
  password slot keeps argon2id and the recovery words are not touched.

**Where the one-time secret lives, and why.** A file on the system disk or stick was chosen over a TPM-sealed blob:
it works on every computer (many have no TPM; ADR 0038 removed TPM use), on the stick and installed, and needs no
TPM policy that a later update could break. The trade-off: while the ticket exists, anyone who takes the disk or
stick can open the archive with it. That window is from the moment before the restart until alpd starts again
(normally one to three minutes), and never longer than the time limit unless the computer stays off.

**Used once, then gone.** At the next start, before the screen asks for the password, alpd:

1. reads the ticket and, before it tries anything, rewrites it without the key (atomic rename, synced), so the key
   is gone from the file even if the start is cut off now;
2. checks the LUKS UUID (the same index) and the time: at most 10 minutes since the restart began (2 minutes of
   clock slack backwards); outside that, the key is not used;
3. opens the index with slot 31 only (`--key-slot=31 --disable-external-tokens`, key on stdin);
4. removes slot 31 (`luksKillSlot`, never the last slot) whether the open worked or not, then the ticket.

A power cut anywhere in these steps leaves at most a keyless ticket, which the next start cleans up (slot 31 is
removed, then the ticket). If the open fails, the screen asks for the password as before.

**Review fixes (2026-12-22).** A ticket that cannot be read, or cannot be rewritten without its key, is removed
together with slot 31 (never the last slot), so a key left in old flash blocks is worthless at once. A ticket is
never armed without a boot id or the index's UUID. In the same boot, a ticket dated more than the clock slack in the
future (the clock moved back) counts as out of time, and no wait is ever longer than the 10-minute limit. Start over
says "kept" only when every member of the pool is connected and has a confirmed recovery slot.

**If the planned restart never happens.** alpd removes slot 31 and the ticket 10 minutes after arming if it is
still running then; an alpd that restarts in the same boot (same boot id) does the same at that deadline. A ticket
whose boot id is the current one is never used.

**Power cut between arming and restarting.** Arming is the last step before the restart, so this window is a few
seconds. A start within 10 minutes still opens by itself (the person had asked for a restart); later, it asks for
the password and cleans up.

**When it is not armed** (the restart still happens; the screen then asks for the password): the index is not
open or not encrypted, slot 30 is not made yet (an archive that has not had its password typed since this version),
"Encrypt later" is running or was cut off, serious encryption was chosen (ADR 0013), the restart follows an install
from the stick (the next start is another disk), or the restart follows Start over (an explicit "do not arm" from
the reset path, not left to the erased index). Turning the computer off never arms it.

**Who may ask for it** (crypto review 2026-12-22). `power/off` needs no sign-in, so anyone at the screen can restart.
Only a request from a signed-in console session, or from root on this computer, arms the unlock; any other restart
still happens and asks for the password afterwards. Root is the scheduled timer's `alpctl`: alpd writes a random
token to `/run/alp/root.token` (0600, root, new at every alpd start) and `alpctl` sends it back in an `X-Alp-Root`
header (compared in constant time). Reading the socket peer's credentials (SO_PEERCRED) would prove the same, but
needs `unsafe` code (forbidden in this workspace) or a Rust API that is not stable yet.

**Opening with the one-time key and a password at the same time.** The start-up opening holds the same lock as a
password opening, and a password opening waits for it (seconds). A password opening never answers yes without
checking the password: when the index is already open or mapped, the password is still tested
(`cryptsetup open --test-passphrase`). If the one-time key opened the index but it did not mount, the mapping is
closed again (the password opens it as usual).

**Slot 30 kept in step with its key.** After the password opened the index, slot 30 is checked before the kept key
is ever replaced. If it opens with the kept key, nothing changes. If it holds another key (the kept key was lost or
damaged), it is removed first, with the password as the proof, then a new key is stored and slot 30 is made with it.
Turning serious encryption on removes slot 30 (password as proof), the kept key and any armed ticket. cryptsetup's
answers are read by exit code (2: no key available), never by its English messages.

**Never weakens the other slots, never logs secrets.** Slots 30 and 31 are separate slots; the password and the
recovery words keep their own. Slot 31 is only killed when the ticket says it is ours (written before the slot) and
the UUID matches; slot 30 is only made when it is free. Slots 30 and 31 are reserved for this: a slot 31 that no
ticket claims (a ticket lost or damaged) would block every later restart, so it is removed after the next password
sign-in. Keys go to cryptsetup on stdin, never in argv, the
environment or a log; buffers are wiped on drop. Start over's `cryptsetup erase` destroys both slots with the rest.

**What the person sees.** The restart page says "Restarting now… Your archive will open by itself after this
restart." when it is armed, and "Restarting now… Type your ALP-OS Password after the restart to open your archive."
when not. The lock screen after a power cut is unchanged.

**Scheduled restart.** Settings > Advanced > "Scheduled restart": off (default), every day, every week (weekday),
every month (day 1 to 28, so it happens every month), or once (a date), at a time of day in the screen's time zone.
alpd keeps it in the console preferences and makes a transient systemd timer (`systemd-run --on-calendar`, unit
`alp-scheduled-reboot`, made again at every alpd start, so the image needs no unit). The timer runs
`alpctl live power scheduled`, which asks alpd for a restart through the same path as the Restart button (so it
opens by itself). alpd skips it, and says why in the log, while setup is not finished, an archive or disk job runs
(create, format, encrypt, check, Start over), an install, or an update runs, or a restart or shutdown is already
under way. A missed time (the computer was off) is not caught up.

**Only a restart that is due (2026-12-23, field: a restart loop on 0.2.95).** A computer with an empty or old
hardware clock starts at the image's date (ADR 0024). systemd computes the timer's next time from that date; when
the network then moves the clock forward, it recalculates from the timer's start time (systemd v257 `timer.c`,
`timer_time_change` and `timer_enter_waiting`), gets a time in the past and fires at once. The computer restarted
about every 45 s. The timer firing is therefore only a question to alpd, which restarts only when all of these hold,
and otherwise logs one line saying why not (`reboot_schedule::gate`):

- the scheduled time, in the schedule's zone, lies within the last 10 minutes;
- the computer has been up for more than 10 minutes (`/proc/uptime`, not the clock);
- that scheduled time (local date and time, kept in `scheduled-restart` beside the preferences) was not acted on
  already. Without a network every start begins at the same date, so the same time would come round again: with a
  daily 03:00, 27 minutes after each start. It also gives one restart when 02:30 comes twice (end of daylight saving).

A skip costs nothing: systemd re-arms the timer from the moment it fired, so the next time comes. Accepted: a time
that daylight saving jumps over, or one in the first 10 minutes after a start, is skipped.

**The ticket's age on a computer without a working clock (2026-12-23).** Each start there began at the image's
date, so the ticket was always "out of time" and a planned restart asked for the password. ALP-OS now moves the
clock up to the last known time (ADR 0024); the ticket's checks are unchanged. Accepted by the owner: on such a
computer a ticket left by a cut-off planned restart can still open the archive at the next start, once, even days
later, because no time passes for it while the computer is off. With a working clock the start is unchanged (the
clock moves only when it is behind the last known time). The same holds in part for a hardware clock that runs
behind the true time (also: local time west of UTC that nobody answered for): a ticket can look younger by at
most that much.

## Consequences

- A planned restart, a scheduled one, an update restart and the Restart button bring the server back with the
  archive open and no password typed. A power cut or crash still asks for the password (ADR 0038 unchanged there).
- Exposure: a stolen disk opens the archive only if taken during the restart window or while the computer was
  stopped mid-restart. The time limit cannot help when someone reads the disk on another computer; it only stops a
  forgotten ticket from opening the archive at a much later start. A physical attacker who can change the computer's
  clock could still use a ticket left by a cut restart. Stated plainly, accepted by the owner's choice of E.
- Flash media keep old blocks after a file is deleted: a key read from such a leftover is useless once slot 31 is
  removed (the next start). Old LUKS header blocks have the same limit as any LUKS key change (LUKS FAQ).
- With a scheduled restart, the exposure window happens at a known time (the schedule is visible in Settings): an
  attacker who knows it knows when the disk holds a usable ticket. Accepted with E; option D removes the ticket.
- Option D later replaces the ticket with a TPM seal tied to a signed boot; slots 30/31 and the lifecycle stay.
- Needs a crypto review before it reaches users (key handling, slot handling, PBKDF2 choice).

## Spec block 5

Block 5 asks for unattended unlock after any restart, including a power cut. With ADR 0038 and this ADR, version 1
unlocks unattended only after ALP-OS's own planned restarts; after a power cut the password is needed until option D
(TPM tied to a signed boot) exists. The spec text is the owner's to change; this ADR wins until then.
