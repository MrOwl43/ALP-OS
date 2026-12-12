<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0039 — The console API on Unix sockets

- **Status:** Accepted 2026-12-12.
- **Date:** 2026-12-12

## Context

The console API listened on loopback TCP 8411 and trusted browser headers (Host, Origin, Content-Type), which any
local program can set. The access control must be something a local program cannot forge: file permissions.

## Decision

- alpd listens on two Unix sockets in `/run/alp/api/` (folder 0711, root: traverse only; the sockets' modes keep others
  out, because connecting needs write permission):
  - `console.sock`, 0660, group `alp-kiosk` (the user of the native screen): the full API and the UI files.
  - `phone.sock`, 0660, group `www-data` (nginx): only `pair/v1/request`, `pair/v1/status` and `gallery/gate`. Every
    other path answers 404 before the handler. The list is one small pure function, `console::phone_allows`.
- nginx reaches alpd with `proxy_pass http://unix:/run/alp/api/phone.sock:...`; the screen (`alp-screen`), `alpctl`'s
  health check and the VM tests use `console.sock`.
- The Host, Origin and Content-Type checks stay (the web console in development) but are no longer the boundary.
- Loopback TCP exists only when `ALP_CONSOLE_TCP=127.0.0.1:PORT` is set (a loopback address, else alpd refuses to
  start): development and the mock. No unit of the installed version sets it. The frozen Live line keeps its Chromium
  kiosk, a browser that cannot use a Unix socket, so only that profile's drop-in
  (`image/mkosi.profiles/live/extra/.../alpd.service.d/console-tcp.conf`) sets it to `127.0.0.1:8411`.
- Port 8411 stays in the firewall's local-only list (harmless; the Live line uses it).

## Who can reach what

```text
                       /run/alp/api/ (0711, root)
                      +----------------------------------------------+
  alp-screen -------->| console.sock  0660 alp-kiosk   full API + UI |
  (user alp-kiosk,    |                                              |
   root tools)        |                                    alpd      |
                      |                                              |
  nginx ------------->| phone.sock    0660 www-data    3 routes only |
  (user www-data)     |   pair/v1/request, pair/v1/status,           |
                      |   gallery/gate  (anything else: 404)         |
                      +----------------------------------------------+

  Terminal (alp-term) and the photo service's users: no permission on
  either socket, so they cannot connect.
```

## Consequences

- The Terminal user and the photo service's users cannot connect to either socket (tested in T-TERM-01).
- Tests use `curl --unix-socket /run/alp/api/console.sock` with the usual `http://127.0.0.1:8411/...` URL.
- The installed version closes the TCP console; the Live line is frozen and keeps it.
