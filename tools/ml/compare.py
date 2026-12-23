#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Compare alp-ml with the reference (Hugging Face `tokenizers`, Pillow and
ONNX Runtime in Python) on the real SigLIP2 files (ADR 0056), and say which
part a difference comes from.

Needs a venv with: tokenizers, onnxruntime==1.21.1 (the version on the box),
numpy, Pillow.
Usage:
    compare.py small|medium <alp-ml binary> <models dir> <runtime lib> <photo.jpg>...
Checks:
  1. token ids: identical for every test text (English, right-to-left, mixed);
  2. text numbers: closeness at least 0.999 to the reference;
  3. picture input: alp-ml's prepared pixels identical to Pillow's (at most
     one level apart anywhere);
  4. picture numbers: closeness at least 0.99 to the reference.
For each photo it also prints where a gap comes from:
  "prep" = reference model on alp-ml's pixels vs on Pillow's pixels,
  "runtime" = alp-ml vs the reference model on the same (alp-ml's) pixels.
Exit 1 on any failure.
"""
import glob
import json
import os
import subprocess
import sys
import tempfile

import numpy as np
import onnxruntime as ort
from PIL import Image
from tokenizers import Tokenizer

TEXTS = ["dog", "a red car", "the beach at sunset", "μνβ", "ομζρκΓ αδζοε", "θζυ κξ βΒωκτε",
         "my dog on the beach", "εμνβ Βνκ βθζυ", "Snow in TOKYO 2024", "  two   spaces "]
TIERS = {  # dir, picture side, a rating that picks it
    "small": ("siglip2-base-224", 224, "5"),
    "medium": ("siglip2-large-256", 256, "8"),
}
# The test machine may have under 7.5 GB; the medium model is wanted anyway.
FORCE = ["--memory-bytes", "16000000000"]
tier, alp, models, lib, photos = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5:]
sub_dir, side, rating = TIERS[tier]
d = f"{models}/{sub_dir}"
tok = Tokenizer.from_file(f"{d}/tokenizer.json")
text_s = ort.InferenceSession(glob.glob(f"{d}/text_model_*.onnx")[0], providers=["CPUExecutionProvider"])
vision_file = glob.glob(f"{d}/vision_model_*.onnx")[0]
vis_s = ort.InferenceSession(vision_file, providers=["CPUExecutionProvider"])
print(f"{tier}: reference ONNX Runtime {ort.__version__}, picture model {os.path.basename(vision_file)}")
fail = 0


def run(*args, extra=True):
    cmd = [alp, *args] + (["--models", models, "--runtime", lib, "--rating", rating, *FORCE] if extra else [])
    out = subprocess.run(cmd, capture_output=True, text=True)
    if out.returncode:
        raise SystemExit(f"alp-ml {args[0]} failed: {out.stderr}")
    return out.stdout


def unit(v):
    v = np.asarray(v, dtype=np.float32).reshape(-1)
    return v / np.linalg.norm(v)


def pooled(session, name, x):
    return unit(session.run(["pooler_output"], {name: x})[0])


for i, t in enumerate(TEXTS):
    clean = " ".join(t.split()).lower()
    enc = tok.encode(clean)
    # The file's own special tokens, cutting and padding are the reference.
    # If the file does not pad, pad with 0 to 64; nothing else is added.
    ref = list(enc.ids)[:64]
    ref += [0] * (64 - len(ref))
    ours = json.loads(run("tokens", t))
    same = ours == ref
    fail += not same
    print(f"{'ok  ' if same else 'FAIL'} tokens #{i}: ours {ours[:12]} ref {ref[:12]}")
    if same:
        r = pooled(text_s, "input_ids", np.array([ref], dtype=np.int64))
        c = float(r @ unit(json.loads(run("embed-text", t))))
        fail += c < 0.999
        print(f"{'ok  ' if c >= 0.999 else 'FAIL'} text numbers #{i}: closeness {c:.5f}")

with tempfile.TemporaryDirectory() as tmp:
    raw = os.path.join(tmp, "pixels.f32")
    for p in photos:
        img = Image.open(p).convert("RGB").resize((side, side), Image.BILINEAR)
        ref_x = (np.asarray(img, dtype=np.float32) / 127.5 - 1.0).transpose(2, 0, 1)[None]
        run("pixels", str(side), p, raw, extra=False)
        our_x = np.fromfile(raw, dtype="<f4").reshape(1, 3, side, side)
        levels = float(np.abs(our_x - ref_x).max() * 127.5)
        fail += levels > 1.01
        print(f"{'ok  ' if levels <= 1.01 else 'FAIL'} picture input {p}: most apart {levels:.2f} levels")
        ours = unit(json.loads(run("embed-image", p)))
        ref = pooled(vis_s, "pixel_values", ref_x)
        ref_on_ours = pooled(vis_s, "pixel_values", our_x)
        c = float(ref @ ours)
        fail += c < 0.99
        print(f"{'ok  ' if c >= 0.99 else 'FAIL'} picture numbers {p}: closeness {c:.4f} "
              f"(prep {float(ref @ ref_on_ours):.4f}, runtime {float(ref_on_ours @ ours):.4f})")

print(f"{tier}: " + ("ALL OK" if not fail else f"{fail} FAILED"))
raise SystemExit(1 if fail else 0)
