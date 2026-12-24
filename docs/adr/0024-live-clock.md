<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0024: The Live clock: internet time, never writing the hardware clock, correction by hand

- **Status:** proposed 2026-11-15 (alpha 0.2.61). Needs the security review
  that every Live change gets before the beta.
- **Date:** 2026-11-15
- **Spec reference:** block 9 (network, time sync).

## Context

Field reports of alpha 0.2.5 and 0.2.6: the computer's clock ran hours
ahead, and phones refused certificates as "not valid yet". Two causes:

1. A computer that also runs Windows keeps its hardware clock in local
   time. Live reads it as UTC, so the clock is off by the zone's offset.
2. The clock was never corrected from the network. systemd-timesyncd was
   in the image, but nothing could look up the time servers' names: there
   was no resolver and no `/etc/resolv.conf`.

0.2.6 dated certificates one day back, which lets phones connect, but the
time on the screen and in the logs stayed wrong.

## Decision

1. **Name lookup: systemd-resolved** (Debian trixie package, same source
   and version as systemd). `/etc/resolv.conf` points at its loopback stub.
   LLMNR and mDNS are off; nothing listens on the network. It only serves
   this computer's own outgoing requests (today: the time servers).
2. **The hardware clock is never written.** `/etc/adjtime` in the image
   says `LOCAL`. systemd-timesyncd then leaves the kernel's
   hardware-clock update off (verified in systemd v257
   `src/timesync/timesyncd.c`: "All system time to RTC updates are
   disabled", and `timesyncd-manager.c` keeps `STA_UNSYNC` set). Without
   this, a clock set from the network is copied to the hardware clock in
   UTC every 11 minutes, and the computer's Windows would then show the
   wrong time. Live must not change the computer. No time zone is
   configured in the system, so the clock read at start is unchanged.
3. **"Sync now"** (`POST clock/sync`): restarts systemd-timesyncd, which
   asks a server at once. `state.clock.synced_at` shows the answer.
4. **Correction by hand** (`POST clock/base`), for a computer with no
   internet: in the time zone window the person sees the two possible
   readings of the hardware clock and picks the right one. For "local
   time", alpd moves the system clock back by the zone's offset (`date`,
   the offset from tzdata). The answer is kept on the stick and applied
   at the next start until the network sets the clock. It is refused once
   the network set the clock.

## Consequences

- The system clock stays UTC; the time zone is still only for display.
- `clock/base` can move the clock by at most 14 hours, only from a
  signed-in console, and never after a network sync. Certificates start
  one day back, so a move backwards does not make them "not valid yet".
