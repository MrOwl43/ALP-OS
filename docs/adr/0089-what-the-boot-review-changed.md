# ADR 0089: What the boot and base review changed

Date: 2026-12-25. Status: accepted. A second outside review looked only at
start, firmware and base (14 findings, B1-B14). This records what changed, and
what did not and why.

## Changed

- **B2, the installed copy is read back.** `systemd-repart` copies the root
  partition block for block and does not compare. A bad cable, port or disk
  showed only at a later start, as a computer that does not come up. The
  installer now runs `veritysetup verify` on the new root and hash partitions
  with the root hash the running system started with, after `blockdev
  --flushbufs`, so the disk is read and not memory. The partitions are named by
  the disk and their number: the copy keeps the partition UUIDs of the stick, so
  `by-partuuid` could lead to the stick itself (ADR 0088). A difference ends the
  install with ALP-INST-405; the disk keeps its "not finished" mark and can be
  installed again. It costs one read of the system (less than a minute on most
  disks). A start without `roothash=` is refused before anything is erased.
- **B3, safe graphics leaves NVIDIA's driver out.** That driver does not listen
  to `nomodeset`. Such a start takes `nouveau`, counts nothing and sets nothing
  aside: the next ordinary start tries NVIDIA's driver as before.
- **B6 and B7, time limits that add up.** A new version has 15 minutes to
  become good (the parts can take 13; 10 before). A new version that hangs three
  times therefore needs up to 45 minutes to go back, not 30. Pausing the copy to a second
  disk has 90 s at switch-off (180 before), so with archive and index it ends
  before switching off is forced at 240 s. A disk that hangs inside the kernel
  can still take longer; then the force comes first.
- **B8, one wait less.** The report no longer waits for all devices again (the
  state unit just did), and the archive waits 10 s instead of 30.
- **B9, the report drive is repaired** (`fsck.vfat -a`, 12 s at most) once per
  start before the first write. The start partition is not: it is written only
  by an install or an update, and a repair could take away the file the
  computer starts from.
- **B10**, the NVIDIA package stays when only its list could not be saved.
- **B11**, a log time in the future (clock set back) counts as due.
- **B12**, a planned restart waits up to 10 s for the partition of the index
  before its one-time key is given up.

## Not changed

- **B5** (a new version is good only when the screen runs): the specification
  says the opposite. A failing display never affects updates or boot health
  (block 8, local console, rule 1), and ALP-OS runs without a screen.
- **B1** (a start that fails before the system is there waits for ever) and
  **B4** (a disk with encrypted Linux cannot be chosen and does not say why)
  need the owner's decision (given since, see below).
- **B13** and **B14** are only possible: no evidence from a real computer yet.

## What proves it

Unit tests for B2, B3 and B10-B12 (for B12 only the waiting itself, not a late
partition). B9 has no automatic test. `veritysetup verify` and `fsck.vfat -a` were
run on files with and without faults. The image build stops when one of the
three programs is missing. The limits of B6-B8 were counted, not timed. Not
proven here: that the installer reads the right disk with the stick still in; an
install on a real computer shows it (journal: `veritysetup`).

## Since then

2026-12-26, owner: a disk with **encrypted Linux (B4)** can be erased by setup,
after the same three warning screens as a disk with files. ALP-OS cannot look
inside, so the first screen says that instead of naming a system. An encrypted
partition with our archive's label that does not look like our archive stays
refused: it may be a damaged archive with photos in it. LVM and RAID stay
refused as well, and a disk that also has Windows or macOS: that warning would
name only that system. **B1** is ADR 0090.
