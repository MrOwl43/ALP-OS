# ADR 0078: The chosen background photo also on the lock screen

Status: accepted (owner, 2026-12-24).

## Decision

The photo or the folder chosen in Settings > Display stands behind Home and behind the lock screen.

- `state.home_photos` and `GET home/background/photo` answer without the console's sign-in, only while the
  archive is open. They give the chosen photo, or those of the chosen folder, and nothing else. Choosing one
  still needs the sign-in.
- An encrypted archive is closed until the password after a start: the lock screen then has its colour. Nothing of
  the photo is kept outside the archive for it.
- Files of the Secret folder are never a choice (unchanged), and a folder gives no photo while files are moving there.

## What this means

Whoever stands in front of the locked screen sees the photo. That is what was asked for; without a chosen photo
nothing changes. The photo of a folder is asked for every 15 seconds: as a call without a sign-in it does not count as
use of the console any more, which had kept Home from locking by itself with a folder chosen.
