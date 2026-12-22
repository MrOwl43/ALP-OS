<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# ui/ — web UI and screen texts

ALP-OS has two interfaces on the server's own screen:

- the **native screen**, `crates/alp-screen` (GTK 4, ADR 0028), used by the current image;
- the **web UI** in `ui/live/`, used by the Live image (frozen at 0.2.7), in a browser in
  kiosk mode.

Both read their words from the same file, `ui/live/i18n/en.json`, and use the same API and
error codes. User-facing text belongs in that file, and layouts must work right-to-left.
The web pages for a browser on the home network and for a phone (spec Section 2.2) are not built.

## ui/live/ (Live setup assistant, kiosk)

Static HTML, CSS and plain JavaScript. No build step, no framework, no CDN, no web
fonts: the kiosk is offline. Open `ui/live/index.html` through any static server
(it fetches `i18n/en.json`). On the Live image `alpd` serves it on 127.0.0.1:8411.

- `app.js` screens and routing; `api.js` the only place that knows the API shapes;
  `mock.js` fake API for `?mock=1`, left out of the image (extra: `&danger=trash|delete|chain|forget|reset1|reset2|reset3&slide=0.5` (warning screens), `&view=spec|phone|...`, `&screen=home-empty|where-blocked|disks|admin|network-up|welcome|welcome-fail|password|network|where|where-empty|progress|phone|recovery|done|unlock|unlock-wait|lock|lock-warn|home|home-warn|home-full|home-starting|home-missing|settings|settings-chain|chain-seed|chain-join|confirm|saver`,
  `&fail=wifi|archive|prepare|chain|needpw|unlock|wait|reset|off`, `&theme=dark`, `&dir=rtl`, `&fast=1`).
- All user-facing text is in `i18n/en.json` (`{name}` placeholders). Add `xx.json` for another language.
- Layout uses logical CSS properties; set `dir` on `<html>` for right-to-left.
- Fonts (system, must be in the image): `fonts-noto-core` (Noto Sans) first, then `fonts-dejavu-core` (DejaVu Sans, DejaVu Sans Mono).
- QR codes are server-provided SVG, shown through `<img src="data:...">` so scripts in them never run. No QR library is vendored.
- Keys: Enter = primary button, Esc = Back, 1-9 pick the n-th choice, arrow keys move in lists. Touch and mouse work the same.

Screens (setup, in order): welcome + hardware check, network, admin password, backup disk
(plug in, choose, size, create; reopen an old archive with its recovery key), phone (certificate
first, then address + family password), recovery key, all set. Everyday: lock screen (non-sensitive
status), sign in, home, settings (phones, recovery key, sync chain, photo frame, network, switch
off), password-again page for deleting and emptying the trash (`?view=confirm&reason=delete|trash`),
idle lock after `console.idle_lock_seconds`, optional photo-frame screensaver (off by default,
stored in the browser as `alp.ui.prefs`). Demo: `&idle=5` locks after 5 seconds in the mock.

Top bar on every screen (skip setup, network, power), skippable steps with reminders on home,
Settings > Disks, and screensaver scenes in `live/screensaver/`: see `docs/plans/live-ux.md`.
