<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# Face model test kit (ADR 0052)

Runs the real YuNet and AuraFace models on public-domain photos (never the
family's own) and prints how well they and the family layer do.

1. Build: `cargo build --release -p alp-faces --features onnx`
2. ONNX Runtime 1.20 or newer: Debian/Ubuntu `libonnxruntime1.21`, or
   `pip install onnxruntime==1.21.1` in a venv and point `ORT_DYLIB_PATH` at
   its `onnxruntime/capi/libonnxruntime.so.1.21.1`.
   Python 3.14 has no onnxruntime 1.21.1 package. Take the library out of
   the official wheel for another Python instead (only the `.so` is used,
   never Python):
   ```
   pip download onnxruntime==1.21.1 --no-deps --only-binary=:all: \
       --python-version 3.12 --platform manylinux_2_27_x86_64 -d /tmp/ort
   mkdir -p ~/ort && cd ~/ort && python3 -m zipfile -e /tmp/ort/onnxruntime-1.21.1-*.whl .
   export ORT_DYLIB_PATH=~/ort/onnxruntime/capi/libonnxruntime.so.1.21.1
   ```
3. Models: `image/faces/fetch.sh ~/faces-models` (checks size and SHA-256).
4. Photos: `tools/faces/fetch-public-faces.py ~/faces-photos` (standard
   library only; edit `people.txt` to change who). Public domain and CC0
   only, from Wikimedia Commons. Each person's categories are read in order,
   then their own sub-categories (those named after the person and showing
   nobody else). It prints why files were left out, retries when Commons
   asks it to slow down, and keeps what it already downloaded when run
   again. It ends with a summary and fails when anyone got no photos (exit
   2) or fewer than 8 people got 10 photos or more (exit 1; change with
   `--min-people` and `--min-photos`).
5. Check and run:
   `target/release/alp-faces check-models --models ~/faces-models`
   `ORT_DYLIB_PATH=... target/release/alp-faces eval --models ~/faces-models ~/faces-photos`

`eval` keeps only photos with exactly one face, confirms the first 3 faces of
each person (`--confirm N`) and reports the rest. Run it with low priority on
a shared machine: `nice -n 19 ... --threads 2`.

`make-fake-models.py` writes stand-in models for the glue test in
`crates/alp-faces/src/onnx.rs` (not face models).
