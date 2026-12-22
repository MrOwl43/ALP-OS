<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# ALP-OS 0.3 icons

Taken once from the owner's clickable demo (0.28 reference, plan 0.3 task A1) by
`tools/extract-demo-icons.mjs`; nothing was redrawn except four line icons (below). The list in `ids.txt` and
`crates/alp-screen/src/icons.rs` must match the files (a test checks it).

- `ui/` 49 line icons, 24 x 24, `stroke="currentColor"`.
- `pack/light/`, `pack/dark/` 103 glyph icons, 128 x 128 (icon pack v6). The main shape is
  `currentColor`; the colours that carry meaning are fixed per mode, from the demo's palette.

Two fixes while extracting: the demo names its stripe patterns at random, so they get fixed
names (`<id>_stripe0`) and a second run writes the same files; and the demo's `gauge` gave `stroke-linecap` twice in one tag (browsers
allow it, librsvg does not); the extractor keeps the later value, as a browser does.

**Licence check (2026-12-21):** the demo's 49 line icons were compared with Lucide's published
SVGs (lucide-static 0.200.0, 0.300.0, 0.400.0 and 1.94.0). Four were Lucide's drawings: `gear`
(Lucide `settings`) and `bell` exact copies of the older icons, `moon` Lucide's moon path, `sun`
Lucide's sun with rounded coordinates. The owner chose to redraw them (2026-12-21): the files in
`ui/` for those four are now drawn for ALP-OS (`tools/icon-overrides/`; drawn again on 2026-12-22, closer to the demo's shapes at the
owner's ask, still from their own numbers), and the same comparison
finds no Lucide icon in the set. The other 45 match no Lucide icon (a few share one trivial
stroke, such as a short straight line). The glyph pack (`pack/`) is drawn on its own 128 grid and
was not compared. The demo in the GUI repository still shows the old four; that does not ship.

To make them again (only if the demo's icons change):

```
node tools/extract-demo-icons.mjs <icons-ui-set.js> <icon-pack-alpicons.js> assets/icons
```
