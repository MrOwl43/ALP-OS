<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0017 — Device trust and pairing: pin the server's identity key, QR plus on-screen approval

- **Status:** accepted (owner approved the 0.2.4 scope, 2026-10-30); not implemented yet
- **Date:** 2026-10-30
- **Spec reference:** block 7 (pairing; this ADR replaces its SPAKE2 step),
  block 8; ADR 0015 (Immich, the per-device CA), ADR 0016 (protection levels)
- **Research:** the device-trust research for 0.2.4 (project notes, not in the repository)
  and its English appendices A (connectivity) and B (security), with sources

## Context

Phones reach the home server over HTTPS on the LAN. Today (ADR 0015) the
device makes its own name-constrained CA and the user installs it on each
phone; the Immich app then trusts it as a user CA. That works poorly (the
owner's Pixel says "server unreachable", iOS needs a hidden trust switch) and
teaches people to install certificates. The owner ruled out plain HTTP.

Findings that decide it (research §3):

- The official Immich app trusts user-installed CAs since 2.5.4, so the
  Pixel failure has another cause (to diagnose, 0.2.4 item 1).
- Android's network security config is fixed in the APK, so a per-family
  pin must be code (`X509TrustManager`); Cronet cannot pin, so our app moves
  media to OkHttp (0.2.5).
- Apple's certificate rules apply to private CAs too: SAN, EKU serverAuth,
  at most 825 days.
- The `spake2` crate implements a draft, is unaudited and not constant time.
  A QR shown on the server's own screen is already an authenticated channel.
- Phone secure hardware supports P-256 only (no Ed25519) for TLS keys.

## Decision

1. **Pin the server's identity key, not its certificate.** K_id (Ed25519,
   per stick for Live, in the encrypted index) signs an endorsement of a
   P-256 CA (the device's existing CA, 10 years). The CA issues the server certificate (P-256, 90 days,
   renewed automatically; SAN = every current address and
   `alparchive.local`; EKU serverAuth) and device certificates. A phone
   accepts a server whose chain leads to the pinned K_id; names and
   addresses only find the server, they never establish trust.
   `/.well-known/alparchive/identity` serves K_id, the CA and the signed
   endorsement.
2. **QR, then approval on the server's screen; no SPAKE2.** The console
   (signed in) opens a 5-minute pairing window and shows
   `alparchive://pair?v=1&id=<K_id>&ca=<sha256 of CA key>&t=<128-bit token>&a=<addresses>&p=443&n=<name>&e=<family login>&exp=<time>` (`e` added for the app, T45: the non-admin family login, so the user types only the ALP password).
   The token is single use (only its hash is kept; the first request burns
   it) and rate limited. The phone generates a P-256 key in its keystore and
   sends `POST /alp/pair/v1/request` (token, device name/model/OS, CSR). The
   server answers a short code; the console shows "Approve Pixel 7? Code
   4821" and the user slides to approve. Then the server signs the device
   certificate, appends the device to a K_id-signed, append-only device
   register, and returns the certificate, the CA chain and the endorsement.
   A photographed QR is stopped by the single-use token plus the shared code
   on both screens.
3. **Enforcement in nginx, gradually.** `ssl_verify_client optional` against
   the CA and an allowlist of device certificate serials
   (`/run/alp/devices.map`). **Compatibility mode is the default in 0.2.4**:
   the official app with the installed CA keeps working (marked temporary).
   **Strict mode** (only paired devices on `/api/`, else 403) is an advanced
   switch now and the default in beta 0.3.
4. **Revocation** from Settings' device list (T33): remove from the
   allowlist, reload nginx with a short `worker_shutdown_timeout` so open
   connections and WebSockets close within seconds, delete the device's
   Immich sessions, record it in the register. Allowlist, not blocklist: a
   lost list lets nobody in.
5. **Tests without an app:** `alpctl pair-sim` is a simulated phone in Rust
   (pin check, CSR, request, approval wait, mTLS calls). VM tests T-PAIR-01
   (success, wrong pin, expired token, reused token, rejected on screen) and
   T-PAIR-02 (a revoked device is refused; its open WebSocket closes within
   10 s).

Not in 0.2.4: our Android app (0.2.5), iOS, the paper recovery key K_rec
(full install), remote access, pairing without a camera, the register in the
full signed journal (beta 0.3).

## Review of the implementation (2026-10-30)

- The allowlist and the mode live in /run: `alpctl live pair write-map`
  writes them from the register before nginx starts and on every reload,
  and nginx is strict when the mode file is missing (fail closed).
- Device certificates end with the CA (ADR 0066; 825 days until 0.2.95);
  the allowlist decides access, so a removed phone is refused whatever its
  certificate says. (An expired client certificate makes nginx answer 400
  everywhere.)
- In compatibility mode a removed phone can still come in the temporary
  way (no certificate, the installed CA) with its Immich login: removal
  locks a phone out fully only in strict mode, and Settings says so.
  Deleting its Immich sessions comes with per-device Immich logins (0.2.5).
- The CSR check reads the key itself (P-256 only), device names drop
  bidirectional and invisible characters, one lock guards the register,
  its signing files and the allowlist.

## Consequences

- Certificates can be renewed and addresses can change without re-pairing.
- No third party (DNS service, public CA) sits between phone and home.
- Until our app exists, compatibility mode keeps the installed-CA path; its
  weaker properties are documented and it is labelled temporary.
- A stolen Live stick is a separate identity (its own K_id); copying the
  home server's K_id to a stick is never done.
- Unprotected Live sticks (ADR 0016 levels 1 and 2) keep K_id in their plain
  index: anyone with the stick can impersonate that stick's server. The UI
  says so with the other UNPROTECTED warnings.

## Addendum 2026-12-23: pairing waits for the gallery (owner's 0.2.95 test)

On the laptop a phone was approved while the photo service was still
starting (about 15 minutes on a USB stick). The password page had no
password to show, and setup never showed it again.

- **`pair/open` refuses until the photo service answers and the phone
  password is made** (`gallery_wait` in `live_api.rs`, the one rule):
  `pair.gallery_ask` (the old gallery waits for a yes or no on Home, ADR 0025),
  `pair.gallery_starting`, `pair.gallery_stopped` (failed or stuck),
  `pair.password_late` (the service is up but refused the phone password; tried
  again every 30 seconds) or `space.full`. `state.pairing.wait` says the same to every page that offers
  pairing. The pages ask again by themselves and show the QR once they can.
  Finishing setup and pairing later stays possible.
- **The sign-in is not put in the QR.** A QR is on a screen and can be
  photographed, and the password does not expire with the code. Instead the
  approved `pair/v1/status` answer also carries `sign_in {email, password}`:
  it goes over the pinned connection to the holder of the request id, which
  only the phone that used the single-use token has, and only after the
  person compared the code and approved. Today's app ignores it and asks for
  the password, which both the screen and Settings show after the approval.
- **There is one phone password for the family account, not one per phone.**
  Each phone has its own certificate and its own photo-service session.
  Removing a phone ends those two; the password stays.
- **The answer can be read again for 5 minutes** after the approval (a phone may
  lose the first one), from alpd's memory only. Removing the phone ends it at
  once: the status is then `unknown`. So the phone socket now hands out a
  password, not only certificates.
- **What a wrong approval costs.** Before this change a phone approved by
  mistake got a certificate, which removing it takes back. Now it also gets the
  phone password, and that does not change when the phone is removed. With "Only
  paired phones" off (the default), someone who kept it can still sign in from
  the home network. Nothing in the product changes the phone password today; an
  action that makes a new one and signs all phones out is the owner's decision
  (open, 2026-12-23).
