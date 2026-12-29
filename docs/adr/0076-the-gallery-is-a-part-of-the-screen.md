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
- The page's live line (`/api/socket.io/`) brings new photos and says when an edit is done. The
  photo service opens it only for a key with every right, so the family account has a second
  key for it. alpd keeps it like the first one and gives it to nginx alone; nginx adds it at
  that one address, whose way on is written out, and nowhere else. The page never has it. An
  index from before gets it by itself once the photo service runs. Without the line the photo editor said
  "Failed to apply edits" although the edit was saved.
- Should the line be cut: while the window is hidden, the page asks every 30 seconds how many
  photos there are and loads itself again if that changed. Never while it is shown.
- Home is always the last button of the bar, beside Settings, on every page but Home.
- Settings > Gallery holds smart search, people in photos and the recycle bin, which were in
  Advanced. It opens without the password; what erases still asks for it.

## Consequences

- The web engine's memory stays in use while someone is signed in.
- What the page may do over its live line is what the photo service lets a page do there; the
  line takes no orders that change photos.
- `tests/ci/t-gallery-01.sh` looks for both rows and presses every button of the gallery with
  the real photo service.

## A page that hangs or breaks (2026-12-25, field report 0.3.5)

- "Importing a module script failed" came from the photo service itself: every start ran with the image's settings first
  and was restarted half a minute later with smart search. The settings with smart search are now kept in the index and are
  there at the start, unless the image brought other ones.
- A page that did not load all its parts loads again by itself, up to 24 times; five minutes without a broken part start a
  new count. A page that hangs for 12 seconds is ended and does not load again by itself, because it may hang again. In
  both cases our own page says so, with a button, and the rest of the screen goes on.
- The gallery's page has a memory limit of its own below the unit's (35 % of the memory, 1536 to 4096 MB).

## Changed on 2026-12-29: back in a search, and the X

- Back from a photo to what was found landed at the top. The photo service
  puts the page back itself, but in this screen's web view (WebKitGTK) before
  the photos are laid out again, so the scroll is lost; in Chromium only the
  browser's own back shows it. `gallery.js` remembers where each search, and
  the page of all photos, was scrolled to, and goes there again once the page
  is long enough. As soon as the person scrolls, it stops.
- The X of the search box only emptied the box: the search and what it found
  stayed. It ends the search now; other filters stay. What was typed no longer
  stays in the box of the other pages.
- T-GALLERY-01 checks both in Chromium. The arrow and Escape were seen to fail
  before and to work after it in WebKitGTK 2.52 with the photo service's own
  pages of v3.3.3 and made-up photos.
