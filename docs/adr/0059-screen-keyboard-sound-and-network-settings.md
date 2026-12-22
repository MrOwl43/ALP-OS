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

## 3. Keyboard layouts

- Settings > Time and language, as in the demo: up to three layouts, and the keys that switch between them. 13 layouts,
  each one with a name, a short name for the top bar, and known to the image's xkb-data (`alp-live/src/keyboard.rs`).
- cage reads the layout only when a keyboard appears. alpd writes the xkb rules file `alp` to `/run/alp/xkb/rules/` and
  lets the keyboards go and come back (a udev "remove" and "add" event each); nothing on the screen closes. The cage unit
  names the folder (`XKB_CONFIG_EXTRA_PATH`). Before alpd has written it, the image's own file with the same name gives
  the English layout.
- **Nobody is locked out.** Adding a layout after the ones in use is kept at once: everything that could be typed still
  can. Removing or replacing one is tried for 120 seconds: it stays only when the person types the ALP-OS Password with
  it. Otherwise, and after a restart, the layouts from before are back. With no password set, a press on Keep is enough.
- One layout with the letters a to z must stay, for the recovery words, the disk's unlock phrase and Wi-Fi passwords
  (`400 keyboard.latin`).
- Which layout is in use shows in the top bar (also on the lock screen) and beside the password field of every password
  question. A click is the next layout: alpd sends the switch keys through the keyboard's own event device. alp-screen
  reads the layout from GTK (4.18 or later), so it is right after the keys too.
- `POST keyboard/next` works on the lock screen without a sign-in, because that is where it is needed. It takes no
  value and can only press the switch keys the owner chose. Everything else needs the signed-in console, as other
  settings do.
- The maintenance login on tty2 keeps the English layout.

### Checked

In the same virtual machine, with the real alp-screen (GTK 4.22) and the xkb file written by this code: English, Hebrew
and Russian were set without a restart of the screen, a password-like text typed right in each, and the top bar's name
followed both Alt + Shift and the button. The rest of the API ran only in unit tests and against a stand-in for alpd.
Not checked: Debian's cage and GTK 4.18, a real keyboard, a Bluetooth keyboard.

## 4. Sound

- Settings > Sound, as in the demo: the volume (60 percent at first) and where the sound plays. Below them a button that
  plays two short tones, because a volume that cannot be heard cannot be judged. The keyboard's volume keys work on every
  page.
- The list shows only what is connected now: an empty headphone socket and an HDMI port without a monitor are not in it.
  With nothing at all, the page says "No speakers found" and what to connect.
- **PipeWire** for the whole computer, not per user: one screen, one person, and the sound must also work for the
  gallery's web process. Plain ALSA was smaller but has no headphone detection for newer laptops and one program at a time
  on some cards.
- Three services as the user `alp-sound` (only group: audio): `alp-sound` (PipeWire), `alp-sound-policy` (WirePlumber,
  profile `alp`) and `alp-sound-pulse`. `sound.target` starts them, so a computer without a sound card runs none. About
  16 MB of memory together.
- **No recording.** The profile has no Bluetooth and no cameras, and microphones are not even opened.
- The screen's user reaches one socket, `/run/alp-sound/native`, and may only play: loading modules (which could open
  network ports or write files) is off. PipeWire's own sockets are readable by `alp-sound` alone. The services have no
  network and do not see the archive's folders.
- alpd keeps the volume and the output in `prefs.json`, follows PipeWire (`pw-dump --monitor`) and sets them again at the
  start, on another output and when the kept output is back. What is plugged in new plays at once.
- alpd's tools run as `alp-sound`, never as root. A request names an output by the id alpd listed a moment ago; the tools
  get only the numbers from that list.
- The packages of the user-level PipeWire bring units that would start a second one in the screen's session: masked in
  `/etc/systemd/user/`.

### Checked

In the same virtual machine (PipeWire 1.6.2, WirePlumber 0.5.13), with these units and settings files and alpd's own
code for the sound system (not alpd itself): the services started by `sound.target`; a USB speaker plugged in while it
ran was found and played; the choice between two outputs and the volume took effect; a 440 Hz tone from a page inside
WebKitGTK's sandbox arrived at the virtual speaker at the volume set. A program of the screen's user was refused a
module; another user was refused the socket; no microphone was listed. Not checked: Debian's PipeWire 1.4 and
WirePlumber 0.5.8, a real sound card, HDMI sound, headphone detection, laptops that need the SOF firmware.
