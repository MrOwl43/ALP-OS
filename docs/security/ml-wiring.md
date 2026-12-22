<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Smart search: what is wired, and what is still open (ADR 0056)

Written 2026-12-22 on branch `ml-wire`. Nothing here was run on a box, in an image build or in
a VM; the code is tested with a stand-in for systemd, the files and the photo service.

## What is wired

- **Screen:** Settings > Advanced > Phones and gallery > "Smart search", a switch row. It hides
  itself where the computer cannot run smart search (rating below 4, too little memory) and
  where the image has no `alp-ml` (feature `smart_search`).
- **alpd** (`crates/alp-core/src/live_ml.rs`): `ml/status`, `ml/on`, `ml/off`, signed-in console
  and open index only. The steps come from `alp_ml::switch` with the start gate `NoGate`
  (`live_ml::gate()`, the one place the graphics card work plugs in later).
- **On by default** (owner, 2026-12-22): once, the first time the index is open on a box that
  can run it. A person's "off" is remembered and kept. Faces stay off.
- **Model server:** `alp-ml.service` has no `[Install]`. alpd writes `/run/alp/ml.env` and
  starts the server only while the switch is on and the photo service runs, and stops it when
  either stops.
- **Photo service:** reads `/run/alp/immich/immich.json`. `alpctl live immich prepare` copies the
  image's file there when it is missing (machine learning off), and alpd rewrites it on on and
  off, then restarts only the server container, and only when the file changed. The pod
  forwards its 127.0.0.1:3003 to the host's (`Network=pasta:-T,3003`). The smart search job is
  started with alpd's own key (`PUT /api/jobs/smartSearch`).
- **Firewall:** only root (alpd's check) and uid 50000 (the photo service's pasta) may connect
  to 127.0.0.1:3003.
- **Image** (installed profile only): `alp-ml` built for glibc in the screen's pinned container,
  both models (the medium model's `tokenizer.json` is a link to the small one's, same SHA-256),
  the user `alp-ml` (58422, checked free) and the unit.

## Open points the owner should see

1. **The pod's network change affects every box, also with smart search off.** If this podman
   does not accept `pasta:-T,3003`, the photo service would not start at all. CI's photo
   service tests (T-IMMICH-01) must pass before this goes to a box. Then check on a box that
   `podman exec immich-server curl -s http://127.0.0.1:3003/ping` prints `pong`.
2. **The settings file moved** from `/usr/share` to `/run`. If it were ever missing, the server
   container would not start; `prepare` writes it before every start of the photo service.
3. **Who may start the job:** the family key has no job rights, on purpose (review H2), and stays
   so. alpd's own key (all rights, kept in the index) starts the job, with the same call the
   gallery restore already uses. Not checked against Immich's v3.3.3 source this session
   (GitHub and Immich's site were not reachable); the shape of `GET /api/jobs` used for
   "indexing" is a guess until a box shows it.
4. **Turning on or off restarts the photo service's server** (about a minute). An upload that
   runs then is retried by the phone.
5. **`MemoryDenyWriteExecute`** with Debian's ONNX Runtime: check on a box, as for faces.
6. **Search quality and memory** are not measured yet (the test task in the plan).
7. **Image size:** about 1.3 GB more (both models). Check T-BUDGET-01 (4 GB limit).
8. **Live activity panel (ADR 0061):** not merged yet. Until it is, the indexing shows only on
   the Smart search row's line.
