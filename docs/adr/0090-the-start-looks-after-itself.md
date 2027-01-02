# ADR 0090: The start picks its way and tries again by itself

Date: 2026-12-26. Status: accepted (the owner's requirement of that day: a computer that gets stuck early has to restart, and the
system picks the kind of start by the firmware, so that nobody has to choose on an old MacBook). The new pictures and words have
the owner's yes. Nothing here has run on a computer yet.

## Problem

1. The menu had two icons for one system: ALP-OS, and "ALP-OS (older Macs)" (ADR 0030). A person with an old MacBook had to know
   which. The wrong one stops with a kernel panic or a dead screen.
2. A start that failed before the system was there (no root disk, a broken root) ended in systemd's emergency shell. The root account
   is locked, so nobody can use it, and the loading screen was gone. The computer stood there for ever (review finding B1).

## Decision: the ALP-OS icon picks the way

1. The icon starts `EFI/BOOT/alp-start.efi` (crates/alp-start), which hands over to systemd-boot as before. rEFInd cannot choose by
   firmware, nor can systemd-boot 257; so this is a small program of our own, with rust-osdev's `uefi` crate (MIT or Apache-2.0; its
   `ucs2` is MPL-2.0).
2. Apple's firmware from before UEFI 2 (it reports EFI 1.10) gets the older Macs' entry. Every other computer, newer Macs too, starts the
   normal way: only that one can be updated in place (ADR 0087).
3. The older Macs' way is named to systemd-boot by `LoaderEntryOneShot`, not stored beyond this start. systemd-boot keeps its try
   counters for the normal way (ADR 0026).
4. **The icon "ALP-OS (older Macs)" stays** (the owner, 2026-12-26): for a computer that needs it and does not say so.
5. **Nothing is remembered.** A first version kept the way that worked and followed a failed one by the other. The code review showed what
   that does: a person who switches a healthy PC off half way puts it on the older Macs' way for good, it cannot be updated any more, and
   setup makes that the installed system's default. A start that was cut off cannot be told from one that failed.
6. An installed disk has no icon menu; there the installer makes the older Macs' entry the default when setup ran through it (ADR 0030).

## Decision: three more tries

1. `emergency.service` runs `alp-early-start stuck` in place of the shell, in the start file and in the system. It shows
   "ALP-OS could not start", waits 30 seconds and restarts. After three restarts it says what a person can do and waits.
2. In the start file `alp-early-watch.service` does the same when the system is not there after five minutes (a hang, not a failure). Nothing
   there writes to a disk, so a restart breaks nothing. The system disk is given up after 90 seconds, far below that.
3. Each try is a firmware variable (`AlpTry1` to `AlpTry3`): there may be no disk to write on. Each has its own name because Linux
   protects an existing variable of ours against writing. They are deleted when alpd runs. **Where they cannot be written there is no
   restart.** A firmware that says "written" and forgets it at power-off would go on restarting; none is known.
4. "Show start errors only" never restarts, its last lines are for a photo (as `panic=0` there).
5. With a new version that does not start, three failed starts use up systemd-boot's counter, and the next one takes the version before. The
   three restarts just reach that.

The watch and the emergency unit are a restart without asking. The owner's rule against restarts by themselves is about the running
system; this is the exception given for a start that never got there.

## Not covered

- A computer that freezes before Linux runs, or a kernel that hangs without a panic: nothing of ours runs then. A person has to switch it off.
- A kernel panic restarts after 30 seconds (`panic=30`) without being counted, so it can go on. It cannot count: there is no program left to.
- A restart goes where the firmware goes by itself. A stick that was picked by hand (a one-time menu, the Option key on a Mac) may not
  come up again; the computer's own system does then.
- A system that is up as far as systemd but hangs before the screen: a new version is given up after 15 minutes (ADR 0089), an older one waits.
- The older Macs' way still cannot be updated in place (ADR 0087).

## What proves it

T-EARLYSTART-01 (counting, no loop, what the image build puts where, the start program is built),
T-BOOTMENU-01 (the icons, the build stops without the start program), T-BOOTLOAD-01 (the pages in the real Plymouth), the unit tests
of alp-start (which firmware). `tests/ci/check-start-file.sh` looks into every finished image. **Not run anywhere yet:**
alp-start.efi itself. That needs a computer or an emulator's firmware; the other three icons do not go through it, so they still start
when it fails.

**2026-12-28, the logs say which way it was.** `alp-start.efi` leaves a variable for the one start
(`AlpStartWay`), and the boot log and the saved report have a part "The way this start took": the
way, whether the ALP-OS icon chose it, and the entry systemd-boot started. Before, a log of an older
Mac did not tell the icon's choice from the entry picked by hand. Without the variable the log says "not known".

**2027-01-02, a start without the menu says so.** When the menu does not start, the first start file
goes on to `alp-start.efi` itself (ADR 0108). It leaves `without-menu` first, and `alp-start.efi` keeps that word
before the way it chose, so a log and T-BOOTMENU-02 can tell the two apart.

## Changed on 2026-12-29: no code on the screen

Field report on 0.3.6: "ALP GO" with three dots stood on the screen during
the start instead of the loading screen. The end of the watch sent the message
`alp:go` to Plymouth on every start, also on a good one. The loading screen
knows it as a sign and shows nothing, but where Plymouth has no screen to draw
on yet, it writes a message as it is. Now a good start sends nothing, and the
other messages are words that a person can read ("Trying again (1 of 3)").
T-EARLYSTART-01 checks both. Why Plymouth had no screen to draw on there is
the subject of ADR 0075, "Changed on 2026-12-28".
