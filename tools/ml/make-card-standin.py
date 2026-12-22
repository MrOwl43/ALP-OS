#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Write a stand-in for SigLIP2's picture side, with the same steps and sizes
but made-up numbers (it is NOT SigLIP2 and finds nothing), to try a graphics
card or Vulkan without downloading the real model (ADR 0060). Writes the
full-precision and the half-precision file; both give the same answer up to
rounding. Needs the `onnx` and `numpy` Python packages.

Usage: make-card-standin.py <out-dir> [layers] [width] [side]
       (default 12 768 224: the size of the small model)
"""
import os
import sys

import numpy as np
import onnx
from onnx import TensorProto as T
from onnx import helper as h
from onnx import numpy_helper as nh

out = sys.argv[1]
layers, d, side = [int(a) for a in (sys.argv[2:] + ["12", "768", "224"][len(sys.argv) - 2:])]
patch, heads, n = 16, d // 64, (side // 16) ** 2


def build(half):
    rng = np.random.default_rng(0)
    weights, nodes, count = [], [], [0]
    kind, number = (T.FLOAT16, np.float16) if half else (T.FLOAT, np.float32)

    def w(name, *shape, k=0.02):
        weights.append(nh.from_array((rng.standard_normal(shape) * k).astype(number), name))
        return name

    def const(name, value, dtype=None):
        weights.append(nh.from_array(np.array(value, dtype=dtype or number), name))
        return name

    def op(kind_, *inputs, **attrs):
        count[0] += 1
        name = f"{kind_}_{count[0]}"
        nodes.append(h.make_node(kind_, list(inputs), [name], name=name, **attrs))
        return name

    def linear(x, a, b, name):
        return op("Add", op("MatMul", x, w(name + ".w", a, b, k=1 / np.sqrt(a))), w(name + ".b", b))

    def norm(x, name):
        return op("LayerNormalization", x, const(name + ".s", np.ones(d)), w(name + ".b", d), axis=-1, epsilon=1e-6)

    def gelu(x):
        cube = op("Mul", op("Mul", x, x), x)
        t = op("Tanh", op("Mul", op("Add", x, op("Mul", cube, "c1")), "c2"))
        return op("Mul", op("Mul", x, "half"), op("Add", t, "one"))

    const("c1", 0.044715), const("c2", np.sqrt(2 / np.pi)), const("half", 0.5), const("one", 1.0)
    const("scale", 1 / np.sqrt(64))
    const("split", [0, -1, heads, 64], np.int64), const("join", [0, -1, d], np.int64)

    def attention(q, kv, name):
        q, k, v = (
            op("Transpose", op("Reshape", linear(x, d, d, f"{name}.{z}"), "split"), perm=[0, 2, 1, 3])
            for x, z in ((q, "q"), (kv, "k"), (kv, "v"))
        )
        a = op("Mul", op("MatMul", q, op("Transpose", k, perm=[0, 1, 3, 2])), "scale")
        a = op("MatMul", op("Softmax", a, axis=-1), v)
        return linear(op("Reshape", op("Transpose", a, perm=[0, 2, 1, 3]), "join"), d, d, name + ".o")

    x = op("Cast", "pixel_values", to=kind)
    x = op("Conv", x, w("patch", d, 3, patch, patch), w("patch.b", d), kernel_shape=[patch, patch], strides=[patch, patch])
    x = op("Transpose", op("Reshape", x, const("flat", [0, d, -1], np.int64)), perm=[0, 2, 1])
    x = op("Add", x, w("places", 1, n, d))
    for i in range(layers):
        y = norm(x, f"{i}.n1")
        x = op("Add", x, attention(y, y, f"{i}.a"))
        y = norm(x, f"{i}.n2")
        x = op("Add", x, linear(gelu(linear(y, d, 4 * d, f"{i}.m1")), 4 * d, d, f"{i}.m2"))
    x = norm(x, "post")
    batch = op("Gather", op("Shape", x), const("zero", [0], np.int64))
    probe = op("Expand", w("probe", 1, 1, d), op("Concat", batch, const("tail", [1, d], np.int64), axis=0))
    y = attention(probe, x, "pool")
    y = op("Add", y, linear(gelu(linear(norm(y, "pool.n"), d, 4 * d, "pool.m1")), 4 * d, d, "pool.m2"))
    y = op("Gather", y, const("first", 0, np.int64), axis=1)
    nodes.append(h.make_node("Cast", [y], ["pooler_output"], to=T.FLOAT))
    graph = h.make_graph(
        nodes,
        "stand_in",
        [h.make_tensor_value_info("pixel_values", T.FLOAT, ["batch", 3, side, side])],
        [h.make_tensor_value_info("pooler_output", T.FLOAT, ["batch", d])],
        weights,
    )
    return h.make_model(graph, opset_imports=[h.make_opsetid("", 18)], ir_version=10)


os.makedirs(out, exist_ok=True)
onnx.save(build(False), f"{out}/full.onnx")
onnx.save(build(True), f"{out}/half.onnx")
print(f"wrote {out}/full.onnx and half.onnx: {layers} layers, width {d}, side {side}")
