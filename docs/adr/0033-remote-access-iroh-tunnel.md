<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0033 — Reaching the archive away from home: an iroh tunnel inside the app

- **Status:** proposed 2026-12-01 (owner approved the plan; code review round 1
  done 2026-12-01, fixes applied; round 2 checked the fixes: no blocker,
  see "Review round 2")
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
(`spikes/iroh-tunnel`, iroh 1.4.1; in git history up to 0.3.6) showed: dialling by public key works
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
   send one reliably. Corrected 2026-12-23: Download and Share
   (background_downloader) never ask the `ProxySelector`, so they did not
   work away from home. The app now writes the proxy's port into that
   plugin's own proxy setting at every start and change, and only when every
   server address of the app is `alparchive.local`.
3. For each connection the proxy tries the home addresses it was given
   (plain TCP to port 443, all at once, the first to answer within 1.5 s
   wins); if none answers and the tunnel is known, it opens one stream
   through iroh to the home's tunnel id, and goes straight to the tunnel for
   60 s or until the network changes. When the app's TLS check fails on a
   home-network connection (another machine answers at the home's address,
   e.g. on a friend's network), the app tells the proxy, which then uses the
   tunnel. When the phone's network changes, the app tells the proxy and
   drops its pooled connections. If the library cannot load or start, the
   app connects to the stored home addresses directly (home network only).
4. TLS runs between the app and nginx inside that byte stream: the pinned
   K_id check and the device certificate are unchanged. The proxy and the
   relay see only encrypted bytes.

### On the server: `alp-tunnel`

5. A separate program, own Cargo workspace (`tunnel/`, own lockfile and
   licence check), never linked into alpd. Runs as the system user
   `alp-tunnel` (fixed uid/gid 58414) with no capabilities, under
   `alp-tunnel.service` (hardened like `alp-terminal.service`). It can read
   only `/run/alp/tunnel/` (and the DNS stub's `stub-resolv.conf`). On this
   computer nftables lets it open only the tunnel door (127.0.0.1:8414) and
   the DNS stub (127.0.0.53:53); every other new connection over loopback or
   to this computer's own addresses is rejected (review B1).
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
   mapping (no UPnP, NAT-PMP or PCP: built without iroh's `portmapper`
   feature). Names are looked up through the system's own DNS only, never
   iroh's public fallback resolvers (spec rule 9; on the phone the app hands
   iroh its context so Android's DNS servers can be read). One fixed UDP
   port, **8415**, on IPv4 and IPv6 (IPv4 alone when the computer has no
   IPv6), which nftables accepts from private source ranges only, so a phone
   at home can take the direct path; away from home iroh punches through the
   router from the inside or uses the relay. Outgoing traffic to the internet
   stays open (alpha); locally see §5.
10. **Off by default.** One switch, "Reach my archive away from home", in
    Settings; every request that turns it on or changes the relay
    carries the ALP password, which alpd checks itself (§18). It needs a relay address; the default relay is ours (address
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
16. **The same phone paired again** (found on the first real phone,
    2026-12-05: three failed tries left three dead entries that looked
    the same as the working one). The pair request gains `phone_ref`
    (optional): SHA-256 of `"alparchive-phone-ref-v1\n<K_id, 64 hex>\n<ANDROID_ID, lower case>"`
    in lower-case hex. ANDROID_ID is Android's code for this app on this
    phone (same app signing key, same user), kept when the app is
    installed again; mixed with K_id it means nothing to another home or
    app. The register entry stores it (signed, never shown). Approving a
    request whose `phone_ref` a listed phone already has removes that
    entry the way Disconnect does; the approval page says so first
    (`pending[].again`). A phone without `phone_ref` (older app) is never
    matched: no guessing by name or model, which two family members' phones
    can share.

17. **One phone, one row** (field report 0.2.89, owner decision
    2026-12-14). A paired phone showed twice in Settings > Phones: its
    pairing and its photo-service sign-in, with fewer details. The sign-in
    now carries the pairing: on every request to the photo service nginx
    sets `deviceModel` (which the photo service keeps as the session's name
    at sign-in; Immich v3.3.3 `getUserAgentDetails`) to the model the app
    sent plus ` #alp-<certificate serial>` when the request carries a
    certificate on the device allowlist, and drops a sent model that already
    holds `#alp-` (also on port 80, which never adds one). The tag is the
    serial nginx verified, not anything the app claims, and no secret (the
    serial is in the certificate and on the console). One way around it
    stays: a signed-in client of the family account can make a session
    with any name through the photo service's `POST /api/sessions` (the app
    uses it for casting, so it is not refused). That only marks a pairing
    "connected" on the Phones page and ends the setup phone step; it opens
    nothing, and only the family's own devices hold that account. T-REMOTE-01
    checks the tag (door, 443, a sent tag, port 80). alpd links each sign-in to
    the listed pairing with that serial (`pairing.devices[].connected`,
    `last_seen`; `phone.devices[].pairing`); the Phones page shows one row
    per paired phone and the other sign-ins (the Immich app in
    compatibility mode, or a phone that signed in before this change)
    labelled "Not paired with the ALPArchive app". A phone counts as paired
    (`phone.paired`, the setup phone step) only when fully connected: a
    pairing and a sign-in. Removing a paired phone also signs its sign-ins
    out, also when a phone pairing again replaces its old entry (§16). The
    tag is set by the home rather than the app, so the app needs no change
    for it. Migration: the photo service names a session only at sign-in,
    so a phone signed in before this change shows twice (its pairing,
    waiting for a sign-in, and an unpaired sign-in) until it signs out and
    in again; the pairing row says so. Signing out removes the old session,
    so the phone is one row after that. The app therefore
    asks for one new sign-in after its update (owner decision 2026-12-22,
    open to change): once, at an app start, only when the home answers and
    names the current session without a tag, and the sign-in page says why.
    It ends the session the way an expired one ends, so the pairing, the
    backup setting and the chosen albums stay; the backup goes on and the
    albums are linked again by name right after the sign-in. Any sign-in
    with the new app settles it, also at a home too old to tag, where the
    phone is not asked again: update the home before the app.
18. **No re-pairing for a relay set later** (field report 0.2.89). Every
    phone paired with the remote-access app sends its tunnel id, whether
    remote access is on or not (the QR always carries `tid`: `alp-live-tls`
    makes the tunnel key at once), so its register entry has `remote`.
    What forced pairing again was the app: it never ran the identity
    refresh of §15. It now does at start and when it comes back to the
    front (at most every 10 minutes; at home it takes the newer signed
    relay). Only phones paired without a tunnel id (an older app) must be
    removed and paired again; turning remote access on says so only then.
    The pairing page of the ALPArchive app (after choosing that app)
    offers the switch and the relay under Advanced, and makes a new code
    once a change is saved (owner, 2026-12-30; before that the setup
    phone step had them). Turning it on and every relay change (also while off: the relay is
    signed into what phones trust) need the ALP-OS Password.

### Speed and reliability (field report 0.2.89)

Remote uploads were slow and often failed (videos always). Measured end to
end on one machine (phone door from the app -> iroh-relay in dev mode ->
alp-tunnel -> the image's nginx tunnel door -> a stand-in photo service),
the causes found and fixed:

- The tunnel door allowed 16 requests at once per phone; the app sends up
  to 64 (3 uploads plus thumbnails). The rest got 503. Now 64, as one
  address gets on the home network.
- alp-tunnel never told nginx that a phone's stream had ended. An upload
  the app gave up on kept its nginx connection (and a connection slot)
  for up to 10 minutes (`client_body_timeout`), so a few failed uploads
  blocked the next ones. alp-tunnel now closes its side towards nginx when
  the phone's side ends.
- The phone's door held the tunnel lock while opening a stream, and after
  a failed connect every waiting request tried again for 20 s, one after
  the other. Streams now open without the lock, and requests that waited
  for a failed try answer at once.

Measured (2026-12-14, Docker on an Apple M-series Mac; "mobile" = 30 ms
delay, 0.3% loss, 40 Mbit/s on the tunnel's traffic):

| run | 500 MB alone | 500 MB + 24 small at once | after 20 given-up uploads |
|---|---|---|---|
| before, clean, direct | 2.5 s | 7 of 24 refused | 4 of 20 refused, 14 stuck connections |
| after, clean, direct | 2.5 s | all 25 ok | all ok, 0 stuck |
| before, mobile, direct | 494 s (8.5 Mbit/s) | the 500 MB refused, 10 of 24 failed | 4 of 20 refused |
| after, mobile, direct | 436 s (9.6 Mbit/s) | all 25 ok | all ok, 0 stuck |
| before, mobile, relay | 239 s (17.5 Mbit/s) | 8 of 24 refused | 4 of 20 refused |
| after, mobile, relay | 236 s (17.8 Mbit/s) | all 25 ok | all ok |

QUIC's congestion control stays the default (Cubic), on the phone too (owner
decision 2026-12-23; BBRv3 was on trial from 2026-12-22). On a lossy link
Cubic uses a quarter of the bandwidth on the direct path (the relay's TCP
hides the loss from QUIC, so the relay path is faster); BBRv3 gave 15.6
instead of 9.6 Mbit/s there (relay unchanged, 17.0). But with a busy
processor BBRv3 got stuck: six uploads of 5 MB over a 16 Mbit/s link with
50 ms round trip were not done after 70 s, twice; with Cubic they took 16 s,
twice (arm64 Linux, 2 CPUs, 4 busy loops). A phone that prepares photos for
backup is busy too. noq marks BBRv3 experimental; the cause was not found.

### Key handling

The home's tunnel key is made by `alp-live-tls` with OpenSSL, as K_id is; alpd
only copies its 32-byte seed to `/run/alp/tunnel/home.key` (checked to be
exactly an Ed25519 PKCS#8 v1 key, buffers wiped). This is the same exception
to spec rule 6 that K_id's signing in `pairing.rs` already takes: no new
cryptography, OpenSSL does the key work. On the phone the seed is sealed at
rest (AndroidKeyStore AES-GCM) but is in plain memory while the app runs
(passed to the library as JSON); a key that cannot be opened is never
replaced silently: remote access stays off until the phone pairs again.

### Owner decisions

- Decision 10 (2026-12-01): yes. The 11 dependencies under ISC,
  BSD-2/3-Clause, Zlib and CDLA-Permissive-2.0 are allowed for the tunnel
  code only, each named in `tunnel/deny.toml` and the app's
  `mobile/alparchive/tunnel/deny.toml`.
- Decision 11 (relay host): still open.

### Review round 1 (2026-12-01)

Blockers fixed: alp-tunnel's local reach (nftables output rule, §5);
DNS without public fallback and the stub visible in the sandbox (§9);
T-REMOTE-01 (`tests/ci/t-remote-01.sh`, CI job `tunnel`). Should-fix done:
the tunnel block is signed before its number is written and signed again
when it does not match; a newly approved phone reloads the tunnel; the
server checks the password (§10); the seed is read exactly; test switches
only with the cargo feature `test-switches`; the phone's key is never
replaced silently; a failed TLS check on the home path switches to the
tunnel (§3); no panic crosses into the app and a missing library falls
back to the home network; the tunnel number is kept per home; a malformed
tunnel block means no remote access instead of a failed pairing; licence
and advisory checks and a pinned rustup for the app's library. Notes taken:
duplicate tunnel ids are not registered twice; separate TLS session cache
for the door; failed starts back off (1 to 30 minutes).

### Review round 2 (2026-12-01)

All round-1 blockers and should-fix items checked as fixed (T-REMOTE-01 run
again end to end; the firewall rules loaded and tried as uid 58414: only
127.0.0.1:8414 and the DNS stub answer, IPv6 loopback and the computer's own
addresses are refused). Verdict: merge. Notes kept as follow-ups:
a duplicate phone tunnel id pairs the phone without remote access and says so
only in alpd's log (show it on the phone's row); without the app's door,
HttpURLConnection users look the name up through the system resolver (TLS
and K_id still protect them); any TLS error on the home path, not only a
wrong certificate, sends traffic to the tunnel for 60 s; T-REMOTE-01 does not
run the real firewall rules or the unit (static check only in CI).

## Evidence

- Trial step 1 results: `docs/plans/remote-access.md` (2026-11-16).
- iroh 1.4.1 and iroh-relay 1.4.1, MIT OR Apache-2.0 (crates.io). VERIFY at
  build: the exact API names for disabling port mapping, and the licences of
  the full dependency tree (`cargo deny` in `tunnel/`).
- Certificate SAN and name constraints contain `alparchive.local`:
  `image/extra/usr/lib/alp/alp-live-tls` (ADR 0031).
- App network paths (Dart API, uploads in foreground and background, images,
  video, websocket all share one OkHttp client; the home-screen widget takes
  the default ProxySelector): Alparchive-mobile review of 2026-12-01. That
  review wrongly counted downloads with the widget: background_downloader
  9.5.6 opens each connection with its own proxy setting or `NO_PROXY`
  (`TaskRunner.kt`, read 2026-12-23).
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

## Update 2026-12-16 (0.2.92 test): turning it on needs a checked relay

- Flow on the screen and in the web console: switch on > ALP-OS Password >
  relay address > "Check Relay" (or Enter) > the check mark turns it on, only
  for the address that passed. Empty or wrong: "Relay address invalid, try
  again."; five wrong ones switch it back off and the password is asked again.
- "Check Relay" is `POST live/tunnel/check {relay, password}`: alpd runs
  `alp-tunnel --check-relay` as the user alp-tunnel. It makes the real iroh relay
  connection (TLS, websocket upgrade, client handshake, throwaway key, random UDP
  port) and passes only when the relay accepts it within 10 s: the strictest check
  the tunnel client can do. No new protocol. `POST tunnel` refuses a new relay
  that did not pass in the last 15 minutes (`tunnel.not_checked`).
- The relay address is also kept in `prefs.json` (not secret), and `status` never
  reads "off" while the switch is on (`locked`, `no_relay`, `relay_unreachable`,
  `starting`), so after a restart the screen shows the switch, the address and an
  honest text before the archive is unlocked.

## Update 2026-12-21 (0.2.93 test): remote uploads stalled; what the logs show

- Phone log (local time = UTC+2): every upload through the tunnel hit OkHttp's
  60 s timeout with no response (`SocketTimeoutException: timeout`, a
  5 MB photo as well as a video), the resend did the same, then
  `unexpected end of stream`. Home log: no 413, 408, 502 or 503; three
  `POST /api/assets 400` from 127.0.0.1 at 16:36:39 UTC, after 153, 243 and
  310 s, all ending in the same second. nginx logs 400 when the client side
  closes before the body is complete, so those streams were still open and
  unfinished minutes after the phone had given up (60 s), while the
  websocket on the same tunnel stayed up. The size and timeout settings of
  the door are not the cause; the upload stream stopped moving while the
  tunnel connection lived.
- T-REMOTE-01 now sends 50 MB through the relay and the real tunnel door
  (answer checked by SHA-256), keeps small requests going meanwhile, drops an
  upload half way and checks that the abandoned stream ends at the photo
  service and that the resend arrives whole. It passes (so the home side
  handles large bodies; the stall needs a real network path to reproduce).
- alp-tunnel now logs, for a stream that lived 30 s or more or ended with an
  error, its byte counts each way, how each direction ended and the path
  (direct or relay). The next report from a failing phone shows where the
  bytes stopped. Counts and words, plus the phone's short id: the first 10
  characters of its public endpoint id, the same tag the "connected" and
  "disconnected" lines already carry (public, not a secret; never an IP
  address or the full id).

## Update 2026-12-21 (0.2.93 test, part 2): the direct path over mobile data

Owner's answers: test relay, the phone's Connection row said DIRECT, phone on
mobile data, latest app. Checked in the pinned crates (iroh 1.4.1, noq 1.4.0):
QUIC starts at 1200 bytes and searches up to 1452 with black-hole detection
on (reset to 1200 after loss, retry after 60 s); iroh pings every 5 s and
drops a direct path that is idle for 15 s (the relay path stays); we set none
of this. `tests/ci/t-remote-02.sh` (Docker, needs NET_ADMIN) drops UDP on the
direct path: (big) every packet above 1300 bytes from the start, (midway) all
direct packets 2 s into the upload. A 10 MB upload at 1 MB/s (10 s) arrived
whole in 20 s and 26 s: one stall of 10 to 16 s, then recovery, never the
minutes seen in the field. So a pure MTU black hole or a dead direct path is
handled by iroh and is not the cause. Not found: a reproduction of the
field stall. Open candidates: a mobile path that stays "alive" for pings
but loses or throttles bulk data; the QUIC controller (Cubic) on a lossy,
bufferbloated uplink (NewReno measured the same, BBR3 worse, in a crude
netem harness, so no controller change is justified); the phone's path
changing without migration. The 0.2.93 slow-stream log line on the home side
(path word, bytes each way) is the next evidence.

## Update 2026-12-23: the upload stall on a slow uplink, reproduced and fixed

At 1 Mbit/s, five uploads of 5 MB at once timed out after 60 s, all ten tries:
the app counted data as sent that still waited on the phone (its socket to the
door, megabytes per upload, and QUIC's 10 MB send window), and an upload it
gave up on went on next to its second try. In the app now (`proxy.rs`,
`network.repository.dart`): a 32 KB receive buffer and a 1400-byte segment size
on the door's listener, a send window of 1 MB for the whole connection (80
Mbit/s at 100 ms), a reset 500 ms after the app closed its connection, 5
minutes for the answer to an upload (60 s for all else), and a home on the home
network that falls silent is given up after 60 s. After: all five arrived at
the first try, in 256 s. The cost: small requests during a backup on a 1 Mbit/s
uplink take 0.2 to 1.4 s instead of 0.1. Not tried on a real phone yet.
