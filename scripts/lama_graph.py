#!/usr/bin/env python3
"""Makes crates/panocore/assets/lama_graph.onnx from the public LaMa export.

    pip install onnx onnxruntime numpy
    python3 scripts/lama_graph.py lama_fp32.onnx crates/panocore/assets/lama_graph.onnx

The export (https://huggingface.co/Carve/LaMa-ONNX) computes its Fourier
transforms with products of 5-dimensional tensors, which DirectML refuses. Here:
  1. everything that does not depend on the picture is computed once (the size
     of the picture is fixed);
  2. each Fourier unit becomes a dozen ordinary matrix products:
     rfft2 -> convolution -> irfft2, with constant cosine and sine tables;
  3. the weights are not copied: the result points into the original file, by
     offset, and must be placed next to it.
"""
import collections
import re
import sys
import tempfile

import numpy as np
import onnx
import onnxruntime as ort
from onnx import TensorProto, helper, numpy_helper

SIZE = 512


def fold(model):
    """Keeps only the operations that depend on the picture."""
    g = model.graph
    known = {t.name for t in g.initializer}
    live, nodes = {"image", "mask"}, []
    for n in g.node:
        if n.op_type != "Shape" and any(i in live for i in n.input):
            live.update(n.output)
            nodes.append(n)
    need = list(dict.fromkeys(i for n in nodes for i in n.input if i and i not in live and i not in known))
    probe = onnx.ModelProto()
    probe.CopyFrom(model)
    del probe.graph.output[:]
    probe.graph.output.extend(onnx.ValueInfoProto(name=i) for i in need)
    with tempfile.NamedTemporaryFile(suffix=".onnx") as f:
        onnx.save(probe, f.name)
        so = ort.SessionOptions()
        so.graph_optimization_level = ort.GraphOptimizationLevel.ORT_DISABLE_ALL
        run = ort.InferenceSession(f.name, so, providers=["CPUExecutionProvider"])
        values = run.run(None, {"image": np.zeros((1, 3, SIZE, SIZE), np.float32), "mask": np.ones((1, 1, SIZE, SIZE), np.float32)})
    del g.node[:]
    g.node.extend(nodes)
    g.initializer.extend(numpy_helper.from_array(np.asarray(v), k) for k, v in zip(need, values))
    for v in list(g.input) + list(g.output):
        for d, x in zip(v.type.tensor_type.shape.dim, (1, 1 if v.name == "mask" else 3, SIZE, SIZE)):
            d.ClearField("dim_param")
            d.dim_value = x
    del g.value_info[:]


def tables(n, k):
    a = 2 * np.pi * np.outer(np.arange(n), np.arange(k)) / n
    f = 2 * np.pi * np.outer(np.arange(n), np.arange(n)) / n
    w = np.full(k, 2.0)  # half of the spectrum stands for the other half
    w[[0, -1]] = 1
    r = np.sqrt(n)
    t = {
        "dft_c": np.cos(a) / r, "dft_s": -np.sin(a) / r,
        "dft_ch": np.cos(f) / r, "dft_sh": np.sin(f) / r,
        "idft_c": (w * np.cos(a)).T / r, "idft_s": -(w * np.sin(a)).T / r,
    }
    return {name: v.astype(np.float32) for name, v in t.items()}


