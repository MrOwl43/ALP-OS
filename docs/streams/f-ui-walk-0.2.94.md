<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Stream F: setup walk on alpha 0.2.94 (2026-12-22)

For the screen team. One walk of the native setup screen (`alp-screen`) in the local VM
(1280x800, software emulation; see `local-vm.md`). Screenshots on the Mac that ran it:
`<workspace>/builds/vm-local/walk-0.2.94/` (not in git).

Path walked: stick ("Keep running from this USB stick"), one photos disk, encrypted, phone skipped.
All 9 steps reached the "All good" dashboard.

## To fix

| # | Where | What happens | Expected |
|---|-------|--------------|----------|
| 1 | Step 6, Password | After Continue on empty fields, "Too short. Use at least 8 characters." stays while you type, even when both checks are green. | The error clears once its condition no longer holds. |
| 2 | Steps 6 and 7 | The same password is typed three times: twice on Password, once more for encryption. | Owner/UX decision: ask twice, or say why a third time is needed. |
| 3 | Steps 5 and 7 | Back is a grey button with an arrow on most steps, a text link on step 5, "Cancel" on the slider pages; step 4's has no arrow and its footer looks different. | One Back style and word. |
| 4 | All steps | Continue moves: y=618 (steps 1, 2, 6), 724 (3, 5, review), 598 (4). The card height changes per step. | A fixed footer position. |
| 5 | Final review ("Ready to set up") | The erase slider is below the fold. "Erase and set up" is visible but disabled, with no hint beside it. | Slider visible without scrolling, or a hint next to the button. |
| 6 | Final review | It says "Step 7 of 9"; steps 8 and 9 come only after the erase. | Owner/UX decision on how the review page is counted. |

## State in 0.3 (branch claude/0.3-m-sync, 2026-12-22)

| # | State |
|---|-------|
| 1 | Setup: gone, Continue stays off until both checks are green. The same fault was still in Settings (change the password, encrypt later) and in the restore page's new password: fixed, the error goes when the person types again. |
| 2 | Twice only by design: the recovery step uses the password typed on this screen (`setup.rs` `asks_password`). It asks a third time only once that password is gone from memory, as after a sign-out (idle 5 minutes, likely in a slow emulated run) or a restart. Not seen again, not run in a VM. |
| 3 | Gone: one grey Back with an arrow at the same place on every setup page. Pages that confirm a delete say Cancel, as in demo 0.28. |
| 4 | Gone: Back and Continue are in a fixed bottom bar. |
| 5 | The slide shows only when the disk was not already confirmed on its card. Fixed for that case: the bottom bar says "Slide to the end to erase these disks." beside the button until it is done. |
| 6 | Gone: setup pages show the four acts of demo 0.28, not "Step 7 of 9". |

"Room left 42 GB" on an 85 GB disk is right: with one photos disk every photo is kept twice on it
(Btrfs `dup`, ADR 0028, spec block 4), so half of the disk is room. The spec also asks the screens to
say so and to offer a switch; no screen of 0.3 does either. Owner decision (demo 0.28 does not show it).

## To check (not confirmed as a bug)

- Dashboard: "Room left 42 GB" on an 85 GB photos disk with 0 photos. Could be intended overhead or
  an effect of the sparse virtual disk; the calculation was not looked at.

## Worked

City search and time zone (kept after Back), Continue disabled until a choice on step 4, empty and
mismatched password checks, recovery words, the word check refusing a wrong word, the pairing QR
with its timer, Skip.

## Not walked

"Install on this computer", unencrypted, "Set up later", a second copy on another disk,
"Other ways to connect", the windowed VM mode, a TPM.

## VM notes (not product bugs)

- Virtual disks without a serial number have no `/dev/disk/by-id` name and the install stops at
  step 0 (ALP-INST-403). `run-local.py` sets serials.
- Disks show as "Unknown disk" (no model name); the dashboard shows the serial `ALPDATA001`.
- The screen repaints slowly under emulation: a step change can take up to a minute.
