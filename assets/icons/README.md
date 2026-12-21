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

**VERIFY before release (licence):** several line icons in `ui/` have the same drawing as
icons of the Lucide set (for example `gear`, `bell`). Lucide is under the ISC licence, which
asks to keep its copyright notice with copies. Check where each line icon came from and add
the notice (or redraw those icons) before shipping.

To make them again (only if the demo's icons change):

```
node tools/extract-demo-icons.mjs <icons-ui-set.js> <icon-pack-alpicons.js> assets/icons
```
