# ADR 0070: imported photos deleted for good are erased by alpd

Status: accepted (2026-12-24, audit finding P4).

The photo service reads the imported folders read-only. When it deletes such an
item for good (empty bin, its own emptying after `trash.days`, a phone's
"delete permanently"), the file stays and the next scan brings the photo back.

Decision: alpd notes, on the index, each imported file whose item is in the
recycle bin (path, size, mtime, ctime), and erases it only when the service no
longer has the item and keeps no pictures of it, and the file under `Cameras/`,
reached through no link, is unchanged, ctime included. Notes are written before
anything is erased, and are dropped with a gallery restore or another import
library. Snapshots are not touched.

What keeps an erase from taking the last copy:

- A file is erasable only if its item was binned after the file's ctime (with a
  second to spare) and not in the future; otherwise it is noted as not ours.
  The answers carry no time of deletion, so alpd searches
  `{"filter":{"id":{"eq":..},"trashedAt":{"gt":ctime,"lte":now}}}`. In v3.3.3
  `trashedAt` compares the column `deletedAt`
  (`server/src/utils/database.ts`, `branchPredicates`;
  `open-api/immich-openapi-specs.json`, `DateFilterNullable`), which delete
  sets to now (`services/asset.service.ts`, `deleteAll`).
- An import that finds a file in the archive already moves its ctime (`chmod`
  to the mode it has, then `fsync`) before the file counts as done. An older
  note no longer matches, and a later one sees a bin time before the ctime.
- One lock (`import::WRITING`) is held by an import and its look, a Secret
  folder move, and the eraser while it erases.
- From the moment a file is noted, every disk's `done` list is removed, so a
  card is compared again. A disk being read looks at the bin again afterwards
  and, if its list went, reads once more.

The empty request notes the bin first and refuses (`gallery.bin_not_noted`)
when the service did not answer about every item. The lists are rewritten once
for all erased files; if that fails, the notes stay and the next look finishes.

Not mounting the folders writable: the service could then erase the only copy
for its own reasons (a bug, a restore, a library removal).

Limits: a file keeps its place (and the photo comes back at the next scan) when
it was deleted for good less than a minute after it went to the bin, or without
going there; when it was binned within two seconds of being copied; or when
something gave it a new ctime (an import found it, the archive was copied or
restored). Nothing in alpd does that to archive files as routine. A card read
while its photo is binned may still say "imported before" if the look after the
read could not ask the service.

VERIFY on a real photo service:
- a trashed imported item answers with `isTrashed: true`, `isOffline: false`
  and its `/archive/Cameras/...` path;
- the bin search (`trashedAt ne null`) lists it;
- once deleted, `GET /assets/{id}` answers "Not found or no asset.read access",
  and its pictures under `thumbs/` and `encoded-video/` are removed;
- the moving half of a live photo goes with its still;
- a scan does not take a binned item out of the bin;
- the search with `id` and `trashedAt` answers as above (ids are UUID v4).
