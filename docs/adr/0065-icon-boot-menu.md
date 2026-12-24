<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0065 — A white boot menu with icons (rEFInd in front of systemd-boot)

- **Status:** Accepted 2026-12-24 (owner approved the demo, /boot-demo; test build 0.3.3)
- **Changes:** spec block 2 menu (systemd-boot stays the boot manager behind it)
- **Spec reference:** block 2 (boot, updates, rollback)

## Decision

1. rEFInd 0.14.2 (Ubuntu package `refind_0.14.2-2.1`, SHA-256 pinned in
   `tools/fetch-refind.sh`; GPL-3) is the stick's fallback start file `EFI/BOOT/BOOTX64.EFI`.
   Only its start file and licence are taken from the package: its install script would change
   the build machine's own EFI partition.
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

- The older-Macs, safe graphics and errors-only entries start the files the stick was built
  with; an update in place changes only the ALP-OS entry (as for older Macs before).
- rEFInd draws the selected entry's name itself; the background picture carries the title and
  the 10-second line. rEFInd has no setting for the firmware tool's text, so
  `tools/refind-label.py` replaces that one text in the start file with "Reboot into BIOS /
  UEFI" (owner-approved demo) after the package's SHA-256 matched. Nothing else in the file
  changes, and the build stops if the text is not there exactly once.
- To test on hardware: the menu on the MacBook and on a PC, Windows/macOS found, text colour
  on the white background, the last choice remembered (rEFInd writes it on the stick's ESP).
- Not yet: the icon menu on installed systems, the loading screen with details (Plymouth).
