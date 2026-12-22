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
   their faces become unknown faces. Turning face recognition off deletes the knowledge file
   and all face data in Immich (wiring: open item 4).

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
4. **Immich wiring:** read faces and embeddings, write the family layer's names back
   (people and faces API), delete a person's data, and "turn off" = remove all faces.
   VERIFY the endpoints on 3.3.3.
5. **Screens** (demo first, i18n strings): the Settings > Photos switch, the People
   questions, delete a person. The 0.3 Settings screens belong to the UX work.
6. **alpd wiring** (`main.rs`, owned by the main agent): load and save the knowledge file
   with the index, run `family::organise` when idle.
