# ADR 0080: Only text sizes that fit the screen

Status: accepted (2026-12-24, from an outside test report).

- With large text some pages were wider than a small screen, and what stood at the edge could not be reached.
- Settings and More options offer four sizes: 85, 100, 115 and 130%. The screen offers, and applies, only those that
  leave a page at least 760 units of width and 590 of height (1366 x 768 at 130%). A larger size chosen on another
  screen comes back on that screen. (Changed 2027-01-02; the sizes went up to 200% before.)
- Home puts its tiles in two columns, long button words wrap, and the notes window starts closed when there is no room
  beside the page.
- T-WIDTH-01 measures every page, filled with sample data, at each offered size and fails on one that is too wide.
