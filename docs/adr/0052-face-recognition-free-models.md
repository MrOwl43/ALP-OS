<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0052 — Face recognition with free models and a family layer

- **Status:** accepted in part (owner, 2026-12-22: free models only, YuNet + AuraFace,
  family layer); items marked *proposed* wait for the owner or a later step
- **Date:** 2026-12-22
- **Spec reference:** block 8 (gallery), ADR 0015 (Immich, ML off), ADR 0039 (search),
  ADR 0050 (hardware rating), `docs/research/ai-photo-search-licences.md`

## Context

The gallery's "People" feature needs a face finder and a face recogniser. Immich's default
models (InsightFace `buffalo_l`) are for non-commercial research only, so ALP-OS keeps
Immich's machine learning off (ADR 0015, research note 2026-11-26). The owner asked for the
best solution that costs nothing, and approved this one on 2026-12-22.

Published figures (LFW / CFP-FP side views / AgeDB age gaps), not measured by us:

| Model | Scores | Licence of the model file |
|---|---|---|
| InsightFace buffalo_l | 99.83 / 99.33 / 98.23 | non-commercial research only |
| InsightFace buffalo_s | 99.70 / 98.00 / 96.58 | non-commercial research only |
| AuraFace v1 | 99.65 / 95.19 / 96.10 | Apache-2.0 |
| dlib ResNet v1 | 99.38 (LFW only) | public domain |
| OpenCV Zoo SFace | about 99.40 (LFW only) | Apache-2.0 |

AuraFace is about at buffalo_s level except on side views. A family archive has few people,
each seen many times, so the system can make up much of the gap around the model.

## Options considered

1. **Buy an InsightFace licence.** Best accuracy; costs money. Rejected by the owner.
2. **Let each family download buffalo_l itself.** Legally doubtful for a box that is sold and
   built to use it. Rejected.
3. **Distil or fine-tune our own model from buffalo_l.** A derivative of a research-only
   model. Rejected.
4. **Free models plus a family layer.** Chosen.

## Decision

1. **Models.** YuNet 2023mar (OpenCV Zoo, MIT) finds faces and five face points; AuraFace v1
   (Apache-2.0, recognition file only) turns each aligned face into 512 numbers. The
   AuraFace repository also carries InsightFace's own detector and helper files; those are
   research-only and are never used or shipped.
2. **Family layer** (`crates/alp-faces`, model-independent): several reference faces per
   person; only good faces (score, size, frontal) name a person or start a group alone; a
   person appears once per photo; faces in a burst (photos seconds apart) that look alike
   are treated as one; family confirmations, "not this person" and "not a face" always win;
   borderline cases become questions ("Is this Dana?") instead of guesses.
3. **Same model on every hardware level**, so the face index moves between boxes. Faces are
   offered where smart search is (hardware rating 4 and up, ADR 0050); slower machines
   only take longer, in the background while idle. *Proposed:* rating 2-3 gets no faces.
4. **Off by default** (*proposed*): the family turns on "Recognise people" in Settings >
   Photos. Face data is sensitive; nothing is scanned before that choice.
5. **Storage.** What the family taught (names, confirmations, rejections) is one file in the
   encrypted index, `/var/lib/alp-index/alp/faces/knowledge.txt`, mode 0600, written
   atomically; names are stored as hex. Face boxes and embeddings stay in Immich's
   database, which already lives in the same encrypted index (ADR 0015 decision 5). Nothing
   leaves the box.
6. **Deleting.** Deleting a person removes them and everything the family said about them;
   their faces become unknown faces (or, with "forget their faces", are removed from the
   photos file). Turning face recognition off removes every person and face ALP-OS made in
   Immich and erases the three face files (`alp-faces off`).
7. **Immich link through its public API only** (decided 2026-12-22; Immich 3.3.3 sources
   read at tag v3.3.3). Immich's machine learning stays off and nothing in Immich changes.
   `alp-faces sync` lists the family account's photos (`POST /search/metadata`, newest
   first), fetches each new or changed photo's preview (`GET /assets/{id}/thumbnail`), finds
   and describes the faces itself, and writes the outcome as people (`POST /people`) and
   faces drawn by hand (`POST /faces`: box and person, no embedding). Suggested groups are
   unnamed Immich people. What the family does in the Immich app is read back as answers:
   rename, delete a person, move a face (a confirmation, or the face becomes theirs),
   remove a face ("not a face"), name a suggested group (confirms it). ALP only changes or
   deletes people and faces it created (`immich.txt`). Immich's web gallery shows People
   whenever people exist (explore page `hasPeople`), so its face recognition switch can stay
   off. Rejected: ALP as Immich's machine-learning service (`/predict`): an internal
   protocol, the container would need a path to the host's loopback, and Immich's own
   clustering would replace the family layer.

## Evidence

