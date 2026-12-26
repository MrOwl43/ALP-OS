<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# 0056 — Smart search with SigLIP2 and our own model server

- **Status:** accepted (owner, 2026-12-22: "start, I want as much smart search as possible
  in my test"; both models in 0.3: "the medium one too"; on by default for ratings 4 and up)
- **Date:** 2026-12-22
- **Spec reference:** block 8 (gallery), ADR 0015 (Immich, ML off), ADR 0039 (search),
  ADR 0050 (hardware rating), ADR 0052 (faces), `docs/research/ai-photo-search-licences.md`
- **Changes:** ADR 0015 (machine learning is no longer all off: smart search may be on);
  ADR 0050 (names the models for its search levels)

## Context

The gallery's smart search ("beach", "the red car") needs a model that turns a picture and a
search text into numbers that can be compared. ADR 0015 kept Immich's machine learning off
because its models' licences were unclear or non-commercial, and because its ML image is a
large Python container that downloads models at run time. ADR 0050 set the levels: ratings
2-3 no smart search, 4-6 a small model, 7-10 a medium model. Demo 0.28 says "Smart search
works in the gallery only".

## Options considered

1. **Immich's own ML container.** Heavy (Python, several GB), not shipped today, fetches
   models from the internet when it starts. Rejected.
2. **Our own search beside the gallery** (index and search in an ALP program). It would need
   its own index, resume and a search screen, and phones would not see it. Rejected for 0.3.
3. **Our own small model server that speaks the part of Immich's ML protocol smart search
   uses.** Immich keeps doing the work it already does well: it walks the library, keeps its
   place when stopped, stores the numbers in its Postgres (in the encrypted index), and
   searches from the web gallery and the phone app. **Chosen.**

## Decision

1. `alp-ml` (crate `crates/alp-ml`, Rust, ONNX Runtime from Debian as in ADR 0052) answers
   `GET /ping` and `POST /predict` for `clip` `visual` and `textual` only, on 127.0.0.1:3003.
   Faces, duplicates and text in pictures are refused (faces are `alp-faces`', ADR 0052).
2. Models, SigLIP2 (Google, Apache-2.0, trained on WebLI, multilingual), int8 ONNX exports
   from Hugging Face's onnx-community, pinned by size and SHA-256 (`image/ml/models.lock`):

   | Rating | Model (Immich name) | Numbers | Files on disk |
   |---|---|---|---|
   | 2-3 | none, smart search off | | 0 |
   | 4-6 | SigLIP2 base 224 (`ViT-B-16-SigLIP2__webli`) | 768 | about 412 MB |
   | 7-10 | SigLIP2 large 256 (`ViT-L-16-SigLIP2-256__webli`) | 1024 | about 888 MB more |

   The Immich names are ones Immich already knows with the same number count, so its
   database and search work unchanged.

   **Memory floor.** The rating adds up memory, threads, AVX2 and an SSD, so a 4 GB machine
   can rate 8 and a 2 GB one 7. The rating stays as it is; next to it, the model steps down
   when the memory (the kernel's MemTotal) cannot hold it: the medium model needs 7.5 GB
   ("8 GB"), the small one 3.5 GB ("4 GB"), below that none
   (`alp_ml::models::for_box`). These floors are estimates: the photo service and its
   database take about 1.5 GB, the system and the screen about 1 GB, the small model about
   1 GB and the medium about 2 GB. VERIFY with the test's memory figures.
3. **Both models ship in 0.3** (owner, 2026-12-22): the image is about 1.3 GB larger
   (412 MB small + 888 MB medium). Each box loads only the model for its rating.
4. The switch (Settings, Gallery, "Smart search") is **on by default** for ratings 4 and
   up, and absent below 4 (owner, 2026-12-22). Turning it off stops the server and the photo
   service's smart search; the numbers already stored stay in the encrypted index until the
   person chooses to remove them. *(2026-12-24)* On is not the same as running: `alp-ml` starts
   when the photo service answers and holds a first photo. In an empty gallery only the photo
   service's settings are written (one restart of it), so that no restart cuts off a phone's
   first upload.
5. Nothing is downloaded on the box. Models go into the image and are checked again before
   they are loaded.
6. The photo service sends `alp-ml` its preview of each photo, one at a time
   (`job.smartSearch.concurrency = 1`). `alp-ml` runs at the lowest CPU and disk priority,
   loads a model on first use and drops it after 10 idle minutes.
   *(2026-12-24, a laptop above 90 °C in the field)* Low priority is no limit when nothing else
   wants the processor, so `alp-ml` and `alp-faces` get one processor at most (`CPUQuota=100%`,
   one thread), a fifth of one from 85 °C until the computer is down to 75 °C, and the photo
   service gets one processor in that time (`crates/alp-core/src/live_heat.rs`). That smart
   search alone made that laptop hot is not proven: the photo service was starting too.
   *(2026-12-26)* The limits are other ones now: above 91 °C for a full minute, until 85 °C
   (ADR 0094).

## Consequences

- **Right-to-left search is not measured.** SigLIP2 is trained on many languages and its tokenizer has
  right-to-left pieces; how well a right-to-left "dog" or "beach" finds photos is unknown until the test (step 5 in
  `docs/plans/0.3-smart-search.md`, for both models). If right-to-left search is poor, a later step can translate the query
  on the box before searching.
- **Changing the model means a new index.** Numbers from one model mean nothing to another:
  a box whose rating moves between 6 and 7 (more memory, a new disk) changes model, and the
  photo service works through the whole library again.
  Immich resizes its table when the number count changes; whether it also starts the full
  run by itself is not checked (VERIFY), so alpd starts it ("smart search, all photos")
  after a model change.
- **Large archives.** The photo service resumes where it stopped; one photo at a time at idle
  priority. Rough cost on a 4-thread machine with the small model: VERIFY on a box (the
  test measures one photo; no load test is run). A terabyte archive of about 300,000 photos
  takes days at first, then only new photos.
- **Nothing readable leaves the encrypted index.** `alp-ml` stores nothing; the numbers live
  in Immich's Postgres in `/var/lib/alp-index`; the server only listens on loopback.
- **Tokenizer licence.** The tokenizer file is Gemma's vocabulary as shipped inside the
  Apache-2.0 SigLIP2 repository. VERIFY with the owner's lawyer that the repository's
  licence covers it for a device sold with it (the Gemma models have their own terms; the
  SigLIP2 repository states Apache-2.0).
- Our tokenizer and picture preparation are our own code, written to match Hugging Face's.
  The picture resize repeats Pillow's bilinear resize step for step and gives the same
  bytes (tests); the tokenizer gave the same ids on the real file.
- A short search can be wrapped in a caption ("a photo of ...", or the same caption in a right-to-left language) before it
  reaches the text model (always since ADR 0084): one right-to-left word
  can mean two things (one word for "mountains" also means "lifted"). It is turned on only if a
  measurement shows it helps.

## Addendum, 2026-12-24: it never answered (field report 0.3.4)

"Failed to search smart" on every search, and the same for "View similar photos". The unit
hides `/proc/meminfo` (`ProcSubset=pid`), and the server read it to choose its model from the
rating, so it ended at once on every computer. alpd only looked at whether the start command
worked, and switched the photo service's search on.

- alpd now also writes the model's name into `/run/alp/ml.env`, and the unit passes it on
  (`--model`). The server measures nothing any more.
- After a start alpd waits until the server answers `/ping`. No answer is a failure, and the
  photo service's search stays off.
- `/ping` is answered while a photo is being worked on.
- `tests/ci/t-gallery-01.sh` runs the real unit, models and photo service, and searches.
