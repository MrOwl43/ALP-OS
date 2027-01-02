# 0105 — The warnings of demo 0.70, and one table of icons

- **Status:** accepted
- **Date:** 2027-01-02
- **Spec reference:** block 7; replaces the wording part of ADR 0097

## Context

The approved demo 0.70 draws the three warnings before a delete anew, and says when each is shown.
ADR 0097 had taken a promise out of them ("cannot be restored") because a quick format leaves traces that
a laboratory may read. The disk icons were chosen in five places, and two of them were wrong: a stick
was drawn as a hard disk, and a hard disk in a USB box was called "USB".

## Decision

1. In setup, an operating system gets all three warnings: the popup, STOP and LAST CHANCE!. Files, an old
   archive and a disk nobody can read get the popup only. In Settings, where the disk is erased at once and
   not after "Ready", every delete keeps the three warnings.
2. STOP and LAST CHANCE! stand on the landscape under the top bar. Cancel is their main button, and Escape
   presses it.
3. The words are the demo's, also "I understand that everything will be deleted and cannot be restored":
   it is what the person has to reckon with.
4. `drive_icons.rs` is the only table from a drive (kind, inside or plugged in) and a computer's system to
   its icon. Screens ask it and choose no icon themselves. What is on the disk (empty, files, an archive)
   is told by the chip beside it, not by another drawing.
5. ALP-OS is offered on a disk inside the computer only. The installer never accepted another one; the
   screen now says so before the person chooses it.

## Consequences

- A disk in a USB box can hold the archive, not the system. The demo shows an external disk for the
  system under "Manual installation": there it is greyed out, with the reason.
