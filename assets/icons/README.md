<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# ALP-OS 0.3 icons

Taken once from the owner's clickable demo (0.28 reference, plan 0.3 task A1) by
`tools/extract-demo-icons.mjs`; nothing was redrawn. The list in `ids.txt` and
`crates/alp-screen/src/icons.rs` must match the files (a test checks it).

- `ui/` 49 line icons, 24 x 24, `stroke="currentColor"`.
- `pack/light/`, `pack/dark/` 103 glyph icons, 128 x 128 (icon pack v6). The main shape is
  `currentColor`; the colours that carry meaning are fixed per mode, from the demo's palette.

One fix while extracting: the demo's `gauge` gave `stroke-linecap` twice in one tag (browsers
allow it, librsvg does not); the extractor keeps the later value, as a browser does.

**Licence check (2026-12-21):** the 49 line icons were compared with Lucide's published SVGs
(lucide-static 0.200.0, 0.300.0, 0.400.0 and 1.94.0). Four are Lucide's drawings:
`gear` (Lucide `settings`) and `bell` are exact copies of the older Lucide icons, `moon` has
Lucide's moon path, and `sun` is Lucide's sun with the coordinates rounded. The other 45 match
no Lucide icon (only a few share one trivial stroke, such as a short straight line). Lucide is
ISC licensed: copies must keep its copyright and permission notice. Before release, either add
Lucide's notice for these four icons or redraw them (owner's choice). The glyph pack (`pack/`)
is drawn on its own 128 grid and was not compared.

To make them again (only if the demo's icons change):

```
node tools/extract-demo-icons.mjs <icons-ui-set.js> <icon-pack-alpicons.js> assets/icons
```
