<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0033 — Reaching the archive away from home: an iroh tunnel inside the app

- **Status:** proposed 2026-12-01 (owner approved the plan; needs code review:
  pairing, firewall, nginx, a new service)
- **Date:** 2026-12-01
- **Spec reference:** overview ("no access from outside the home network" in
  v1), block 9 (out of scope: relay client), `docs/spec/future.md` (relay and
  remote access); ADRs 0015, 0017, 0031; plan `docs/plans/remote-access.md`

## Context

Phones reach the archive only on the home network (nginx on 443, open to
private addresses only). The owner approved remote access on 2026-11-15/16:
a tunnel hidden inside the ALPArchive app, built on iroh, through a relay we
run (a family may run its own), off by default. This is a deliberate
exception to the spec's v1 scope, recorded here. Trial step 1
(`spikes/iroh-tunnel`, iroh 1.4.1) showed: dialling by public key works
directly and through our own `iroh-relay`; unapproved keys are refused; a
key removed from the list while connected **stays connected** unless the
server closes it.

Constraints: the project never holds a user's key; no inbound ports on the
router and no UPnP (spec overview); the two locks at the door stay (the
pinned server identity K_id and the phone's own certificate, ADR 0017);
iroh pulls about 320 crates, so it must not run as root or inside alpd.

## Options considered

1. **Official Tailscale app or WireGuard next to ours.** No code, but a
   second app and account per family, takes the phone's only VPN slot. Kept
   as an Advanced option only (remote-access plan).
2. **Tailscale embedded (tsnet) with Headscale.** A control server that
   decides who joins each family's network, a Go toolchain in the app.
   Rejected for the default.
3. **iroh embedded on both ends, dial by key, our relay only forwards
   encrypted packets.** No accounts, no control server. Chosen.

## Decision

### On the phone: one name, one local door

1. The app's server address is always `https://alparchive.local` (the
   server certificate names it, ADR 0017/0031). The app never asks DNS or
   mDNS for it.
2. A small Rust library in the app (iroh 1.4.1, same pin as the server)
   runs a local proxy on `127.0.0.1:<random port>`. The app's HTTP client
   and the process's default `ProxySelector` send **only**
   `alparchive.local:443` to it; everything else goes direct. The proxy
   accepts only `CONNECT alparchive.local:443`; anything else gets 403 and
   is closed. Another app on the phone could use this door too, but it
   reaches only the home's TLS door (at home, where it could reach it
   anyway) or the tunnel door, which demands this phone's certificate,
   whose key cannot leave the phone's keystore. No proxy password: Android's
   HttpURLConnection users (downloads, the home-screen widget) could not
   send one reliably.
3. For each connection the proxy tries the home addresses it was given
   (plain TCP to port 443, 1.5 s, last good address first); if none
   answers and the tunnel is known, it opens one stream through iroh to the
   home's tunnel id. When the phone's network changes, the app tells the
   proxy and drops its pooled connections.
4. TLS runs between the app and nginx inside that byte stream: the pinned
   K_id check and the device certificate are unchanged. The proxy and the
   relay see only encrypted bytes.

### On the server: `alp-tunnel`

5. A separate program, own Cargo workspace (`tunnel/`, own lockfile and
   licence check), never linked into alpd. Runs as the system user
   `alp-tunnel` (fixed uid/gid 58414) with no capabilities, under
   `alp-tunnel.service` (hardened like `alp-terminal.service`). It can read
   only `/run/alp/tunnel/` and reach only the tunnel door.
6. **Tunnel door: nginx on `127.0.0.1:8414`**, a second server block with
   the same certificate: the device certificate is always required
   (`ssl_verify_client on` plus the device allowlist), whatever the home
   network's compatibility mode; no pairing routes, no identity route
   rewrites (the identity document stays readable so the phone can refresh
   it); connection limits keyed by the device certificate's serial (all
   tunnelled phones arrive from 127.0.0.1). nftables drops 8414 from the
   network like 8411–8413.
7. **Keys.** The home's tunnel key (an Ed25519 key, the iroh secret key's
   seed) is made by `alp-live-tls` with OpenSSL, like K_id, and kept in the
   encrypted index next to it (`/var/lib/alp-index/alp/tls/tunnel.key`,
   0600 root). alpd copies its 32-byte seed to `/run/alp/tunnel/home.key`
   (0640 root:alp-tunnel) only while the switch is on; the directory and
   the approved list are read-only to the service, which writes only its
   status (`/run/alp-tunnel/status.json`, its own runtime directory). Unprotected sticks (ADR 0016 levels 1, 2) keep it
   in the plain index, with the other UNPROTECTED warnings.