def rewrite_fourier(model, n=64, channels=192):
    k = n // 2 + 1
    g = model.graph
    init = {t.name for t in g.initializer}
    users = collections.defaultdict(list)
    for node in g.node:
        for i in node.input:
            users[i].append(node.name)
    units = collections.OrderedDict()
    for node in g.node:
        m = re.match(r"(.*/convg2g/fu)/", node.name)
        if m:
            units.setdefault(m[1], []).append(node)
    replaced, gone = {}, set()
    for prefix, nodes in units.items():
        names = {x.name for x in nodes}
        made = {o for x in nodes for o in x.output}
        (x,) = {i for y in nodes for i in y.input if i not in made and i not in init}
        (conv,) = [y for y in nodes if y.op_type == "Conv"]
        (relu,) = [y for y in nodes if y.op_type == "Relu"]
        core = [y for y in nodes if y.op_type in ("Conv", "BatchNormalization", "Relu")]
        (out,) = [o for y in nodes for o in y.output if any(u not in names for u in users[o])]
        q = lambda s: f"{prefix}/pc_{s}"
        op = lambda kind, i, o, **a: helper.make_node(kind, i, [o], name=o + "_n", **a)
        before = [
            op("MatMul", [x, "dft_c"], q("a")), op("MatMul", [x, "dft_s"], q("b")),
            op("MatMul", ["dft_ch", q("a")], q("ca")), op("MatMul", ["dft_sh", q("b")], q("sb")),
            op("MatMul", ["dft_ch", q("b")], q("cb")), op("MatMul", ["dft_sh", q("a")], q("sa")),
            op("Add", [q("ca"), q("sb")], q("re")), op("Sub", [q("cb"), q("sa")], q("im")),
            # real and imaginary parts side by side, channel by channel
            op("Reshape", [q("re"), "to_flat"], q("ref")), op("Reshape", [q("im"), "to_flat"], q("imf")),
            op("Concat", [q("ref"), q("imf")], q("two"), axis=2), op("Reshape", [q("two"), "to_pairs"], q("spec")),
        ]
        conv.input[0] = q("spec")
        after = [
            op("Reshape", [relu.output[0], "to_two"], q("t2")),
            op("Gather", [q("t2"), "at0"], q("r0"), axis=2), op("Gather", [q("t2"), "at1"], q("i0"), axis=2),
            op("Reshape", [q("r0"), "to_map"], q("r1")), op("Reshape", [q("i0"), "to_map"], q("i1")),
            op("MatMul", ["dft_ch", q("r1")], q("cr")), op("MatMul", ["dft_sh", q("i1")], q("si")),
            op("MatMul", ["dft_ch", q("i1")], q("ci")), op("MatMul", ["dft_sh", q("r1")], q("sr")),
            op("Sub", [q("cr"), q("si")], q("r2")), op("Add", [q("ci"), q("sr")], q("i2")),
            op("MatMul", [q("r2"), "idft_c"], q("yr")), op("MatMul", [q("i2"), "idft_s"], q("yi")),
            op("Add", [q("yr"), q("yi")], out),
        ]
        replaced[nodes[0].name] = before + core + after
        gone |= names
    nodes = []
    for node in g.node:
        nodes += replaced.get(node.name, [])
        if node.name not in gone:
            nodes.append(node)
    del g.node[:]
    g.node.extend(nodes)
    g.initializer.extend(numpy_helper.from_array(v, name) for name, v in tables(n, k).items())
    shapes = {
        "to_flat": [1, channels, 1, n * k], "to_pairs": [1, 2 * channels, n, k],
        "to_two": [1, channels, 2, n * k], "to_map": [1, channels, n, k], "at0": [0], "at1": [1],
    }
    g.initializer.extend(numpy_helper.from_array(np.array(v, np.int64), name) for name, v in shapes.items())
    used = {i for node in g.node for i in node.input}
    keep = [t for t in g.initializer if t.name in used]
    del g.initializer[:]
    g.initializer.extend(keep)


def point_into(model, source, name):
    raw = open(source, "rb").read()
    for t in model.graph.initializer:
        data = numpy_helper.to_array(t).tobytes()
        at = raw.find(data) if len(data) >= 1024 else -1
        if at < 0:
            continue
        t.ClearField("raw_data")
        t.ClearField("float_data")
        t.data_location = TensorProto.EXTERNAL
        for key, value in (("location", name), ("offset", at), ("length", len(data))):
            e = t.external_data.add()
            e.key, e.value = key, str(value)


def main(source, target):
    model = onnx.load(source)
    fold(model)
    rewrite_fourier(model)
    onnx.checker.check_model(model)
    point_into(model, source, "lama_fp32.onnx")
    with open(target, "wb") as f:
        f.write(model.SerializeToString())
    print(f"{len(model.graph.node)} operations, {len(model.SerializeToString()) // 1024} kB")


if __name__ == "__main__":
    main(*sys.argv[1:3])
