# 0095 — The scale belongs to the screen

- **Status:** accepted; the new texts wait for the owner's yes
- **Date:** 2026-12-27
- **Spec reference:** block 2 (the console screen)

## Context

A stick was started on a computer with a 4K screen and then on an old one with 1280 pixels. The
second one came up far too large: `ui_scale` was one value for the stick. On the 4K screen the text
size "Normal" made everything smaller, because Normal was fixed at 100% while that screen needs
200%. The owner asked for a scale that follows the screen, steps from 25% to 300%, and a scale of
one's own.

## Decision

1. A chosen scale is kept for the screen in front at its resolution. The screen is named by the
   first half of its EDID identity, which is a hash and says nothing readable, and the width in use.
   Sixteen screens are remembered; the one chosen longest ago goes first.
2. A screen without a choice gets the automatic scale. The single scale kept by 0.3.6 and before is
   not taken over: nobody knows for which screen it was chosen.
3. Automatic takes the width of the resolution in use, not only the screen's best one.
4. Normal is the automatic scale, Large a quarter more and Extra large a half more, on the nearest
   step of 25%.
5. The list runs from 25% to 300% and ends with "Custom…", which takes any whole percent. The
   automatic one is marked "(recommended)"; choosing it means automatic again.
6. A scale that leaves a page fewer than 760 x 512 pixels is not offered: in Files, which
   needs the most, the buttons at the edge would stand outside the screen. 1280 x 800 allows
   156%, 1366 x 768 150%, 1920 x 1080 210%, and a 4K screen 300%.
7. Automatic never goes above 200%.

## Consequences

- A screen without an EDID is told apart only by its width.
- Two screens of the same model with no serial number may share a scale, which suits both.
