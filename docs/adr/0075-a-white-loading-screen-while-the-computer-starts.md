# ADR 0075: A white loading screen while the computer starts

- Status: accepted
- Date: 2026-12-24

## Problem

After the start menu the computer showed lines of text until ALP-OS was ready. The owner
approved a white screen with the logo, a moving bar and details that can be opened.

## Decision

- Plymouth, Debian's own package, draws it with a script theme (`image/bootload/alp.script`).
  Its pictures are made once by `tools/make-bootload-art.mjs` and kept in the repository, so
  the image build needs no fonts or browser.
- The theme goes into the image and, as a second small initrd, into the start file. The
  picture is there before the system disk is open.
- The bar follows real steps: systemd tells Plymouth when a unit has started. The build stops
  when a step names a unit that is not in the image.
- The details open with the key **D**. Esc belongs to Plymouth itself and shows its full
  text log; a theme cannot change that.
- `plymouth.use-simpledrm`: the picture is drawn on the screen the firmware set up, before a
  graphics driver is there. `plymouth-quit --retain-splash` runs once alpd and the graphics
  check are through, so the picture stays until cage draws over it.
- The entries "safe graphics" and "show errors" keep the text start. They exist to see what
  goes wrong, and they are the way in when the picture itself is the problem.
- Nothing is drawn at power-off and restart.

## Consequences

- `mkosi.finalize` stops the build when Plymouth, its renderers or the theme are missing.
- `tests/ci/t-bootload-01.sh` runs the real Plymouth with the real theme as an ordinary
  program on four screen sizes. It is not a computer's start: the change from the firmware's
  picture to ours and to the first screen is seen only on real computers.
