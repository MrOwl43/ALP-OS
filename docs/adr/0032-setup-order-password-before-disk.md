<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0032 — Setup order: password, then photos disk, then encrypt or keep open

- **Status:** stick path accepted 2026-12-01 (owner approved the flow;
  screen only). Install path proposed: it needs the first-boot seed
  contract change CCR-F-01 (`docs/streams/f-ui.md`) by the installer and
  storage owners.
- **Date:** 2026-12-01
- **Spec reference:** blocks 3 and 4 (installer, first boot, pool), block 8
  (screen); ADRs 0016, 0029; `docs/contracts/firstboot-seed.md`

## Context

Until 0.2.86 the first setup asked "encrypt or keep open" before the
password, and on an install the photos disks were picked together with the
system disk, before installing. The owner approved a new order for 0.2.87
on both paths: where ALPArchive runs, then the password, then where the
photos are kept, then encrypt or keep open (encryption protects the
archive, not the system disk).

alpd fixes the protection level when the password is sent
(`POST live/password/setup`, `protection: "console"` for open files), and
`archive/create` / `archive/create-pool` follow that level. Until the
password exists (`lock.state = setup`) the local screen may read
`archive/candidates`.

## Decision

Stick path (done): the screen checks and holds the typed password in memory
(`Zeroizing`, never written, wiped when setup moves on), asks where the
photos go (`archive/candidates`, the folder on a disk, the whole-disk
choice, or Later), then encrypt or keep open (skipped for the whole disk,
which is always encrypted), then "Keep your files open?" only for open
files. Only then it sends `password/setup` with the chosen protection and
right after it `archive/create` for the picked folder, or opens the install
pages' pool list, which erases only after its own confirm (fresh plan and
slide). The API calls and their order are the same as in 0.2.86, so alpd
does not change.

"No password" (owner, 2026-12-01): running from the stick, the "Keep your
files open?" confirm also offers "Use no password" with a plain warning
(anyone at this computer can change settings; the maintenance login stays
off until a password is set). It sends protection `none` (no admin
password is written, so there is no tty2 login); never with encryption.

Install path (proposed): the installer installs the system disk only and
marks the seed "archive chosen at first start"; alpd on the installed
system offers the photos disks after the password and creates the pool
only after an on-screen confirm with a plan digest computed at that moment,
`safety::check_member` on every disk and the ledger confirmation, exactly
the guarantees first boot gives today (CCR-F-01). Until that change lands
the installed system asks password, then encrypt or keep open (the screen
part of the new order), and the photos disks stay on the install pages.

## Consequences

- A screen restart between the password and the last answer loses the
  typed password; nothing was sent, the person types it again.
- The password stays in memory a little longer (seconds to minutes) than
  before; it was already kept for the recovery step.
- "Open your old archive" on the stick is not offered yet: it needs a
  words (or old password) page on the stick driving `archive/recover`.