- Outgoing traffic gains DNS requests (to the network's resolver) and NTP
  (to the servers systemd-timesyncd is built with, or the network's own).
- A stick moved to another computer keeps the "local time" answer; the
  time zone window corrects it, and a network sync overrides it.
- The installed system (not Live) owns its hardware and should keep the
  hardware clock in UTC and written; that is a separate decision.

## Rejected

- chrony instead of systemd-timesyncd: a new component for the same job.
- Guessing the offset automatically: nothing on the computer says which
  reading is right without a network.

## Addendum 2026-11-26 (0.2.8): certificates and a wrong clock

Network time is not authenticated, and a hardware clock can be years off.
The certificate maker (`alp-live-tls`, Live and installed) now:

1. Makes or renews nothing while the clock is earlier than the image's own
   date (`/usr/lib/os-release`, set by `SourceDateEpoch`) less a day; the
   certificates already there are kept (phones judge them by their own
   clock). With no certificate yet, pairing says to restart and try again.
2. Never replaces the CA because the clock says it expires (before: within
   a year). A time server pushing the clock ahead could otherwise force a
   new CA and make every phone pair again. A CA that really expires (10
   years) becomes a visible step later.
3. Replaces a CA that is "not valid yet" (made while the clock was ahead)
   only once systemd-timesyncd has set the clock.
   Amended 2026-12-24 (audit R1): never while a phone that is not removed is paired, or while the phone list
   cannot be read in full. The network time is not authenticated; a time that is too early locked out every
   phone. The CA then waits until it is valid, or until the phones are removed. A server certificate that is
   missing is still made.
4. Leaves the server certificate alone while the CA is not valid on the
   current clock. A server certificate renewed on a clock pushed ahead
   starts in the future; once the clock is right, `openssl verify` refuses
   it and it is made again, under the same CA.

Checked on the host by `tests/ci/check-live-tls.sh` (CI shell job).

## Addendum 2026-12-23: an empty hardware clock starts every time at the image's date

Field, 0.2.95 (a laptop): every start begins at 2026-10-16 02:32:45 UTC, the image's `SourceDateEpoch`, also a warm
restart after hours with a synced clock. Why:

- At start systemd moves a clock that is earlier than its epoch up to it: the newest of the built-in time,
  `/usr/lib/clock-epoch` and `/var/lib/systemd/timesync/clock` (v257 `src/core/clock-warp.c`). So this laptop's
  hardware clock reads earlier than the image's date (empty, reset or wrong).
- We never write the hardware clock (decision 2), so the network time never reaches it.
- systemd-timesyncd's own memory of the time, the clock file, is in `/var`, a tmpfs on Live and installed
  (`systemd.volatile=state`; only `/var/lib/alp` is kept). It is lost at every restart.

What follows on such a computer, until the network answers (and for good without one):

- Scheduled restart: it looped; fixed in ADR 0053 ("Only a restart that is due").
- Planned restart: the one-time unlock is judged out of time, so the password is asked (ADR 0053).
- Certificates: nothing is renewed against an older CA (addendum 2026-11-26); one made first at such a start is
  dated at the image's date, which phones accept.
- Snapshots: none are taken or pruned by time today; whoever adds that must wait for a synced clock.
- Lock waiting times use the monotonic clock: not affected.
- Logs and file dates from the first seconds, or from a server without a network, carry the old date.

**Decided (owner, 2026-12-23): ALP-OS remembers the last time known to be right.** Live and installed.

- Kept in `/var/lib/alp/live/last-time` (seconds; written atomically). Written only when the clock was right in
  this start (the network set it, or the person answered about the hardware clock), or when this start took the
  kept time for an empty clock (it is then never ahead of the true time, and each start carries it on). By alpd
  soon after that, again after the first network sync, then every 30 minutes, and at its restarts and shutdowns
  (waiting at most 5 s), after the restart ticket, so the two agree. A shutdown that does not go through alpd
  leaves a value at most 30 minutes old.
- Applied by `alpctl live archive state-mount` right after the state partition is mounted (before
  `sysinit.target`, so before alpd, certificates and timers), together with the kept "local time" answer:
  `clock = max(hardware - zone offset, remembered)` **only when the clock is empty**: it reads earlier than the
  image's date plus 10 minutes (where systemd puts an empty one). Any other clock is never touched by the
  remembered time, so a working clock behaves as before and a wrong remembered time cannot keep it in the future.
  The zone's offset is never taken off a remembered time. The hardware clock is still never written.
- A missing or damaged file, or a time more than 15 years past the image's date, is ignored. A failure never
  stops a start. A wrong later time (a bad time server) is replaced at the next network sync, downwards too.
- Not timesyncd's clock file (v257): `load_clock_timestamp` writes the current clock into it at every start
  before any sync (`advance_tstamp`), and its save timer writes it unsynced, so a hardware clock set into the
  future would be remembered; it has no upper limit; and PID 1 reads it before the state partition is mounted.

By case, at a start without a network:

| Hardware clock | Clock after the start |
|---|---|
| right, UTC | unchanged |
| local time, answer kept | hardware minus the zone's offset (as before) |
| local time, never answered | unchanged (off by the offset, as before) |
| empty, or earlier than the image's date | the remembered time: behind by the time the computer was off |
| wrong but later than the image's date (behind or ahead) | unchanged; never remembered until the network corrects it |

A computer that never reaches a network and is never answered for remembers nothing and behaves as before.
An empty-clock computer that loses the network goes on from the remembered time: it falls behind by the time it
is off, and planned and scheduled restarts go on working.
