# 0104 — Only the disks that were agreed to are written, and a restore names them all

- **Status:** accepted
- **Date:** 2027-01-02
- **Spec reference:** block 7; extends ADR 0034 and ADR 0041

## Context

A review of the erase path found three ways in which setup could act on another disk than the one the
person had agreed to, or leave half of an old archive behind:

1. Started from the USB stick, setup plans again after the password. It compared name, model, size and
   contents, and then took the new plan's token. A twin of the disk, put in its place meanwhile, passed.
2. Installed on its own disk, a restore named only the disk whose card was clicked. The other disk of a
   two-disk archive was not named, and after the restart the archive was called incomplete.
3. Some USB boxes all carry one serial number. Pulling one could hand its name to another one in the
   moment before the disk is written by that name.

## Decision

1. The token of the plan that was agreed to is kept with the choice. Only a plan with the same token
   starts without asking again. The token also covers the disks of an archive that is opened again:
   their identity, file system number and partition numbers.
2. Before the first erase `alp-installer` reads from the archive itself which connected disks it is on,
   and refuses when one of them was not chosen. An encrypted archive does not say this before it is
   opened: an install on a disk is refused while another encrypted archive disk is connected that was
   not chosen. The screen asks the archive first, so that the person does not meet this refusal.
3. An install is refused while another connected disk has the same `by-id` name, or the same serial
   number and size, as a disk it writes or opens.

## Consequences

- A disk that is unplugged and plugged in again during the questions is asked about again when it gets
  another name.
- Two identical USB boxes with one serial number and equal disks cannot be used at the same time.
