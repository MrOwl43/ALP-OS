<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Release gates for 0.2.89 (kept current)

| Gate | Status |
|---|---|
| Owner approves the flow diagrams (setup encrypt question, Home states, top bar and hold-Enter, resets, disk format) | approved 2026-12-12 with changes (locked-padlock encrypt button, Home banner, disk rule) |
| Screens wired to setupflow, resetplan, privacy, overload, lockminimal | not started (after approval) |
| Daemon enforces reset password + last-chance token (`require_reset_confirm` on) | code done; switched on when the screens send the token |
| Hard-coded strings moved to en.json; old wording test passes | partly (password name done) |
| Accessibility: icon names, contrast, hold-Enter alternative | done (check on a real screen) |
| Secret folder (ADR 0037) | design accepted; no code |
| Wi-Fi drivers for older computers (ADR 0042) | built; the firmware checksum must be checked on a machine with internet, until then Install says "not ready" |
| Every slide screen has a large Cancel | done, test `slide_cancel.rs` |
| Disk rule (no OS usable; other OS after warnings; Windows or macOS on an internal disk blocked in setup) | in `alp-hw`; password step and Settings > Advanced path open |
| Archive unlocked by default in setup | done in the setup page; check on a real computer |
| Home open-padlock banner and the encrypt path | open |
| Parity checklist against the previous version (`docs/qa/parity-0.2.7.md`) | done 2026-12-12 (0.2.89 check; open items named there) |
| Screenshot rig fixed (each file must differ) and the UX review gate | rig works; UX gate APPROVED (conditional) 2026-12-12: real-computer check of Done, resets, Disks format, existing-archive unlock before the release |
| Fresh first-start VM test (CI) and full VM suite before a test build | 2026-12-12: run 1 T-SCREEN-01 failed on one quick screen restart at first start; run 2 T-SCREEN-01 PASSED. T-SCREEN-02: the photo service was not ready in the slow VM (boot 1656 s) and the screen restarted once 3 s after a restart (it came back at once). Owner: no more VM runs; real-computer tests by the owner |
| cargo audit / deny result attached | clean 2026-12-12 (cargo-audit 0.22.2, cargo-deny 0.20.2; only a duplicate system-deps warning) |
| Security scan of the release candidate | to do before the real release |
