#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Compare alp-ml's own tokenizer and picture preparation with the
reference (Hugging Face `tokenizers` and Pillow + ONNX Runtime), on the real
SigLIP2 files (ADR 0056).

Needs a venv with: tokenizers, onnxruntime==1.21.1, numpy, Pillow.
Usage:
    compare.py small|medium <alp-ml binary> <models dir> <runtime lib> <photo.jpg>...
Checks:
  1. token ids: identical for every test text (English, Hebrew, mixed);
  2. text numbers: closeness at least 0.999 to the reference;
  3. picture numbers: closeness at least 0.99 to the reference.
Exit 1 on any failure.
"""
import json
import subprocess
import sys

import numpy as np
import onnxruntime as ort
from PIL import Image
from tokenizers import Tokenizer

TEXTS = ["dog", "a red car", "the beach at sunset", "כלב", "מכונית אדומה", "חוף ים בשקיעה",
         "my dog on the beach", "הכלב שלי בחוף", "Snow in JERUSALEM 2024", "  two   spaces "]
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
text_s = ort.InferenceSession(f"{d}/text_model_int8.onnx")
vis_s = ort.InferenceSession(f"{d}/vision_model_uint8.onnx")
fail = 0


def run(*args):
    out = subprocess.run([alp, *args, "--models", models, "--runtime", lib, "--rating", rating, *FORCE],
                         capture_output=True, text=True)
    if out.returncode:
        raise SystemExit(f"alp-ml {args[0]} failed: {out.stderr}")
    return json.loads(out.stdout)


def unit(v):
    v = np.asarray(v, dtype=np.float32).reshape(-1)
    return v / np.linalg.norm(v)


for t in TEXTS:
    clean = " ".join(t.split()).lower()
    ref = tok.encode(clean).ids  # includes the file's own special tokens
    ref = (ref[:63] + [1]) if (not ref or ref[-1] != 1) else ref[:64]
    ref = ref + [0] * (64 - len(ref))
    ours = run("tokens", t)
    same = ours == ref
    fail += not same
    print(f"{'ok  ' if same else 'FAIL'} tokens {t!r}: ours {ours[:12]} ref {ref[:12]}")
    if same:
        r = text_s.run(["pooler_output"], {"input_ids": np.array([ref], dtype=np.int64)})[0]
        c = float(unit(r) @ unit(run("embed-text", t)))
        fail += c < 0.999
        print(f"{'ok  ' if c >= 0.999 else 'FAIL'} text numbers {t!r}: closeness {c:.5f}")

for p in photos:
    img = Image.open(p).convert("RGB").resize((side, side), Image.BILINEAR)
    x = (np.asarray(img, dtype=np.float32) / 127.5 - 1.0).transpose(2, 0, 1)[None]
    r = vis_s.run(["pooler_output"], {"pixel_values": x})[0]
    c = float(unit(r) @ unit(run("embed-image", p)))
    fail += c < 0.99
    print(f"{'ok  ' if c >= 0.99 else 'FAIL'} picture numbers {p}: closeness {c:.4f}")

print(f"{tier}: " + ("ALL OK" if not fail else f"{fail} FAILED"))
raise SystemExit(1 if fail else 0)
