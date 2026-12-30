<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0098 — An SSD in a USB case is shown as an SSD

- **Status:** Accepted 2026-12-29 (owner's field report on test build 0.3.6)
- **Spec reference:** block 7 (disk choice)

## What was wrong

An external SSD had the picture of an external hard disk. Every disk on USB has the kind `usb`,
and the pages draw a hard disk for each USB disk that is not a memory card. The kernel's own flag
was not looked at, and it would not have been enough: many USB adapters do not pass on whether the
disk turns, and the kernel then calls it turning.

## Decision

1. `GET install/disks`, `GET live/disks` and the file manager's list say `ssd` for a USB disk
   whose medium does not come out. In this order:
   the disk's own answer (`smartctl -j -i -n standby`, once more with `-d sat`; ATA: turning speed
   0; NVMe: always; the 0 of a SCSI answer is not trusted, it may mean "not reported"),
   the kernel's flag if it says "does not turn", the words SSD or NVMe in the name.
2. It is for the picture and the word under the name only. `kind` stays `usb`: no rule, advice or
   recommendation changes by it. Since 2026-12-30 the disk's own answer (not the flag, not the name)
   also decides whether a USB disk may hold a second copy: ADR 0058, `usb_drive` in `GET install/disks`.
3. alpd asks, not the installer: all disks at once, a sleeping one is not woken, and the answer is
   kept until the disk is unplugged. A list waits 3 seconds at most for it; a slow disk is asked
   on in the background and its picture is right the next time the list is read.

## Consequences

- A disk that does not answer, says that it turns and has no telling name still looks like a hard
  disk.
- Checked with sample answers only. Whether a given USB case passes on the answer shows only on
  the real device.
