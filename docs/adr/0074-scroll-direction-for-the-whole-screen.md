# ADR 0074: The scroll direction is set in libinput, for the whole screen

- Status: accepted
- Date: 2026-12-24

## Problem

Settings > Mouse and touchpad has the switch "Reverse scroll direction". The
choice was stored, but nothing used it: only the "Try it" box turned its own
wheel round, and the switch itself was greyed out because alpd never listed
the setting as supported (field report 0.3.4).

## Decision

- libinput has this setting for every mouse and touchpad ("natural
  scrolling"), but only the program that owns the devices can change it. Here
  that is cage, and cage has no option for it.
- A small library (`image/scroll/alp-scroll.c`) is loaded into cage with
  `LD_PRELOAD`. It stands in front of `libinput_get_event` and gives the
  event's device the kept direction with libinput's own calls. It holds no
  state and works out no scrolling itself.
- alpd tells it by a file: reversed while `/run/alp/scroll-reversed` exists. A
  change counts from the next movement, without a restart of the screen.
- The library takes itself out of the environment, so the screen, the photo
  gallery and the terminal are not started with it.
- alpd lists `natural_scrolling` only when the library is in the image. The
  "Try it" box is now an ordinary list: it shows what the whole screen does.
- The default stays "on", as in the approved demo.

## Alternatives

- Turning the wheel round in alp-screen: every list, the gallery (a web page)
  and the terminal would each need their own handling, without the smooth
  run-out that GTK gives a touchpad.
- Another compositor, or a patched cage: a much larger change, and a package
  of our own to maintain.

## Consequences

- If the library cannot be loaded, cage starts without it and scrolling is in
  the classic direction.
- The image build fails when the library, or the libinput calls it uses, are
  missing from the image (`mkosi.finalize`).
- `tests/ci/t-scroll-01.sh` runs the library in front of a stand-in for
  libinput. Real mice and touchpads are checked on real computers.
