<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# People in photos: what is wired, and what is still open (ADR 0052)

Written 2026-12-22 on branch `faces-wire`. Nothing here was run on a box, in an image build or
in a VM; the code is tested with stand-in programs only. Read with `docs/security/faces.md`.

## What is wired

- **Screen:** Settings > Advanced > Phones and gallery > "People in photos". The row shows only
  when the box has face recognition (the state's feature `faces`).
- **alpd** (`crates/alp-core/src/live_faces.rs`): the eight calls of
  `docs/plans/0.3-faces-screens.md`, signed-in console and open index only. It runs
  `/usr/bin/alp-faces` with one argument each, no shell, an empty environment, a time limit and
  a size limit, and passes on only answers it could read as JSON. Names, ids and answers are
  checked again. Turning off and removing a person need the ALP-OS Password, checked by alpd
  with the same back-off as deleting photos. The program runs as the user `alp-faces` (58421)
  inside the timer's own sandbox (`systemd-run`, every sandbox line of the service), for every
  call but "on". A face picture is served only for a photo named in the last review, only as a
  JPEG of at most 4 MiB; the list is forgotten when the console locks or faces are turned off.
  Without the program every call says "not part of this version" (ALP-APP-100).
- **Off by default:** nothing runs until the person turns it on in the page. The timer has no
  install section, so no preset can start it; alpd starts it only while faces are on and the
  photo service runs. Turning off stops the timer and any run first, then erases in the
  background; if the photo service did not answer, alpd tries again every 10 minutes.
- **Image** (installed profile only): `alp-faces` built for glibc in the same pinned Debian
  container as the screen, the two models checked against `image/faces/models.lock`,
  `libonnxruntime1.21`, the user `alp-faces` (58421), the service and the timer.
- **Firewall:** the face user may open only 127.0.0.1:2283 (the photo service) on this computer.

## Open points the owner should see

1. **Password for turning off and removing a person: closed.** The screen sends it, alpd checks
   it (wrong passwords count towards the wait, as everywhere). Rename, naming a group and the
   Yes/No answers ask none (nothing is lost).
2. **Snapshots (faces.md, 8):** the index is Btrfs, but no code takes snapshots of it today
   (checked by search), so deleted face files are really gone. If index snapshots are added
   later, the face folder must be left out of them.
3. **Fixed user (faces.md, 9):** uid/gid 58421 is free. Taken: 50000 (photo service),
   50001-55096 (its containers), 58413-58415 (terminal, remote access, terminal user),
   200000-265535 (terminal user's containers). Still to check on a box: the folder really
   belongs to `alp-faces` after "on", and the timer's run can read and write it.
4. **`MemoryDenyWriteExecute` (faces.md, 10):** left on. Check on a box that Debian's ONNX
   Runtime runs with it; if not, drop only that line.
5. **Accuracy on real photos:** still not measured (waits for the owner's computer). Until
   then, how often it mixes up two people is unknown.
6. **Package not checked against Debian:** this session could not reach packages.debian.org or
   snapshot.debian.org. ADR 0052 names `libonnxruntime1.21` 1.21.0+dfsg-1. The first image
   build will fail loudly if the package is not in the snapshot.
7. **Root only for "on": closed in code, VERIFY on the box.** Review, answers, delete and off
   run as `alp-faces` in the sandbox. "On" stays root because it creates the face folder inside
   the index (owned by root) and gives it to `alp-faces`; it reads no photo and asks the photo
   service nothing. To check on a box: `systemd-run` accepts every sandbox property, passes the
   program's exit code back (`--wait`), and the screen's calls still answer within its
   20 seconds (starting a sandboxed run takes a moment).
8. **Image size:** the system image grows by about 280 MB (mostly the AuraFace model). Check
   T-BUDGET-01 (4 GB limit) on the next installed build.
9. **Not on the frozen live stick:** the live profile (Chromium kiosk, frozen at 0.2.7) has no
   People page, so face recognition is not installed there.
