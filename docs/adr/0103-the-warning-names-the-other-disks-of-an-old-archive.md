# 0103 — The warning names the other disks of an old archive

- **Status:** accepted (owner's decision of 2027-01-02)
- **Date:** 2027-01-02
- **Spec reference:** block 7; extends ADR 0086 and the disk rules of 2026-12-30

## Context

An old ALP-Archive may be on two disks. Setup lets a person erase one of them. The warning named only
that disk, so a person could break an archive without knowing that the other disk belonged to it.

## Decision

1. Erasing one disk stays allowed. The existing warning gets one more line:
   "This disk is part of an ALP-Archive of two disks. The other one is WD Elements (4 TB)."
   When the other disk is not connected, it says "The other one is not connected."
2. An archive without encryption says itself how many disks it has (the Btrfs superblock,
   `num_devices`) and which archive it is (its number). Only that is called certain.
3. An encrypted archive says neither before it is opened. When another encrypted archive disk is
   connected, the line is "This disk may be part of the same ALP-Archive as WD Elements (4 TB)."
   When there is none, nothing is said.
4. The decision is in one place, `alp_hw::inspect::archive_share`. `alp-installer disks` and
   `disks/format/estimate` send it as `archive_share`; the screen only makes the sentence.

## Consequences

- The line is in every warning that starts from a disk card (ALP-OS's disk, the archive's disk,
  the second disk, a disk added in Settings) and in the warning of Settings > Disks.
- A disk that left its archive properly still carries the old count. It may then be called part of an
  archive that no longer needs it. That errs on the safe side: nothing is refused.
- One block of each unencrypted archive part is read when the disks are listed. Nothing is written.
