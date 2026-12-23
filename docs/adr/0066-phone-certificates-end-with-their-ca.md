# ADR 0066: phone certificates end with their CA

Status: accepted (2026-12-23, audit finding 17)

## Context

A paired phone's certificate ended after 825 days, nothing renewed it and
nothing warned. What limits its life:

- nginx refuses an expired client certificate (400), on 443 and on the
  tunnel door.
- The device CA ends 10 years after it was made; nothing renews it.
- 825 days is Apple's rule for TLS *server* certificates
  (support.apple.com/103769), not for client certificates. The app checks
  only that the certificate is valid now.
- The tunnel's approved list (by tunnel id) and removal (by serial) have no
  dates.

## Decision

- A new phone certificate ends exactly when the CA ends.
- The register line keeps that end (`ends`); older lines count as 825 days
  after `added`.
- 60 days before the end the phone list and the home screen say "pair
  again". No renewal inside the app yet.
- `alp-live-tls` and alpd use one rule for the addresses in the server
  certificate: private IPv4 only (audit finding 16).

## Consequences

- Removal stays the only way access ends early; a lost phone must be
  removed from the list (as before). Because the certificate now lives
  longer, a removal that nginx did not take up is reported
  (`pair.reload`), not shown as success.
- When the CA itself ends, every phone stops and pairing again does not
  help: the CA needs a renewal in an update before then (from 2036).
- When `alp-live-tls` replaces the CA (one made while the clock was ahead),
  phones paired before are refused although their `ends` is far away. They
  must be paired again; the list does not say so yet.
