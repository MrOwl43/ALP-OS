# ADR 0076: The gallery is a part of the screen

- Status: accepted
- Date: 2026-12-24

## Problem

The gallery is the photo service's web page in a window process of its own (ADR 0028). That
process started at every opening and ended at every way out, so each visit began with a loading
screen. Its Secret folder and Upload stood in our bar, away from the page's own menu. The
owner: it must be a part of ALP-OS, not a program that is opened.

## Decision

- The process stays apart: a fault in the web engine must not end the main screen. It is now
  started out of sight right after signing in, and leaving it only hides its window. The main
  screen says "show" and "hide" on its stdin. Opening it again changes the window, nothing
  loads, and the person is where they left.
- It still ends at once when the console locks, at the photo frame, and when the photo service
  goes away. It is started again when the text size, the colours or the movement change.
- With less than about 1.5 GB of free memory it is not loaded early; it loads when it is
  opened, as before. After a crash it is not loaded early either, until it is opened.
- `image/extra/usr/share/alp/immich/gallery.js`, added to the page by nginx like
  `gallery.css`, puts "Secret folder" and "Upload" under Trash in the page's side menu, as
  copies of the Trash row. A press is one word to the window around the page. Nothing of the
  Secret folder is in the page.
- The photo service tells this page of nothing new (its live connection needs a full sign-in,
  which the console does not have). While the window is hidden, the page asks every 30 seconds
  how many photos there are and loads itself again if that changed. Never while it is shown.
- Home is always the last button of the bar, beside Settings, on every page but Home.
- Settings > Gallery holds smart search, people in photos and the recycle bin, which were in
  Advanced. It opens without the password; what erases still asks for it.

## Consequences

- The web engine's memory stays in use while someone is signed in.
- A new photo is in an open gallery only after it was hidden for up to half a minute.
- `tests/ci/t-gallery-01.sh` looks for both rows and presses every button of the gallery with
  the real photo service.
