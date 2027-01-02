# ADR 0108: The start of demo 0.70: a white menu that counts, then the loading screen

- Status: accepted
- Date: 2027-01-02
- Changes: ADR 0065 (menu), ADR 0075 (loading screen)

## Problem

Demo 0.70 draws the start menu with smaller tiles, a gear under them and a line that counts:
"Starting in 10 seconds". Until now that line was part of the background and stood still. After
the menu the screen must stay white until the first page.

## Decision

1. **The seconds are seen.** rEFInd 0.14.2 can count on the screen, but `hideui label` hides that
   line together with the entry's name, which our pictures carry already. `tools/refind-label.py`
   takes out the one jump that skips the line, and changes its text to "Starting". As before,
   the start file's SHA-256 is fixed and the build stops unless each place is there exactly once.
2. The letters of the line are ours (`font.png`, DejaVu Sans Mono), and the colour is the demo's.
3. The background holds the title only. The version and the help lines went, as in the demo.
   The version stands in Settings.
4. `tools/make-refind-art.mjs` and `tools/make-bootload-art.mjs` take the drawings from
   `assets/icons`, so the start shows the same icons as every other screen.
5. The loading screen has the demo's places and sizes.
6. **No black between the pictures.** `vt.color=0xf0 fbcon=margin:15 vt.global_cursor_default=0`:
   the kernel's text console is dark on white without a cursor (kernel-parameters.txt,
   fbcon.rst). It is what the computer shows between the menu and the loading screen and
   between that and the first page.
7. **The menu fits the screen.** rEFInd has one size for all: on a 3840 screen ours was half as
   large as on a laptop. Its own doubling stops as soon as the settings name a size, and its
   `resolution` waits for a key without end when the screen lacks that mode. So the pictures and
   settings are made in three sizes (1, from a width of 1921 on 1.5, from 2560 on 2), and the page
   with the title in five shapes, because rEFInd stretches it over the screen.
   `crates/alp-start` has a second program, `alp-menu`, as the first file of a start
   (`BOOTX64.EFI`). It reads the screen and starts rEFInd with its own option `-c <settings>`.
   `alp-start` cannot do this: it stands behind the ALP-OS icon, so it runs after the menu.
   **It fails open:** an unknown screen, a missing file or words that rEFInd does not take give
   the usual menu, and without rEFInd systemd-boot starts. The choice is one function with its
   tests (`settings()`); the image is not built when a picture of any size is missing.

## Different from the demo, and why

- Windows and macOS stand after the three small entries: rEFInd puts the entries of its
  settings file before those it finds.
- The disk of Windows or macOS has no "HDD" or "SSD" on it: the menu cannot know which it is.
- "BIOS settings" stands under the gear itself. The line of the seconds is lower, because
  rEFInd keeps a line free above it.
- The details of the loading screen open with D. Esc belongs to Plymouth (ADR 0075).

## Consequences

- The admin's text login on tty2 turns its cursor on again (`/usr/lib/issue.d/alp-cursor.issue`).
- The text console is dark on white everywhere, also after "Start errors only" and when the
  kernel stops.
- `tests/ci/t-bootmenu-01.sh`, `t-bootload-01.sh` and `check-boot.sh` check the parts. rEFInd and
  the change from one picture to the next run only on a real computer: to be seen there.
