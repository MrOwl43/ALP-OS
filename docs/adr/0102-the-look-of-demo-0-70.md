# 0102 — The look of demo 0.70: a landscape, paper and glass

- **Status:** accepted
- **Date:** 2027-01-02
- **Spec reference:** blocks 2 and 7 (screens)

## Context

The owner approved demo 0.70. It has one look for every screen: a drawn landscape (day for Light,
night for Dark), sheets of paper on it, a top and bottom bar of glass, one pine green for what can be
pressed, and a serif face for titles.

## Decision

1. **The landscape is the default of Home and Lock.** A plain colour or an own photo takes its
   place. Light is the default. Saved settings of the old look move once (`LOOK 2` in `prefs.rs`):
   the dark look, the blue accent and the papers sky and lavender were its defaults, so they become
   light, pine and the landscape, also for a person who had chosen exactly those. Every other choice
   stays.
2. **The drawings are in the program** (`style/scenery.rs`), not files it looks for, so a screen
   can never start without them. They are two JPEGs of about 120 KB each.
3. **The fonts are in the image** (`/usr/share/fonts/truetype/alp`): Inter for text, Fraunces for
   titles, both under the OFL 1.1, with their licences. They hold every letter of the upstream fonts,
   so a name never changes its face in the middle of a word; only the axes that the screen does not use
   are fixed (`tools/make-fonts.py`, sources and checksums in `docs/components.md`). They come as
   files and not as Debian packages: no package of Fraunces is known to us, and the two should come
   from one source with the exact versions the demo was drawn with. The build
   stops when one is missing, and a test checks that the build names them.
4. **Three frames, nothing else:** a page of setup is one sheet in the middle (`panel`), a window is
   one sheet with its own bottom bar (`sheet_window`), Home and Lock stand on the landscape itself.
5. **Colours that say something stay fixed**, whatever accent is chosen: red for deleting, yellow for
   a problem, gold for the password and the words, blue for encrypted, olive for open.

## Consequences

- The name and version of ALP-OS stand in the bottom bar of every page, not in the top bar.
- Inter draws wider than Noto Sans did; T-WIDTH-01 checks every page at every text size.
