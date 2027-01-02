<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0065 — A white boot menu with icons (rEFInd in front of systemd-boot)

- **Status:** Accepted 2026-12-24 (owner approved the demo, /boot-demo; test build 0.3.3)
- **Changed by:** ADR 0090 (2026-12-26): the ALP-OS icon picks the way by itself; ADR 0108
  (2027-01-02): the look of demo 0.70, the seconds are seen counting
- **Changes:** spec block 2 menu (systemd-boot stays the boot manager behind it)
- **Spec reference:** block 2 (boot, updates, rollback)

## Decision

1. rEFInd 0.14.2, the author's own release (`refind-bin-0.14.2.zip`, SHA-256 pinned in
   `tools/fetch-refind.sh`; GPL-3), is the stick's fallback start file `EFI/BOOT/BOOTX64.EFI`.
   Only its start file, licence and credits are taken from it. (Until test build 0.3.5 it was the
   Ubuntu package; see the addendum.)
2. systemd-boot stays in `EFI/systemd/` and is the **ALP-OS** entry, so the newest version, boot
   counting and the step back after a failed update are unchanged. Its own menu is skipped
   (`timeout 0`; a key held at start still shows it). `loader/loader-installed.conf` keeps the
   original for installed systems, which get no icon menu yet.
3. Other entries: **ALP-OS (older Macs)**, **safe graphics** and **show start errors only**
   start the kernel and initrd of the older-Macs entry (ADR 0030) with each UKI profile's
   command line; **Windows** and **macOS** on the computer's own disks, found by rEFInd; the
   firmware settings tool.
4. 10 seconds; any key stops the count; the last choice starts by itself (owner rule,
   2026-12-24: back to Windows without the firmware menu). `hideui editor`: no option editing
   at the menu (as `editor no`).
5. `ALP_BOOT_MENU=classic` (CI input `boot_menu`) builds the systemd-boot text menu only, as a
   backup test build.

## Consequences and open points

- **Open (2027-01-02, from the source of rEFInd 0.14.2, `scan.c`):** a damaged start partition on any connected
  disk makes the menu wait for a key at every start. No setting avoids it while other disks are searched for
  Windows and macOS. To be tried on a real computer with such a disk.
- The older-Macs, safe graphics and errors-only entries start the files the stick was built
  with; an update in place changes only the ALP-OS entry (as for older Macs before).
- rEFInd draws only the selected entry's name, in its own font, and only pictures in the lower
  row. So each picture carries its own name (`tools/make-refind-art.mjs`), rEFInd's label is
  hidden, and the background picture carries the title, the 10-second line and the version
  (`add-menu.py` puts it there at build time).
- `tools/refind-label.py` changes two texts in the start file after its SHA-256 matched: the
  firmware tool's name, and the name of a disk's own picture, which would stand there without a
  name. The build stops if a text is not there exactly once.
- To test on hardware: the menu on the MacBook and on a PC, Windows/macOS found, text colour
  on the white background, the last choice remembered (rEFInd writes it on the stick's ESP).
- Not yet: the icon menu on installed systems, the loading screen with details (Plymouth).

## Addendum 2026-12-24 (field report of test build 0.3.4)

- On a MacBookPro8,1 the menu showed "About rEFInd" and three black and yellow squares. Cause,
  read in the machine code: in the Ubuntu and Debian build of 0.14.2 the call that clears the
  list of tools passes its values in the wrong registers, so `showtools` clears nothing. The
  author's release makes the call correctly; `tools/refind-label.py` checks for it.
- `tests/ci/t-bootmenu-01.sh`: the image step on a stand-in image. Every entry, its files and
  every picture that the menu can ask for must be there, in the asked size, or the build stops.
- The same photo shows two of the four ALP-OS entries. **The reason is not proven.** The build
  log says that four were written, and rEFInd's code drops none when it reads the whole file. A
  `refind.conf` cut after 1024 bytes gives exactly that picture, and rEFInd does not notice a
  short read. So each entry with a command line now has a file of its own (`include`), and no
  file is longer than 1024 bytes. Whether that was the reason shows only on that computer.
- Different from the demo, because rEFInd cannot do it: "safe graphics" and "show start errors
  only" stand in the upper row (only rEFInd's own tools can be in the lower one). The text names
  the arrow keys only: a mouse is not switched on until it was tried on real computers.
- "Reboot into BIOS / UEFI" shows only where the firmware offers it (OsIndicationsSupported);
  old Macs do not.
- At most six entries fit beside each other at 1280 and 1366 pixels, four at 1024; further ones
  come with the arrow keys. rEFInd's own scroll arrows stay hidden: without room for them,
  0.14.2 draws a picture that does not exist.

## Addendum 2026-12-25: which disk, and entries that do not change

- Every entry carries `alp.esp=` (the id of the start partition it is on), because rEFInd starts the kernel files without
  systemd-boot, which used to tell it (ADR 0087).
- "Older Macs", "safe graphics" and "show start errors only" keep the version they were written with; updates are refused there.
