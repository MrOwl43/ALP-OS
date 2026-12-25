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

In the same virtual machine, with the real alp-screen (GTK 4.22) and the xkb file written by this code: English, a right-to-left layout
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

## 5. A fixed address that nobody else has

The fixed address with its two minutes of trial is ADR 0045. Two things were missing for "a wrong address locks nobody
out", because the page is on this computer's own screen and can be answered even when the network does not work:

- networkd asks the network first (`DuplicateAddressDetection=ipv4`). An address another device has is not taken.
- `network/settings/keep` refuses a fixed address the port does not have at that moment (`400 network.no_address`): taken by
  another device, or no cable. The old setting then comes back by itself.

## 6. Internet speed

- Settings > Network, measured only on a press of the button. Download only.
- **From ALP-OS's own update file on GitHub.** The computer asks there for updates anyway, so no new service learns of it.
  Not taken: M-Lab (publishes every tester's internet address). Ookla and Cloudflare were not looked into: each would be
  one more company that sees the home's address. GitHub sees the internet address
  of the home, as with every look for updates; nothing else is sent. The row says where the data comes from and how much
  it is.
- At most 10 seconds and 250 MB, four parts at once, `curl` as `nobody`, https only. The bytes are counted and thrown
  away. The first quarter does not count, because connections start slowly.
- The file's name comes from `SHA256SUMS` in the same place and must look like one of ours before it goes into an address.
- It says what this computer gets from GitHub. A line faster than that shows as slower than it is.

## 7. What a disk says about itself

- The demo's table on Settings > Backup Disk, one for each of the archive's disks, and the same rows in Advanced > Disks:
  health, temperature, power-on time, damaged areas, connection. A value the disk does not give is not in the table.
- Asked at most once a minute, and never by waking a disk that sleeps: then the values are from when it was last awake,
  and a line says so.
- "Last health check" is on the row "Check all files for damage" of the same page. The demo's "Earlier versions" is not
  shown: ALP-OS makes no snapshots of the archive that a person could go back to.
- Free room in the lists only of disks that are open. ALP-OS does not open a disk just to look. Each disk of a pair shows
  the archive's room.

### Checked (5 to 7)

Against systemd 259 in the virtual machine: an address held by another device was not taken, a free one was. The speed
test downloaded for real once, on a cloud computer. The disk values were checked with made-up answers of `smartctl`,
not with a real disk.

## Security review of the new calls

All routes are on the console's own socket (ADR 0040): no phone, no web page and no other computer reaches them.

| Route | Without sign-in | Takes | Ends in |
|---|---|---|---|
| `POST display/brightness` | no | a number, 10 to 100 | a number in the kernel's backlight file |
| `POST prefs {screen_off_seconds}` | no | one of four numbers | swayidle's argument, as the screen's user |
| `GET, POST keyboard`, `keep`, `revert` | no; `keep` also asks for the password | layouts and keys from a fixed list | the rules file in `/run/alp/xkb`, written by alpd from its own words |
| `POST keyboard/next` | **yes** | nothing | the switch keys, pressed on one keyboard |
| `POST sound` | no | a number, 0 to 100; an id that must be in the list alpd made | `wpctl` and `pw-cli` with numbers, as `alp-sound` |
| `POST sound/test` | no | nothing | `pw-play` with a fixed file, one at a time |
| `POST network/speed` | no | nothing | `curl` with fixed addresses, as `nobody`, one at a time |
| `GET disks` (new fields) | no | nothing | `smartctl` as before; sysfs and mountinfo are only read |

Found and settled during the review:

1. A locked screen got the monitor's name through the sound state: now null there.
2. PipeWire's answers were read without a limit by a root process: now 8 MB for one answer and 5000 objects.
3. The screen's user could have loaded PipeWire modules (open a port, write a file as `alp-sound`): refused.
4. Microphones would have been open to every program of the screen: not opened at all.
5. What a monitor, a USB device or a disk calls itself is cut to 60 characters and shown as plain text.
6. The waking key or click of a dark screen is swallowed, so nobody presses a button they cannot see.

Left as they are: a program that already runs as the screen's user can hear what the screen itself plays; anyone at the
keyboard can switch the layout, which the keys allow as well.

Changed on 2026-12-25 (ADR 0087): a wake that failed is tried again, any key wakes also when `swayidle` is gone, and the list of dark
screens goes only when one is really on.
