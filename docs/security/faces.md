<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Security review: face data, storage and deletion (ADR 0052)

Reviewed 2026-12-22 on branch claude/0.3-faces-immich, code as written; nothing here was
run on a box. Findings are numbered; **open** ones need a change or an owner decision.

## What is stored, where

| Data | Where | Protection |
|---|---|---|
| Embeddings, boxes, photo ids (`photos.bin`) | `/var/lib/alp-index/alp/faces` | encrypted index; 0600 files, 0700 folder; written atomically |
| Names, confirmations, "not this person" (`knowledge.txt`) | same | same; names as hex |
| Which Immich people/faces ALP made (`immich.txt`) | same | same |
| Faces (boxes, no embedding) and people (names) | Immich's database | encrypted index (ADR 0015) |
| Person thumbnails (face crops) | Immich's thumbnail folder | encrypted index |

## Findings

1. **OK** Off by default: nothing runs and nothing is stored until `alp-faces on`; the timer
   unit has `ConditionPathExists` on the switch and `sync` exits when it is missing.
2. **OK** Everything is inside the encrypted index; when the index is locked nothing can run
   (the timer is part of the photo service, which needs the index).
3. **OK** Deleting a person deletes, in order: ALP's faces for them in Immich, the Immich
   person (Immich removes its thumbnail), the confirmations and rejections; with
   `--forget-faces` also their embeddings. Turning off removes all ALP-made people and
   faces in Immich, then the three files and any half-written `.tmp` copy. People and
   faces the family drew themselves are left alone.
4. **OK** Ids from Immich go into request paths only after a strict UUID check; the stored
   map refuses anything else.
5. **OK** Logs hold counts and person numbers, never names, boxes or keys; errors from Immich
   carry only the status code.
6. **OK** The timer's unit gets the family key as a systemd credential, can write only its
   own folder, cannot see the index's secrets, TLS keys or the pool, reaches only
   localhost, has no capabilities and a system call filter.
7. **Open (owner), text ready for the screens:** Immich's database dumps go to the archive's `backups` folder (ADR 0015).
   They hold face boxes and people's names (no embeddings). A deleted person stays in older
   dumps until Immich's dump rotation drops them, and on an archive without encryption
   (ADR 0029) those dumps are readable files. Options: say so in the delete and turn-off
   texts; or remove the dumps that predate a deletion. Recommendation: say so in the text.
   Draft for the delete and turn-off screens: "Older backups of the photo service may still
   hold this name until they are replaced, usually within two weeks." (VERIFY Immich's dump
   retention on the box before showing a number.)
8. **Open:** if the index is a Btrfs volume with snapshots, deleted face files stay in
   older snapshots until they expire. Check the index layout; if it snapshots, exclude the
   faces folder (a subvolume of its own) or say so in the text.
9. **Closed in code, VERIFY on the box:** the run decodes JPEG previews made from photos
   anyone with the phone app can upload, so it runs as its own user `alp-faces` (fixed id
   58421, `image/faces/alp-faces.sysusers.conf`) inside the sandbox, with only its folder
   bound in. `alp-faces on` gives the folder to that user; commands alpd runs as root hand
   the files they write back to the folder's owner (`lchown`, never through a link).
10. **Open:** `MemoryDenyWriteExecute=yes` must be checked with Debian's ONNX Runtime; if it
    fails, drop only that line, not the others.
11. **OK** Model files are checked against pinned size and SHA-256 before use and loaded
    from memory (no swap between check and load).
