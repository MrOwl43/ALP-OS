<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0038 — No TPM auto-unlock: the ALP-OS Password at every start

- **Status:** Accepted 2026-12-12 (owner). Reverses ADR 0012 and the 2026-10-19 live-alpha decision on TPM2 auto-unlock.
- **Date:** 2026-12-12

## Context

The index key was sealed in the TPM to PCR 7 only. With Secure Boot off (all test builds), PCR 7 is the same for every
operating system, so anyone holding the computer could boot another system and let the chip release the key: the
password and the 15 words did not matter to that attacker. A stronger seal (signed PCR 11 policy, Secure Boot with
project keys, or a PIN) needs a boot chain we do not have yet.

## Decision

- An encrypted archive always needs the ALP-OS Password (or the 15 words) at every start. The security chip is not used.
- No new TPM key slot is ever created. After a password sign-in, alpd removes a slot an earlier version made
  (`systemd-cryptenroll --wipe-slot=tpm2`) and records `tpm = false`.
- `tpm_state()` always answers `none`; the unlock-at-start path is inert.
- The hardware report may still list a chip as a fact; no text promises anything about it.

## Consequences

A server that restarts unattended stays locked until someone types the password. The unlock screen already exists. The
"TPM" VM test case is removed. If a signed boot chain exists later, a new ADR may bring back an opt-in auto-unlock.

## Addendum 2026-12-17 (owner report 0.2.92)

The password typed at start must also reach the index: the native screen's lock screen sends it to
`console/signin`, which only checked it, so the archive stayed locked after every restart. `console/signin` now opens a
locked index as `unlock` does (one opening at a time; never while "Encrypt later" runs; wrong passwords share one
back-off with `unlock`). When the index fails to open for another reason than the password, the console still opens
after a password check, so Settings stay reachable and the archive stays locked.

## Amended 2026-12-21 (ADR 0051)

The owner chose option E: after ALP-OS's own planned restarts (Restart button, update restart, scheduled
restart) the archive opens once by itself with a one-time LUKS key slot that is removed at the next start. A
power cut or crash still asks for the password, and the security chip is still not used. Details: ADR 0051.
