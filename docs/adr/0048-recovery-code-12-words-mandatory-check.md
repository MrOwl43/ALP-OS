<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0048 — Recovery code of 12 words; the three-word check is mandatory

- **Status:** Accepted 2026-12-21 (owner)
- **Date:** 2026-12-21
- **Changes:** ADR 0013 (15 words), the 0.2.89 "optional word check"

## Context

The 0.3 design (clickable demo 0.27) shows a recovery code of 10 words and a check of 3 words that
cannot be skipped. The code is a BIP-39 mnemonic made by the `bip39` crate (ADR 0013: no own
cryptography). BIP-39 defines only 12, 15, 18, 21 and 24 words (128 to 256 bits of entropy in
32-bit steps); 10 words is not a valid length, and making one would need our own checksum and
encoding.

## Decision

1. New recovery codes have **12 BIP-39 words** (128 random bits from the kernel, 4-bit checksum).
   The owner chose this over a custom 10-word format and over keeping 15 words.
2. Codes made before 0.3 (15 words, 160 bits) keep working: `recovery::parse` accepts 12 or 15
   words and derives the same secret as before. The screens that ask for typed words show 12
   entries with a link "My paper has 15 words".
3. The check of three words is **mandatory** (owner, 2026-12-13). alpd refuses
   `"skip_check": true` on `install/words/commit` and `recovery/commit`
   (`recovery.check_required`); the screen and the web console have no skip button.

## Consequences

- 128 bits is far beyond guessing, and the secret still goes through the storage tool's own slow
  key derivation (ADR 0014). Shorter to write down and type than 15 words.
- Demo, texts and docs say 12 words (the demo said 10).
- A 12-word chain code does not exist (chain codes have 8 or 24 words), so 12 words typed as a
  chain code get the "this is a recovery code" hint.
