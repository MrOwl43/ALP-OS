# 0098 — Setup and "Start over" survive a power cut

- **Status:** accepted
- **Date:** 2026-12-29
- **Spec reference:** blocks 3 to 5; extends ADR 0016 and 0054

## Context

An audit of 0.3.65 found that a power cut at the wrong moment of setup left an archive that nobody
could open and that blocked a new setup. A cut during "Start over, erase" could leave an archive
that no longer had its recovery words, or one that was not known as ours any more.

## Decision

1. **Setup writes the record before the final name.** The encrypted folder is `data.partial` until
   the record is on the disk. When the power goes between the two, the next opening gives the folder
   its name `data`.
2. **An erase has a fixed order.** The folder is renamed to `data.partial`; then its config
   (`gocryptfs.conf`) goes, so it never opens again; then the recovery files; then the encrypted files;
   the folder's id last. A cut at any point leaves either a whole archive or one that is being erased,
   and "Start over" finishes it.
3. **A `data.partial` without its config is never opened.** The message says that it was being erased.
   A config that cannot be read is a read error and is told as one.

## Consequences

- A `data` folder that lost its id under an older version gives an error at "Start over, erase".
  "Start over, keep" gets past it, but the leftover blocks a new archive on that disk until it is
  deleted by hand.
- An archive without encryption (ADR 0016) keeps its old order; it has no config or words to lose.
- Unit tests cover the order. Real mounts and exFAT are covered only by the VM tests, a real power
  cut by none.
