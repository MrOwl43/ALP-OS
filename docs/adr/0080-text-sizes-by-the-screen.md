# ADR 0080: Only text sizes that fit the screen

Status: accepted (2026-12-24, from an outside test report).

- With large text some pages were wider than a small screen, and what stood at the edge could not be reached.
- Settings offers, and the screen applies, only sizes that leave a page at least 680 units of width: up to 150% at 1024
  pixels, 175% at 1280, 200% from 1366. A larger size chosen on another screen comes back on that screen.
- Home puts its tiles in two columns, long button words wrap, and the notes window starts closed when there is no room
  beside the page.
- T-WIDTH-01 measures every page, filled with sample data, at each offered size and fails on one that is too wide.
