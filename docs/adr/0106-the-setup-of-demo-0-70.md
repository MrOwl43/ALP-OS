# 0106 — The setup of demo 0.70

- **Status:** accepted
- **Date:** 2027-01-02
- **Spec reference:** blocks 2, 7 and 8; replaces the page order of the setup before it

## Context

The approved demo 0.70 has one setup for everything: Welcome, where ALP-OS runs, the disks, the password,
the lock, "Ready to set up.", the making, the recovery words and the phone. Before it, three screens did parts
of this (the welcome pages, the installer and the archive setup), each with its own disk list, its own
warnings and its own way back. Two of them could say different things about the same disk.

## Decision

1. **One plan, one flow.** `plan_view` decides which page comes next, what each page offers and what is
   deleted; the GTK files only draw it. Nothing is written before the last button of "Ready to set up.", and then
   only on disks that are still in the plan (ADR 0104).
2. **"Skip setup" saves nothing.** ALP-OS runs from the stick without an archive, and the next start begins at
   Welcome again.
3. **"Install on this computer" in Settings uses the same pages.** They pick both disks, show the same warnings and
   end with a short "Ready to set up.". The new system asks for the password at its own first start, so that no
   secret is carried from one system to the other.
4. **A full installation opens no old archive.** From the setup an old archive is restored with ALP-OS on the
   stick; its secret is asked before anything is written, every disk of it has to be there, and only an open
   archive goes on (review R06-2).
5. **A system installed by an early version** has no room for a second choice of disks: its archive uses the room
   on its own disk.
6. **The phone pages have no certificate stage.** The code holds what the app needs. The person compares the phone
   and approves it on this screen; the password page of the phone stays only where no password is in memory.
7. **The advice takes an empty disk first**, then one with files, and never one with a system or an archive.
8. **Two disks of the same name and size are told apart** by the last four characters of the serial number, in every
   list and every warning. A disk without a twin does not show it.
9. **An old archive that does not open is let go of with Back** (`POST live/archive/reopen-pool/cancel`, on the stick
   only): what a failed try left open is closed, the choice is dropped, and the list of archives shows again.
   Nothing on its disks is changed.
10. **The setup of an encrypted archive cannot be ended without its recovery words.** alpd refuses `setup/finish`
    itself until three of them were typed back; an archive that is only looked at is the exception, because
    nothing can be written to it.
11. **The recovery words can be read by a screen reader while they show.** A person who cannot see them has no other
    way to write them down. The system has no screen reader and nothing else that reads another program's window.

## Consequences

- The restore inside a full installation, offered before, is gone: start from the stick, restore, and install later
  from Settings.
- Recovery words are made with the archive, so they come after the making and have no way back.
- The demo has no page for "installed: take the stick out and restart"; the setup keeps it, because the computer
  cannot go on without it.
