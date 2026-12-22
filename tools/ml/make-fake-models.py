#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Write stand-in SigLIP2-shaped ONNX models and a tiny tokenizer.json, for
the ignored glue test in crates/alp-ml/tests/engine.rs. They are NOT
SigLIP2: the picture side averages each colour and multiplies by a fixed
3 x 8 table; the text side multiplies the 64 ids by a fixed 64 x 8 table.
Both outputs are called pooler_output, as in the real exports. Needs the
`onnx`, `numpy` and `Pillow` Python packages. Also writes red.jpg, a plain
red 40 x 30 picture.

Usage: make-fake-models.py <out-dir>
"""
import json
import os
import sys

import numpy as np
import onnx
from onnx import TensorProto, helper, numpy_helper

out = sys.argv[1]
os.makedirs(out, exist_ok=True)
side, dims, length = 32, 8, 64

w = np.zeros((3, dims), dtype=np.float32)
w[0, 0], w[1, 1], w[2, 2] = 1.0, 1.0, 1.0
vision = helper.make_graph(
    [
        helper.make_node("ReduceMean", ["pixel_values", "axes"], ["mean"], keepdims=0),
        helper.make_node("MatMul", ["mean", "w"], ["pooler_output"]),
    ],
    "fake_vision",
    [helper.make_tensor_value_info("pixel_values", TensorProto.FLOAT, [1, 3, side, side])],
    [helper.make_tensor_value_info("pooler_output", TensorProto.FLOAT, [1, dims])],
    [numpy_helper.from_array(np.array([2, 3], dtype=np.int64), "axes"), numpy_helper.from_array(w, "w")],
)
onnx.save(helper.make_model(vision, opset_imports=[helper.make_opsetid("", 18)], ir_version=8), f"{out}/vision.onnx")

t = np.zeros((length, dims), dtype=np.float32)
for i in range(dims):
    t[i, i] = 1.0
text = helper.make_graph(
    [
        helper.make_node("Cast", ["input_ids"], ["f"], to=TensorProto.FLOAT),
        helper.make_node("MatMul", ["f", "t"], ["pooler_output"]),
    ],
    "fake_text",
    [helper.make_tensor_value_info("input_ids", TensorProto.INT64, [1, length])],
    [helper.make_tensor_value_info("pooler_output", TensorProto.FLOAT, [1, dims])],
    [numpy_helper.from_array(t, "t")],
)
onnx.save(helper.make_model(text, opset_imports=[helper.make_opsetid("", 18)], ir_version=8), f"{out}/text.onnx")

vocab = {"<pad>": 0, "<eos>": 1, "<bos>": 2, "<unk>": 3}
for b in range(256):
    vocab[f"<0x{b:02X}>"] = 4 + b
for i, tok in enumerate(["▁", "d", "o", "g", "og", "dog"]):
    vocab[tok] = 260 + i
with open(f"{out}/tokenizer.json", "w", encoding="utf-8") as f:
    json.dump(
        {
            "normalizer": {"type": "Replace", "pattern": {"String": " "}, "content": "▁"},
            "pre_tokenizer": None,
            "model": {"type": "BPE", "vocab": vocab, "merges": ["o g", "d og"],
                      "unk_token": "<unk>", "byte_fallback": True},
        },
        f,
        ensure_ascii=False,
    )
from PIL import Image

Image.new("RGB", (40, 30), (255, 0, 0)).save(f"{out}/red.jpg", quality=95)
print(f"wrote {out}/vision.onnx, text.onnx, tokenizer.json, red.jpg")
