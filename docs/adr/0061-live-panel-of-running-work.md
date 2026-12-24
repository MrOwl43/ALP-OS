<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0061: Work in the background shows on Home, in one small panel

- **Status:** Accepted 2026-12-22 (owner: the principle, the panel at the bottom, that it can be closed, and that it
  is off by default later); the details under "Decision" are the developer's
- **Date:** 2026-12-22

## Context

The owner decided on 2026-12-22 that work in the background must show on the main screen: ALP-OS runs nothing behind
the person's back. Until now each part kept its own job in alpd's answer and some work showed nowhere (the monthly
damage check, the photo service's queues, the backup of the gallery's database). The list is in
`docs/plans/0.3-live-panel.md`.

## Decision

1. **One list in alpd**, `alp_live::work`, answered as `state.work`. New work reports to it. Jobs that were there before
   keep their own answers and are only read; the photo service's queues are asked for (`GET /queues`) every 5 seconds,
   and only while a signed-in screen looks.
2. **The list has no field for words.** A line is a kind, a state, what it waits for, a percentage and the time left. So no
   name, path or number of files can reach the panel, whatever a part reports. `state.work` is `null` on a locked screen.
   The Secret folder has no kind of its own: its work shows as
   "Moving files", "Deleting files" and the like (ADR 0057).
3. *(Replaced 2026-12-24, see "Update".)* **A panel under Home, not over it.** Home gets shorter and scrolls, so no button is covered. Three lines at the most
   ("Show n more"), and only one when Home would have to scroll otherwise. It is not there when nothing runs.
4. *(Replaced 2026-12-24.)* **Hide** hides the panel, never the work, and says so for 10 seconds with "Show again". What was on the panel then does
   not bring it back; another kind of work does. The switch in Settings > Display brings it back at once, or turns it off
   for good.
5. **The default is one constant**, `prefs::WORK_PANEL_DEFAULT` (on in 0.3). Only a real choice is kept, so a later change of
   the constant reaches everybody who never chose.
6. Problems stay with the messages. The panel only says that something did not finish.

## Consequences

- alpd cannot see who uploads, so "Saving photos from a phone" comes from the growing number of photos. One large video
  shows only when it has arrived.
- The photo service tells no total for its queues, so those lines have a turning wheel and no percentage.
- A service of its own (face recognition) shows while its unit runs, without how it ended.
- The list is only in memory: after a restart of alpd each part reports again when it goes on.

## Update 2026-12-24 (owner, 0.3.3 on a real laptop)

- There is no panel under Home any more. The same lines are at the top of the status window on the left, above the
  messages, and that window scrolls by itself when they do not fit. "Hide" and "Show n more" are gone with the panel.
- The switch in Settings > Display stays: it takes the lines off the status window.
- Home scrolls as a whole page, with its bar at the edge of the screen.
