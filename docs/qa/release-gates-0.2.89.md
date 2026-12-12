<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Release gates for 0.2.89 (kept current)

| Gate | Status |
|---|---|
| Owner approves the flow diagrams (setup encrypt question, Home states, top bar and hold-Enter, resets, disk format) | approved 2026-12-12 with changes (locked-padlock encrypt button, Home banner, disk rule) |
| Screens wired to setupflow, resetplan, privacy, overload, lockminimal | not started (after approval) |
| Daemon enforces reset password + last-chance token (`require_reset_confirm` on) | code done; switched on when the screens send the token |
| Hard-coded strings moved to en.json; old wording test passes | partly (password name done) |
| Accessibility: icon names, contrast, hold-Enter alternative | done (check on a real screen) |
| Secret folder (ADR 0037) | design proposed; no code |
| Disk rule (no OS usable; other OS after warnings; Windows or macOS on an internal disk blocked in setup) | in `alp-hw`; password step and Settings > Advanced path open |
| Archive unlocked by default in setup | done in the setup page; check on a real computer |
| Home open-padlock banner and the encrypt path | open |
| Parity checklist against the previous version (`docs/qa/parity-0.2.7.md`) | to do |
| Screenshot rig fixed (each file must differ) and the UX review gate | to do |
| Fresh first-start VM test (CI) and full VM suite before a test build | to do |
| cargo audit / deny result attached | `deny.toml` runs in CI; cargo-audit to run |
| Security scan of the release candidate | to do before the real release |
