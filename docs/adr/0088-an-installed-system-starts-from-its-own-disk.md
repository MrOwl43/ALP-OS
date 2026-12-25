# ADR 0088: An installed system starts from its own disk

Status: accepted (the owner's requirement, 2026-12-25: an installed computer starts by itself from the right disk). The real start
file and real computers still have to show it.

## Problem

The installer copies the running system, so the start stick and the installed disk carry the same root partitions with the same
ids. systemd looks for the root by that id and takes whichever disk comes first. A computer could start from its own disk and then
run from the stick (`root_elsewhere`); until now it only said so, and taking the stick out stopped it. Some firmware also puts a USB
stick before every other entry.

## Decision

1. **Root from the disk that started.** `61-alp-own-root.rules` and `alp-own-root` (image/own-root) are in the start file, as a small
   initrd of their own, and in the system. A root partition on another disk than the start partition that was used
   (`alp.esp=`, else `LoaderDevicePartUUID`) gets no link by its id, when that disk has the same root. This holds for both directions: the stick does not take the
   disk's root either.
   The word on the command line comes first: the variable may be from an earlier start (rEFInd can store it for good, and
   systemd-boot leaves one that is there). alp_hw::inspect reads both in the same order.
2. **Every doubt changes nothing.** The start partition on a disk without this root (an old variable; at once), no known start partition, no root hash, the start partition on no disk after 8 seconds or on two
   disks, or a failing program: the links are as before. A rule that hides too much would be a computer that does not start.
3. **The table is read from the disk itself** (`udevadm test-builtin blkid`): udev's records of the other partitions may not be
   there yet. The program needs only bash and udevadm, which are sure to be in the start file.
4. **The first restart goes to the new disk.** After an install the installer looks for the new disk's entry and names it in the
   firmware's `BootNext`. `BootOrder` stays as `bootctl install` left it, because a person may have chosen it. If the firmware kept
   no entry, or refuses, the install is still finished, and the log says so. The last page of the install says "Remove the USB
   stick, then restart" as before.
5. **The message stays for the case left over** (two copies of one stick, a broken variable). The owner decided that it stands in the
   middle of the bottom bar with an X, on Home and on the lock page: a second exception to ADR 0083. Closed, it comes back at the
   next start. It says to shut down first: the system runs from the stick at that moment.

Not chosen: new partition ids for the installed root. Its ids are the two halves of the root hash; systemd finds and checks the root
by them, and updates write them the same way.

## Tests

- T-OWNROOT-01: the program with stand-in disks (NVMe, eMMC, USB; every doubt; the right disk later than the other), the copy for the
  start file. With the real udev (systemd 257, root) and two virtual disks, also when they are triggered again, it runs by hand only:
  CI's computer has an older systemd and a udev of its own. `ALP_NEED_UDEV=1` makes leaving that part out a failure.
- T-INST-01 part 3 (VM): with the stick left in, the root must come from the installed disk; part 4 is the
  other way round, and part 1 checks `BootNext`. T-BOOT-01: both files are in the start
  file; the other start entries carry the same initrd byte for byte (checked there too).
- `alp-installer` unit tests for the firmware's entries.

## Known limits

The 8 seconds count between looks, not inside one: a disk that hangs while its table is read holds this one up until udev gives up,
and then the links are as before. With the start partition on no disk both root partitions wait, at the same time.

## Only real computers can show

Whether the firmware keeps the entry and follows `BootNext`, first of all on older Macs. Where the firmware always prefers USB, later
starts with the stick still in go to the stick's menu.
