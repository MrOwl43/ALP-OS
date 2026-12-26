<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# ALP-OS 0.3 icons

Taken from the project's clickable demo (0.28) by `tools/extract-demo-icons.mjs`; nothing was
redrawn except four line icons (below) and `hazardheat`, the pack's `hazard` with a thermometer
(owner, 2026-12-24), and `important`, its `info` disc with an exclamation mark (owner,
2026-12-25), and `ui/card`, the graphics card of demo 0.45. The list in `ids.txt` and
`crates/alp-screen/src/icons.rs` must match the files (a test checks it).

- `ui/` 51 line icons, 24 x 24, `stroke="currentColor"`.
- `pack/light/`, `pack/dark/` 105 glyph icons, 128 x 128 (icon pack v6). The main shape is
  `currentColor`; the colours that carry meaning are fixed per mode, from the demo's palette.

Two fixes while extracting: the demo names its stripe patterns at random, so they get fixed
names (`<id>_stripe0`) and a second run writes the same files; and the demo's `gauge` gave
`stroke-linecap` twice in one tag (browsers allow it, librsvg does not); the extractor keeps the
later value, as a browser does.

**Licence check:** the demo's 49 line icons were compared with Lucide's published
SVGs (lucide-static 0.200.0, 0.300.0, 0.400.0 and 1.94.0). Four were Lucide's drawings: `gear`
(Lucide `settings`) and `bell` exact copies of the older icons, `moon` Lucide's moon path, `sun`
Lucide's sun with rounded coordinates. Those four are not used: the files in `ui/` for them are
drawn for ALP-OS from their own numbers (`tools/icon-overrides/`), and the same comparison finds
no Lucide icon in the set. The other 45 match no Lucide icon (a few share one trivial
stroke, such as a short straight line). The glyph pack (`pack/`) is drawn on its own 128 grid and
was not compared.

To make them again (only if the demo's icons change):

```
node tools/extract-demo-icons.mjs <icons-ui-set.js> <icon-pack-alpicons.js> assets/icons
```
