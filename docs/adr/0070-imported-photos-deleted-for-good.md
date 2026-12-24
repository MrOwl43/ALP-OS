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

Not mounting the folders writable: the service could then erase the only copy
for its own reasons (a bug, a restore, a library removal).

Limits: a photo deleted for good less than a minute after it went to the bin,
or deleted without going there, keeps its file.

VERIFY on a real photo service:
- a trashed imported item answers with `isTrashed: true`, `isOffline: false`
  and its `/archive/Cameras/...` path;
- the bin search (`trashedAt ne null`) lists it;
- once deleted, `GET /assets/{id}` answers "Not found or no asset.read access",
  and its pictures under `thumbs/` and `encoded-video/` are removed;
- the moving half of a live photo goes with its still;
- a scan does not take a binned item out of the bin.
