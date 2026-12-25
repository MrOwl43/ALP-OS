# ADR 0087: What the code review of 0.3.5 changed

Status: accepted (the owner asked for the findings to be fixed for 0.3.6, 2026-12-25). Words on the screen marked (words) wait
for the owner's yes.

An outside review read the whole code (28 findings and a list of small ones). This is the record of the choices that are not
plain from the code. It does not claim that the crash seen on a computer is fixed: its cause is not proven.

## The screen

- **Off and on (R1).** The list of dark screens goes only when a screen is really on; a wake that failed is tried again, and any
  key wakes, also after `swayidle` ended. A second monitor that stays dark waits for the next time.
- **Memory (R2).** When memory runs out the kernel ends smart search first, then face search, then the gallery window, and only
  last the screen and alpd (`OOMScoreAdjust`; the gallery raises its own). The installed system has compressed memory (zram):
  it is in memory only and never touches a disk, so "swap off" of ADR 0037 still holds: nothing of the Secret folder reaches a
  disk.
- **The state (R3, R13, R15, R16).** One background writer makes the state answer, every request reads the ready copy, and an answer
  that is old says so (`stale_seconds`, `state.slow`). The screen drops an answer that was asked for before its last change.
- **Software drawing (R14).** With NVIDIA's driver GTK draws with Mesa's software driver, not cairo (addendum to ADR 0060).
- The install page is not built later than the others: measured now, it takes 30 ms of a 570 ms start.

## Disks and archives

- **Is this disk in use (R5)?** One answer in `alp_hw`, asked of the kernel, and an exclusive open right before each erase.
- **A full archive (R6).** Uploads pause well before the end; the photo service stops only at a last limit; both go on again at a
  higher level than they stopped at.
- **Encrypt later (R17).** The second look at a copy reads the disk; if the kernel cannot be made to forget what is in memory,
  nothing counts as checked.
- **A disk that was away (R18).** An archive on one disk is opened again, once for each time the disk is plugged in. With two disks
  it stays as ADR 0067 has it.
- **Very large archives (R19).** New ones have a block group tree (kernel 6.1 or later reads them). Older ones are not converted by
  themselves. An opening that took longer than the unit's three minutes is tried three times; the limit itself stays, because
  the screen waits behind it.
- **The settings partition (R21).** `e2fsck -p` before the mount, two minutes at most. Nothing that asks a question is repaired.
  The advice does not say any more that the stick should be written again (words).

## Starting

- **Which disk started (R9).** Each entry of the start menu carries the id of its start partition (`alp.esp=`). When that does not
  tell two disks apart, the installer refuses (ALP-INST-412, words).
- **Older Macs (R10, R11).** The entry goes along to the installed disk. "Older Macs", "safe graphics" and "show start errors only"
  start the version that was written with them: an update is refused there, with words that say what to do (words). Updating
  those entries too was left out: it would replace the only start that works on such a computer before the new one is proven.
- **Updates (R12).** The release job builds the image that people have, and an image says which one it is (`alp.image=`).
- **Kernel panic (R22).** The computer starts again after 30 seconds, except in "show start errors only". No hardware watchdog: a
  faulty one restarts a healthy computer, and none could be tried.

## Left as they are

- No time limit when connecting to alpd: the kernel answers for it as long as not thousands of requests wait, and there are
  never that many since the state has one writer.
- The old photo databases that a restore sets aside stay: they are the only way back when a backup turns out bad.
- The update list and its signature are still put online one after the other: that belongs to the release job and changes only
  together with a release.
- Text screen after four crashes in five minutes: wanted, so that a screen that cannot start does not flicker for ever.
- The page for a running format and the delete pages keep a few kilobytes each time they were open.
