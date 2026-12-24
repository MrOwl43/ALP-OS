<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0073 — Every phone has its own password for the gallery

- **Status:** Accepted 2026-12-24 (the owner's standing decision: every phone its own random password, the ALP-OS
  Password never on a phone). Replaces "one phone password for the family account" (ADR 0017, addendum 2026-12-23).
- **Date:** 2026-12-24

## Problem

All phones use one photo service account (one gallery), and such an account has one password. So every phone got the
same password, and removing a phone did not take it back: with "Only paired phones" off (the default) whoever kept it
could sign in again from the home network.

## Decision

alpd answers `/api/auth/login` for phones, at all three doors (443, the tunnel's 8414, port 80; `alp-phone-login.conf`).

1. **The family account's real password** is 24 random bytes as hex. It stays in the encrypted or plain index
   (`family-account-password`, root only); no screen shows it and no phone gets it.
2. **A paired phone** gets a random password when it is approved (12 of 32 letters and digits, 60 bits). The signed
   register line keeps its `openssl passwd -6` hash (`signin`). It counts only together with that phone's certificate:
   nginx hands over the serial of a certificate it checked itself and overwrites one a client sends. The password
   itself is in alpd's memory for the five minutes in which the phone may ask for its answer.
3. **A phone without pairing** (the Immich app), or a paired one that signs in again, uses the password on the Immich
   app page. It is good for one sign-in within 24 hours and only in alpd's memory. The same phone may repeat it for five
   minutes (an answer can get lost); its earlier sign-in then ends. The next phone gets another one.
4. **Right password:** alpd signs the phone in with the real one and passes the answer on. The phone's sign-in is its
   own session, as before. **Wrong password:** 401 in the photo service's own form. nginx's limit of tries stays.
5. **Removing a phone** ends its certificate, its password and its sign-ins. No other phone notices. It also ends the
   five minutes of every used password of the screen, and a sign-in with one that is still under way.
6. **Addresses that two programs read differently are refused** (400, `$alp_odd_uri`): a `\` in the path, a `#`, or a
   character that must be encoded. With `\` and `#` a phone could go round every path rule of nginx and make a lasting
   access key, which no removal ends.

## From the shared password

When the photo service answers for the first time, alpd sets the family account's new password and deletes the shared
one. Phones that are signed in stay signed in, because a new password does not end the photo service's sessions; only
a phone that signs in again needs a new password.

If the photo service refuses the internal password (a restored database, a return from an older system), alpd sets it
again and tries once more. The older design's marker goes before the password changes, so that after a power cut at any
point an older system makes its shared password again, as at a first start. If that marker is there again (an older
system ran after a rollback), the change is made once more at the next start.

## Not chosen

- An account per phone: it splits the family's gallery.
- An access key per phone: every app would have to change, and the Immich app cannot.
- The password of a paired phone without its certificate: a copied password would work from any device.

## Known limits

- A phone that is signed in can make another session for itself (casting uses it). It ends with the phone's own.
- A phone removed from Settings that was never paired: its session ends, and its password was good only once.
- Shared links are not touched.
- "The same phone" of a password on the screen is its address and the model it names itself.
- A phone that was removed under 0.3.5 or older, and signed in again with the shared password since, stays signed in.
  It is in the list of phones: look through it once after the update.

Test: T-PHONEPW-01 (`tests/ci/t-phonepw-01.sh`): real alpd, nginx and certificates, stand-in photo service.
**Before a release, on a real photo service:** the Immich app and the ALPArchive app sign in, back up and sign out.
