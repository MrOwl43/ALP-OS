<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0059: Settings for the screen, the keyboard, sound, internet speed and disk health

- **Status:** proposed 2026-12-22 (the owner decided on 2026-12-22 that these options of demo 0.28 belong in 0.3)
- **Date:** 2026-12-22
- **Relates to:** ADR 0028 item 5 (native screen under cage), ADR 0040 (console API), ADR 0045 (network settings),
  ADR 0047 (no `-s` for cage)

One rule for all of them: a control shows only when this computer has the thing it controls. Otherwise the row says so
in words. No control does nothing.

## 1. Brightness

- alpd reads and writes the kernel's `/sys/class/backlight` (`alp-live/src/backlight.rs`), only when a built-in screen
  (eDP, LVDS or DSI connector) is connected. Some desktop computers offer a backlight control that moves nothing.
- `POST display/brightness {percent}`, 10 to 100: darker, and a person may not find the way back. The API writes a number
  it worked out itself, into a file found by listing the kernel's folder.
- Kept in `prefs.json` and set again at start. The laptop's own brightness keys work too: cage passes them to the screen.
- A monitor on a cable: the row says that it has its own buttons. DDC/CI (setting a monitor over its cable) was not taken:
  many monitors answer it wrongly.

## 2. Turning the screen off

- Settings > Power, as in the demo: 5, 10, 30 minutes or never; 5 at first, the demo's own first choice.
- cage has no protocol to dim a screen, but it can turn an output off and on (wlr-output-management), and then the kernel
  powers the monitor or the laptop panel down. `wlr-randr` asks for it.
- `swayidle` waits for the moment. The screen program cannot do that itself: while the output is off, cage has nowhere to
  put the pointer, and mouse movements do not reach any program. cage tells swayidle about every key, click and movement.
- alp-screen starts swayidle with the time chosen and starts it again when the time changes. It never runs during setup or
  a restart. With the photo frame on, the photos come first and the time counts from there.
- `/usr/lib/alp/alp-screen-power off|on` notes each output and its mode, so the resolution comes back too. While that
  note exists, the key or click that wakes the screen does nothing else.
- The image gets `wlr-randr` back for this. Settings > Display > Resolution needs it as well and was missing on installed
  systems: alpd also looked for cage's socket in the wrong folder there. Both are fixed here.

### Checked

In a virtual machine with cage 0.2.1, wlroots 0.19, swayidle 1.9 and wlr-randr 0.4.1 (Ubuntu 26.04, virtio graphics):
the output's DPMS went to Off after the time, came back with a mouse movement and with a key, and kept a resolution that
was not the monitor's first one. Not checked: the image's own versions (Debian trixie: cage 0.2.0, wlroots 0.18), real
graphics chips, a laptop panel.
