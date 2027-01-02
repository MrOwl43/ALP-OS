# ADR 0075: A white loading screen while the computer starts

- Status: accepted; places and sizes changed by ADR 0108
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
- The picture is drawn on the screen the firmware set up, before a graphics driver is there, and
  goes away when the first screen can start quickly. How: see "Changed on 2026-12-28".
- The entries "safe graphics" and "show errors" keep the text start. They exist to see what
  goes wrong, and they are the way in when the picture itself is the problem.
- Nothing is drawn at power-off and restart.

## Consequences

- `mkosi.finalize` stops the build when Plymouth, its renderers or the theme are missing.
- `tests/ci/t-bootload-01.sh` runs the real Plymouth with the real theme as an ordinary
  program on four screen sizes. It is not a computer's start: the change from the firmware's
  picture to ours and to the first screen is seen only on real computers.

## Changed on 2026-12-28: there for the whole start

On two real computers (0.3.6) the picture came up for a moment only. Read from their logs and
from the source of Plymouth 24.004.60:

- `plymouth.use-simpledrm` did nothing: Debian's kernel has no `simpledrm` (ADR 0010), the
  firmware's screen is a plain frame buffer (`efifb`). Plymouth leaves those alone until
  `DeviceTimeout` is over, 8 seconds, because a graphics driver usually comes first. Here the
  drivers are not in the start file, so they come after 9 to 11 seconds.
- Plymouth went as soon as alpd answered, about 7 seconds before the first page was drawn. On a
  graphics driver its picture goes with it: `--retain-splash` cannot keep it.

Now:

- `DeviceTimeout=0.1`, and Plymouth starts when `/dev/fb0` is ready (`udevadm wait`, 3 seconds
  at most). Plymouth looks for such a screen once; without one it stays with text. When the
  graphics driver takes over, Plymouth changes to it and the bar goes on from where it was.
- `alp-screen-warm.service`: while the picture is there, cage and alp-screen draw one page on a
  display that exists only in memory, and end. The seconds that the first page took were spent
  reading programs from the stick; the second time they are in memory. Plymouth goes after that.
  In a container: 7.4 seconds the first time, 0.4 the second.
- The screen's own unit is unchanged. When the warm-up fails, or after half a minute at
  most, the screen starts as before.

Not chosen: to let cage take over from Plymouth without a gap. systemd resets tty1 before the
screen starts, the kernel then puts its text console back on the display whoever owns it, and
that reset is there to end what a crashed screen left behind.

A short black moment between the picture and the first page stays. How long it is, only real
computers can show.
