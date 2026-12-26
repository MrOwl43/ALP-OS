# 0094 — Smart search says what it counted, can be stopped, and is slowed only by lasting heat

- **Status:** accepted
- **Date:** 2026-12-26
- **Spec reference:** block 8; extends ADR 0056, 0060 and 0084

## Context

A bug hunt after the test of 0.3.5 found that the screen could say "on" with no photo searchable,
that the gallery showed an empty or a partial result without a word, that the model could change by
itself after a small change of the computer's rating (the whole library is then looked at again),
and that a crash of the model server repeated for ever. The owner asked for a status in Settings and
in the notifications window, for a way to stop and start the scan, for the offer of a graphics
card's driver in the same place, and for a heat limit that no short peak can trigger. The owner
approved the screens (demo 0.45).

## Decision

1. **Counted.** "N of M photos" comes from one query of the photo service's own database, over the
   photos that service would look at. The queue's length is not used for it. What is not known is
   left out on the screen.
2. **Partial results are allowed and said.** The gallery's search page says how many photos were
   searched. Before the first photo, or while smart search is off, it says so where the photos would
   be, and offers the search by file name.
3. **Stop and start.** Stopping pauses the photo service's `smartSearch` queue. The choice is kept in
   the index (`alp/ml/scan`) and told again after a restart. What was looked at stays searchable.
   Turning smart search off stays the other, bigger switch.
4. **The model stays.** A computer keeps the model its photos were looked at with, as long as that
   one can run. A larger one needs the person's yes; there is no screen for that yet.
5. **Crashes end.** After five in an hour systemd stops trying; alpd tries again later, less and less
   often, and the screen names the time.
6. **Ready before the first search.** The model is loaded and used once before alpd calls it ready,
   and the text half stays loaded where there is memory for it (7.5 GB for the small, 15 GB for the
   medium model). The queue's store may use 512 MB.
7. **Heat.** Only the processor's and the graphics card's own sensors count. Above 91 °C for 60 seconds
   without a break the scan and the photo service are slowed; at 85 °C that ends. A peak while a page
   opens lasts a few seconds. The warning on the screen (95 °C for 20 seconds) is another thing and
   stays.
8. **The graphics card is offered where the scan is shown**, in Settings > Gallery and in the
   notifications window; the card's group under Advanced stays, with Remove.

## Consequences

- The entry in the notifications window never moves the tiles (ADR 0083) and does not bring the
  window back where it was switched off.
- A photo that cannot be read is known only when everything else is done, so its number shows then.
- The database query depends on the photo service's tables (v3.3.3). T-GALLERY-01 runs it against the
  real service, with stop and start and the four search pages.
- **Not measured:** the memory figures of 6, how fast a real computer scans, the sensors of real
  computers at 91 °C, and an NVIDIA driver on a real card.
