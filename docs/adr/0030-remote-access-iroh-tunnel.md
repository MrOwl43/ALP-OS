<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0030 — Remote access: an iroh tunnel inside the ALPArchive app, through a relay, behind a strict door

- **Status:** accepted (owner, 2026-11-30); built after 0.2.8 is stable, target: beta
- **Date:** 2026-11-30
- **Spec reference:** block 9; ADR 0017 (device trust and pairing); `docs/plans/remote-access.md`

## Context

Families want to reach their archive away from home (upload from mobile
data, browse the gallery) without opening a router port, creating an
account, or installing a VPN app. Trial step 1 (`spikes/iroh-tunnel`, iroh
1.4.1) showed iroh does what the design needs in about 120 lines. A
networking review and a security red-team (2026-11-28) compared iroh with
WireGuard + Headscale, the Tailscale app, NetBird, ZeroTier, Nebula,
Cloudflare Tunnel and a port forward with a public certificate.

Facts that shaped the decision (checked 2026-11-28):

- iroh 1.0 (2026-06-15); wire protocol stable within 1.x; a new minor every
  3 to 4 weeks, and patches only for the newest minor
  (https://docs.iroh.computer/about/release-policy).
- iroh opens router ports by itself (UPnP, NAT-PMP, PCP) unless told not to
  (https://docs.iroh.computer/configuring-networks); its default discovery
  publishes signed address records on n0's DNS
  (https://docs.iroh.computer/concepts/discovery).
- The Kotlin binding on Android must be built from source with the NDK
  (https://docs.iroh.computer/languages/kotlin).
- n0's public relays are for "development and hobby use only"
  (https://docs.iroh.computer/iroh-services/relays/public).
- Embedding the Tailscale engine in an Android app without VpnService does
  not work today (`tsnet_flutter`: Android "Local only (WIP)").
- Cloudflare's free plans forbid video through a Tunnel; a port forward
  puts Immich on the internet, which Immich's own guide warns against.

Red-team findings against today's code:

- nginx 443 uses `ssl_verify_client optional` and, in the default
  compatibility mode (ADR 0017), accepts clients with no device
  certificate. A tunnel landing there would make "two locks" one lock.
- Postgres, Valkey, Immich and alpd trust loopback; a break-in into a
  tunnel program on loopback could reach them.
- Through a local forwarder every remote phone looks like 127.0.0.1 to
  nginx's limits and logs.
- A stolen or old phone becomes able to open the library from anywhere,
  while its owner is usually away from the server screen.

## Decision

1. **Approach.** Remote access is a QUIC tunnel (iroh) inside the
   ALPArchive app. The phone dials the server by its iroh key; the existing
   TLS with the pinned server identity and the phone's device certificate
   run unchanged inside the tunnel. Off by default. No router port, no
   account, no VPN app. Stock Immich apps get no remote access.
2. **Home server: `alp-tunnel`.** A separate small program, never linked
   into alpd. Own system user, systemd sandbox, and nftables rules by uid:
   it may open no connection on loopback except the strict nginx door, and
   no TCP to the home network. iroh pinned to one exact version; port
   mapping off; discovery (DNS, pkarr, DHT, mDNS) off; no 0-RTT; one
   protocol name; forward target fixed (no CONNECT or target header);
   admission by the approved phone list before any byte is forwarded,
   failing closed; stream and connection caps per phone; revocation closes
   a phone's connections within 10 seconds; logs carry short ids, never
   keys or tokens.
3. **Strict nginx door.** A separate server block on a unix socket, only
   for tunnel traffic: `ssl_verify_client on`, the device allow list on
   every location, the same delete guard, no pairing routes, no identity
   document, no `/`, no share routes, independent of compatibility mode.
   alp-tunnel passes the phone's tunnel id (PROXY protocol v2) so limits
   and logs work per phone.
4. **Pairing and keys.** Pairing stays at home. The phone's tunnel id is
   sent in the same token-bound pairing request and stored in the same
   signed register entry as its certificate; one revoke removes both. The
   server's tunnel key is separate from K_id and endorsed by it with a
   domain-separated, versioned statement that also carries the relay list:
   `alparchive-tunnel-endorsement-v1\n<K_id>\n<server_iroh_id>\n<relays>\n<seq>\n`.
   Phones refuse a lower `seq` or an unsigned relay change, and accept only
   the v2 CA endorsement.
5. **Stolen phones.** Remote access is allowed per phone on the server
   screen. A phone's remote right expires after 30 days without a visit to
   the home network. An admin phone may revoke another phone and switch
   remote access off from away; switching it on and approving phones happen
   only on the server screen, with the password. The screen shows active
   remote sessions and "last seen away".
6. **Relay.** Plain upstream `iroh-relay`, pinned, never auto-updated, with
   token or allow-list access, rate limits and no per-connection logs. The
   beta relay runs on a free cloud server (Oracle Cloud Always Free, owner
   decision 2026-11-28) and must stay easy to move. A family can enter its
   own relay under Advanced, and a "direct only" mode needs no relay at
   all. n0's public relays only for the first phone trial with consenting
   testers.
7. **Less relay traffic.** By default big uploads (videos, backlog) wait for
   the home network or a direct path; over a relay the app sends photos and
   browsing.
8. **Not in the beta:** sharing with people outside the family, any public
   web route, remote access for stock Immich apps.

## Consequences

- No internet-facing port; nobody but the home server decides who enters;
  relay operators see IP addresses, times and volumes, never content.
- A permanent upkeep cost: a monthly, staged iroh update (relay, then
  server, then app) and a source build of the Android binding.
- iroh is young and has no published third-party audit; the strict door
  and the sandbox are what make an iroh bug survivable.
- If the project's relay disappears, the home network, direct mode and a
  family's own relay keep working.
- Plan B, if the phone trial fails on Android (background upload, battery,
  app size, reproducible build): the same server side with WireGuard in
  the app.

## Tests (to be written with the code)

T-RA-01 to T-RA-17: a tunnel peer without a device certificate gets no HTTP
byte, with compatibility mode on; pairing and identity routes are absent
through the tunnel; alp-tunnel cannot reach 5432, 6379, 2283, 8411, 8412 or
a home-network host; a non-approved id reaches nginx with zero bytes; an
empty or broken list refuses everyone; revocation closes connections within
10 seconds; per-phone opt-in and 30-day expiry; admin remote revoke and
switch-off, no remote switch-on; no port mapping on a UPnP router stand-in
and no packets to discovery services; switch off means no socket and no
relay traffic; tampered relay list or lower `seq` refused; inner pin still
enforced; per-phone limits; the switch survives update and rollback; no
secrets in logs, key file mode 0600; the full flow with a family-run relay;
pinned dependencies; no port open to non-home sources.
