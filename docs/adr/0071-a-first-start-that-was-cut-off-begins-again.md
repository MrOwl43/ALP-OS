<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0071 — A gallery whose first start was cut off begins again

- **Status:** Accepted 2026-12-24 (audit finding P5)
- **Extends:** ADR 0072 part 2 (which covers only a start while a restore waits)
- **Code:** `alp_live::immich` (`settle_database`, `first_mark`, `database_works`)

## Context

Turned off while Postgres makes its very first database, the folder is half made. Postgres takes a folder that is not
empty for a finished database and never starts again: no gallery and no phone backup, for good.

## Decision

1. Before Postgres can make a database, the mark `postgres.first` is written beside its folder and synced. If it cannot
   be written (a full disk), the photo service does not start.
2. The mark goes, synced, once the photo service answers and **before** the gallery gets its owner or a restore starts.
   If it cannot go, there is no owner yet. Without an owner no phone and no page can save a photo, so a database with
   the mark never held one.
3. A start with the mark still there moves the folder to `postgres.unfinished` (one is kept, not one for each cut) and
   begins with a new one. Not while Postgres runs, and not while the archive is open without a disk.
4. If alpd has a key of the gallery, the database has an owner (made by an older version, after going back to it), so it
   is kept. The key of an earlier database is removed when a new one is made, so that it proves nothing about that one.
5. No mark: never touched. Databases made before this version have none.

## Consequences

- An archive that already has a half made database from an older version is not repaired: it cannot be told apart from
  one that is damaged and holds a gallery.
- "Restart gallery" during a very slow first start begins the database again too.
- The unfinished folder stays on the disk; it holds no photos.
- While a restore waits, ADR 0072 holds as before: the folder is removed, whatever the mark says.
