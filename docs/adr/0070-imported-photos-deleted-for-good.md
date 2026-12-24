# ADR 0070: imported photos deleted for good are erased by alpd

Status: accepted (2026-12-24, audit finding P4).

The photo service reads the imported folders read-only. When it deletes such an
item for good (empty bin, its own emptying after `trash.days`, a phone's
"delete permanently"), the file stays and the next scan brings the photo back.

Decision: alpd notes, on the index, each imported file whose item is in the bin
(path, size, time). It erases the file only when all of this holds: the item
was noted in the bin; the service says it has no such item; the service keeps
no pictures of it; the file is under `Cameras/`, reached through no link, and
is unchanged. Notes are written before anything is erased, and are dropped with
a gallery restore or another import library. Snapshots are not touched.

Three rules keep an erase from taking the last copy:

- One lock (`import::WRITING`) is held by an import and its look, by a Secret
  folder move, and by the eraser while it erases. Both rewrite the file lists,
  and an import may be about to say "already there". Noting the bin needs no
  lock.
- A file an import finds in the archive already is written to
  `index/alp/files.kept` before it counts as done. The eraser drops those from
  its notes, so only binning the item again (after a restore) can erase the
  file. This was chosen over copying it again (a second copy of every known
  photo in the bin, which the bin search can miss by up to 60 s) and over
  restoring the gallery item (needs the service during an import, and undoes
  what the owner did).
- When an imported file is first noted in the bin, every disk's `done` list is
  removed and the removal synced; reading a disk looks at the bin first. Not
  only at the erase: a disk that skips a binned photo says "imported before",
  and may be wiped before the bin is emptied. The next import of a disk
  compares by SHA-256 (slower, once), keeps what is in the bin and copies what
  was erased.

The empty request notes the bin first and refuses (`gallery.bin_not_noted`)
when the service did not answer about every item. The lists are rewritten
once for all erased files; if that fails, or power goes first, the notes stay
and the next look finishes (a file that is gone counts as erased).

Not mounting the folders writable: the service could then erase the only copy
for its own reasons (a bug, a restore, a library removal).

Limits: a photo deleted for good less than a minute after it went to the bin,
or deleted without going there, keeps its file. When the service does not
answer while a disk is read, a photo binned in the minute before can still
count as "imported before". A file
kept because of an import shows up in the gallery again at the next scan.

VERIFY on a real photo service:
- a trashed imported item answers with `isTrashed: true`, `isOffline: false`
  and its `/archive/Cameras/...` path;
- the bin search (`trashedAt ne null`) lists it;
- once deleted, `GET /assets/{id}` answers "Not found or no asset.read access",
  and its pictures under `thumbs/` and `encoded-video/` are removed;
- the moving half of a live photo goes with its still;
- a scan does not take a binned item out of the bin.
