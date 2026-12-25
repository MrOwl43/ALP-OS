# ADR 0083: No message moves the tiles

Status: accepted (2026-12-25, the owner's permanent rule, after a real computer's photo of Home in 0.3.5: a notice above
the tiles pushed them down).

The rule, for every screen from now on:

- No notice, warning or window may move the tiles in the middle of a screen, or anything a person is about to press.
- A message goes to the status window at the left, which scrolls inside itself.
- Only what is most urgent also stands in the bottom bar: the computer is too hot. The bar keeps its height.
- What answers a press (a wrong password) is told in the bottom bar or in a place kept free for it.

Done with it: Home's notices ("Connect a phone", important changes, reminders) are in the status window; "too hot" is in
the bottom bar of Home and of the lock page; the lock page's wrong password is in its bottom bar.

Checked by `tiles_keep_their_place` (the GTK display test) and by one line in every build's checklist.

Changed on 2026-12-25 (the owner's decision, ADR 0088): "the computer started from the start stick" also stands in the bottom bar, in its
middle, with an X to close it. The tiles and the bar do not move; the display test checks it.
