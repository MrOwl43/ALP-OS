<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Face model test kit (ADR 0052)

Runs the real YuNet and AuraFace models on public-domain photos (never the
family's own) and prints how well they and the family layer do.

1. Build: `cargo build --release -p alp-faces --features onnx`
2. ONNX Runtime 1.20 or newer: Debian/Ubuntu `libonnxruntime1.21`, or
   `pip install onnxruntime==1.21.1` in a venv and point `ORT_DYLIB_PATH` at
   its `onnxruntime/capi/libonnxruntime.so.1.21.1`.
3. Models: `image/faces/fetch.sh ~/faces-models` (checks size and SHA-256).
4. Photos: `tools/faces/fetch-public-faces.py ~/faces-photos` (standard
   library only; edit `people.txt` to change who).
5. Check and run:
   `target/release/alp-faces check-models --models ~/faces-models`
   `ORT_DYLIB_PATH=... target/release/alp-faces eval --models ~/faces-models ~/faces-photos`

`eval` keeps only photos with exactly one face, confirms the first 3 faces of
each person (`--confirm N`) and reports the rest. Run it with low priority on
a shared machine: `nice -n 19 ... --threads 2`.

`make-fake-models.py` writes stand-in models for the glue test in
`crates/alp-faces/src/onnx.rs` (not face models).