8. **Approved phones.** alpd writes `/run/alp/tunnel/allow` (one tunnel id
   per line) from the device register, with nginx's allowlist: every device
   that is not revoked and has a `tunnel_id`. On every change alpd runs
   `systemctl try-reload-or-restart alp-tunnel` (SIGHUP when it runs); alp-tunnel re-reads the list and **closes the open
   connections of every id no longer on it** (test: within 10 s). An empty
   or missing list lets nobody in.
9. **Network.** iroh with `presets::Minimal` and `RelayMode::Custom(<the
   family's relay>)`: no public n0 relays, no n0 DNS discovery, no port
   mapping (no UPnP, NAT-PMP or PCP). One fixed UDP port, **8415**, which
   nftables accepts from private source ranges only, so a phone at home can
   take the direct path; away from home iroh punches through the router
   from the inside or uses the relay. Output stays open (alpha).
10. **Off by default.** One switch, "Reach my archive away from home", in
    Settings. It needs a relay address; the default relay is ours (address
    to be decided, DECISION 1), and Settings > Advanced takes a family's own
    `iroh-relay` address. The switch is a pref on the stick (not secret);
    the relay address is kept in the index (`tls/tunnel.relay`) because it
    is signed into the identity (§13); the key is in the index.
11. **Status.** alp-tunnel writes `/run/alp-tunnel/status.json`
    (`{state: starting|online|relay_unreachable, relay_connected, phones}`,
    counts only, no ids or addresses) at most every 5 s; alpd shows it.

### Pairing carries the tunnel details (extends ADR 0017)

Tunnel ids are iroh endpoint ids (Ed25519 public keys) written as 64
lower-case hex characters, as iroh prints them.

12. **QR:** `alparchive://pair?…` gains `tid=<home tunnel id>` and,
    when a relay is set, `r=<relay URL, %-encoded, https only>`.
13. **Identity document** gains `tunnel: {id, relay, seq, sig}`, where
    `sig` is K_id's Ed25519 signature (base64) over
    `"alparchive-tunnel-v1\n<K_id>\n<id>\n<relay>\n<seq>\n"` (`<K_id>` as in
    the CA endorsement, `relay` empty when none), made by `alp-live-tls`.
    `seq` starts at 1 and grows with every change of relay or key; a phone keeps the highest `seq` it has seen and refuses a lower
    one. `v` stays 1 (additive).
14. **Pair request** gains `tunnel_id` (optional: older apps do not send
    it). The phone makes its own iroh key at pairing; it never leaves the
    phone (stored encrypted with an Android Keystore AES key). The register
    entry stores `tunnel_id`; it is signed into the register's chain like
    every other field, so revoking a phone revokes its tunnel.
15. **Refresh.** Whenever the app reaches the home on the home network it
    re-reads the identity document and takes a newer, correctly signed
    `tunnel` (new relay, new key). A phone paired before this change, or
    without `tunnel_id`, re-pairs once to use remote access (alpha).

## Evidence

- Trial step 1 results: `docs/plans/remote-access.md` (2026-11-16).
- iroh 1.4.1 and iroh-relay 1.4.1, MIT OR Apache-2.0 (crates.io). VERIFY at
  build: the exact API names for disabling port mapping, and the licences of
  the full dependency tree (`cargo deny` in `tunnel/`).
- Certificate SAN and name constraints contain `alparchive.local`:
  `image/extra/usr/lib/alp/alp-live-tls` (ADR 0031).
- App network paths (Dart API, uploads in foreground and background, images,
  video, websocket all share one OkHttp client; HttpURLConnection users take
  the default ProxySelector): Alparchive-mobile review of 2026-12-01.
- Not verified yet: static musl build of iroh; Kotlin/JNI loading on a real
  phone, battery and background behaviour; how often paths are direct.

## Consequences

- One server name for the phone at home and away; a changed home address no
  longer breaks a paired phone.
- A break-in through iroh reaches only the tunnel door, which always demands
  a paired phone's certificate.
- New dependency tree (separate workspace) with licences not on alpd's list
  (ISC, BSD-3-Clause; possibly CDLA-Permissive-2.0); allowed in
  `tunnel/deny.toml` only, with reasons (owner decision 10 in
  `docs/DECISIONS-NEEDED.md`).
- Every tunnelled phone shares the address 127.0.0.1 in Immich's logs and
  rate limits; nginx limits by certificate on the tunnel door.
- Revisit: relay service and pricing (DECISION 2 of the plan), iOS, an
  in-place tunnel-id upgrade for already paired phones instead of re-pairing.
