<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# ADR 0100: The rest of a text stands behind a "?"

Status: accepted (owner, 2026-12-29)

## Context

Many explanations on the screen had three sentences or more. The owner's rule: an explanation has
at most one and a half sentences on the screen; more only for those who ask.

## Decision

- A long text is two texts: `<key>` stands on the screen, `<key>.more` stands behind a round "?"
  after it. 56 texts are split this way.
- The screen finds the second part by the words it shows (`Texts::more_in`), also when a name or a
  number was filled in or when they stand with other words. So a "?" comes and goes with the words
  of a label, a note or a row, and a page needs no code of its own for each text.
  `style::Note` does it always; `with_more`, `explained`, `row_more` and `group_more` do it for a
  label, a row and a group.
- `<key>.more` has no `{name}` in it, as nothing is there to fill it in. A test checks this.
- Warnings before something is deleted stay whole. An error keeps what to do next on the screen.
- The older web page (`ui/live/app.js`) has no "?" and says both parts.

## Consequences

- A new key must not end in `.more` unless it is the second part of the key before it.
- A new long text needs only its `.more` key, where the page uses one of the makers above.