- Model licences and figures: InsightFace README and model zoo; Hugging Face model cards
  `fal/AuraFace-v1` (Apache-2.0, "a commercial dataset comprising face images from various
  sources"), `opencv/face_detection_yunet` (MIT), `opencv/face_recognition_sface`
  (Apache-2.0; paper trained on CASIA-WebFace, VGGFace2, MS-Celeb-1M); dlib-models README
  (public domain); read 2026-12-22.
- YuNet decoding: OpenCV `modules/objdetect/src/face_detect.cpp` (4.x).
- Alignment template: the standard ArcFace five points (InsightFace `face_align.py`).
- Tests: `crates/alp-faces` unit tests (32) with made-up embeddings and stand-in models; no
  real model has been run (the model files could not be downloaded in the session that
  wrote this).

## Consequences

- **Training data is unsettled law.** Almost every face model, the free ones too, was
  trained on face sets with non-commercial terms (YuNet: WIDER FACE, CC BY-NC-ND 4.0;
  AuraFace's set is not named). The model files' own licences are open. A lawyer should look
  at this before ALP-Box is sold.
- AuraFace is weaker on side views and its card says results may vary by ethnicity. The
  family layer is built to cover that; how much it covers is not measured yet.

## Open items

1. **Comparison test** on public-domain photos (not the family's), to measure the gap and
   tune the thresholds in `family::Settings` and `detect::QualityLimits`. Needs Hugging Face
   access; can run on the owner's server. Owner has not decided.
2. **Model files** (done 2026-12-22, first real download still to confirm):
   `image/faces/models.lock` pins size and SHA-256 from Hugging Face's API for YuNet
   (232589 bytes) and AuraFace `glintr100.onnx` (260694151 bytes); `image/faces/fetch.sh`
   downloads and checks them; `alp-faces` checks again before loading. Still to check:
   AuraFace's input layout (RGB like Immich's ArcFace loader is assumed), its output size
   (512), and that the file differs from InsightFace's own `antelopev2/glintr100.onnx`.
   The image build must call `fetch.sh` and install the files in `/usr/lib/alp/faces`.
3. **Runtime** (decided 2026-12-22, owner: "build everything that is missing"): ONNX Runtime
   through `ort` 2.0.0-rc.9 (MIT OR Apache-2.0, ONNX Runtime 1.20 API) with `load-dynamic`,
   opening Debian trixie's `libonnxruntime1.21` (1.21.0+dfsg-1, MIT) at run time; no
   download at build or run time. `alp-faces` is the only program that links it and must be
   built for the glibc target (the musl static build cannot open a shared library). JPEG
   previews are decoded with `zune-jpeg` 0.5.17. Tested only with stand-in models and the
   pip build of ONNX Runtime 1.21.1.
4. **Immich link** (built 2026-12-22, `immich.rs`): VERIFY on CI against Immich 3.3.3 the
   paging fields of `GET /people` and `POST /search/metadata`, the reassign call
   (`PUT /faces/{person}` with the face id), `DELETE /people/{id}` with an empty body, that a
   preview is JPEG with `Accept: application/json`, that the family key's rights cover every
   call, and that the phone app shows People made this way.
5. **Screens** (built 2026-12-22, branch claude/0.3-faces-screens): Advanced > Phones and
   gallery > People in photos, from the 0.28 demo's Settings patterns only (owner,
   2026-12-22: the design follows the final HTML demo). `alp-faces review` gives the page's
   lists; `rename`, `name-group`, `answer` and `delete-person` take the family's answers and
   never wait for a running sync (inbox). What the demo did not have is listed for the
   owner's approval in `docs/plans/0.3-faces-screens.md`.
6. **Wiring** (owned by the main agent): build `alp-faces` for the glibc target; install it,
   `image/faces/alp-faces-sync.{service,timer}` and the models; alpd starts the timer with
   the photo service and serves the screen's calls (`docs/plans/0.3-faces-screens.md`).

## Large archives (owner, 2026-12-22: hundreds of GB to terabytes)

Built now: a photo is analysed once and again only when its checksum changes; progress is
saved every 25 photos, so a restart or power cut loses at most that; each run works for up
to 30 minutes, newest photos first, at idle CPU and disk priority with a memory cap; when the
archive disk goes away the photo service stops, the run fails without losing state and the
next run carries on.

Done 2026-12-22 (branch claude/0.3-faces-scale):

| What | Before | Now |
|---|---|---|
| Saving progress | the whole photos file rewritten every 25 photos | `photos.log`: each change appends a small record; rewritten once when over half is outdated; a record cut by a power cut is dropped |
| Vectors in memory and on disk | 4 bytes a number (2 KB a face) | 1 byte a number (`family::quantise`, cosines change under 0.01): about 0.55 KB a face with its box |
| Deciding who is who | over every face on every run | only when the run caught up with the archive, the family changed something, or once a day |
| Reading the family's changes | every photo with ALP faces on every run | only people whose photo count changed (`/people/{id}/statistics`), everything once a day |
| A run's length | 200 photos | 30 minutes (`--minutes`), newest photos first |
| New groups | unbounded (archives full of strangers) | at most 1,000 per pass (`max_new_groups`); bursts compare at most 50 neighbours |
| Face lookups when writing to Immich | one search over all faces per face | one map built per run |

Still grows with the archive: memory of a run, about 0.55 KB a face plus about 0.2 KB a
photo while the photos file is open (100,000 photos with 150,000 faces: about 100 MB;
1,000,000 photos: about 1 GB, so only on the top hardware level); the full photo list read
once per run (one call per 500 photos); the daily decision over all faces (faces x people x
up to 8 reference faces). If real archives show these too large, the next steps are a
"changed since" cursor for the list and an incremental decision that keeps each face's
result and looks only at new faces and at faces near a family answer.

Numbers to measure on real hardware: photos per hour per hardware level, memory of a run,
length of a run with nothing new, calls to the photo service per run, size of the face
files per 10,000 photos.
