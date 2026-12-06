<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0035 — Messages: five kinds, an activity log, and change banners

- **Status:** Accepted 2026-12-06 (owner approved the messages flow).
- **Date:** 2026-12-06
- **Spec reference:** block 8 (screen). Plan: owner's 0.2.88 messages flow.

## Context

The screen showed every message the same way, so the owner could not tell a
tip from a problem, and a cleared list lost its history. The security review
of "replace the recovery words" also asked that such a change stay visible
until the signed-in owner has seen it.

## Decision

- One pure module, `crates/alp-screen/src/msgkind.rs`, decides the kind of
  every message; the UI only paints it. First matching rule wins:

  | Kind    | Colour      | Rule                                                        | Rank |
  |---------|-------------|-------------------------------------------------------------|------|
  | Change  | orange      | key in `CHANGE_KEYS` (`recovery.replace`, `password.change`, `encryption.on`, `encryption.off`) | 2 |
  | Approve | yellow      | id `need:*` or key `pair.request*`                           | 3 |
  | Error   | red         | level Bad, or key `disk.format` / `disk.wipe` / `disk.erase` | 4 |
  | Tip     | light cyan  | id `rem:*` or level Warn                                     | 1 |
  | Info    | navy        | everything else                                              | 0 |

- The top-bar dot shows the highest-ranked unresolved message newer than the
  last time the owner looked; Info alone shows no dot.
- "Clear" hides rows from the messages window only. The list itself is kept
  and is the activity log (Settings > Advanced, or the messages window), with
  filters. Open Approve rows and undismissed Change rows never clear.
- Change rows show as an orange banner on the sign-in page (no Close) and on
  Home (with Close). Only a signed-in owner can close one.
- alpd records `recovery.replace` and `encryption.on` in its event log; the
  screen reads `kind` as the key when an event has no `key`.

## Consequences

- The log lives in memory: the screen's last 200 messages plus alpd's last
  200 events. It starts empty after a restart; a lasting log is for 0.2.89.
- "Save to USB" for the log needs a new alpd endpoint and a security review;
  moved to 0.2.89.
- Changing a classification is one table edit with tests beside it.
