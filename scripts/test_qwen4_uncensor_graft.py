#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["gguf==0.19.0", "numpy==2.5.3"]
# ///
"""scripts/qwen4-uncensor-graft.py, run on synthetic files.

`uv run scripts/test_qwen4_uncensor_graft.py`, under the script's own pins
(`test_the_pins_here_are_the_scripts_pins`).

The real graft re-encodes through ggml's quantizer, which CI does not have,
so the graft is driven here through an injected one: gguf's own Q8_0, and a
small Q6_K encoder of this file's (`q6_k`), checked against gguf's decoder.
Every synthetic value is exactly representable in BF16, so an unedited twin
reproduces the base's bytes for real rather than by construction. Where a
llama.cpp engine is on this machine (`QWEN4_GRAFT_LIB`, or beside
`llama-server` on PATH), `RealQuantizer` also checks ggml's Q8_0 against
gguf's and ggml's Q6_K against the decoder; elsewhere it is skipped.

The base is a five-layer `qwen4exp` GGUF. Layers 1 and 3 are full attention
(`attn_output`), the rest DeltaNet (`ssm_out`, whose input columns the
converter reorders); every layer has a shared expert and two routed experts,
the experts in Q6_K and the rest in Q8_0, plus an F32 tensor that must come
through untouched. The edit covers layers 1 and 2, so each kind and type has
an untouched twin to prove the re-encoding on.
"""
import importlib.util
import json
import os
import re
import struct
import tempfile
import unittest
from pathlib import Path

import numpy as np
from gguf import GGMLQuantizationType as Q
from gguf import GGUFReader, GGUFWriter, quants

HERE = Path(__file__).parent
SCRIPT = HERE / "qwen4-uncensor-graft.py"
spec = importlib.util.spec_from_file_location("qgraft", SCRIPT)
G = importlib.util.module_from_spec(spec)
spec.loader.exec_module(G)

H = 8                 # hidden (the edit's output dimension)
K_HEADS, V_HEADS, HEAD_V = 2, 4, 16   # DeltaNet: input 64, two V heads per K head
INNER = V_HEADS * HEAD_V
FF, E = 256, 2        # experts: one Q6_K block per row
ATTN = {1, 3}
EDITED = {1, 2}
LAYERS = range(5)
S = 1.5


def bf16_exact(x):
    return (np.asarray(x, np.float32).view(np.uint32) & 0xFFFF0000).view(np.float32)


def to_bf16_bytes(x):
    return (bf16_exact(x).view(np.uint32) >> 16).astype("<u2").tobytes()


def q6_k(w3, *_, div=127):
    """A plain Q6_K encoder in ggml's block layout (d, 16 int8 scales, 6-bit codes). `div` sets
    how much of the int8 scale range the largest sub-block uses: another `div` makes other bytes
    of nearly the same quality, as two quantizers' rounding choices do."""
    x = np.asarray(w3, np.float32).reshape(-1, 256)
    out = bytearray()
    for b in x:
        sub = b.reshape(16, 16)
        s = np.abs(sub).max(1) / 31  # codes -32..31: the positive end bounds the step
        d = np.float16(s.max() / div if s.max() > 0 else 0)
        sc = np.clip(np.round(s / np.float32(d)) if d else np.zeros(16), -128, 127).astype(np.int8)
        step = (np.float32(d) * sc.astype(np.float32)).repeat(16)
        q = np.where(step != 0, np.clip(np.round(b / np.where(step == 0, 1, step)) + 32, 0, 63), 32).astype(np.uint8)
        ql = np.zeros(128, np.uint8)
        qh = np.zeros(64, np.uint8)
        for h in range(2):
            p = q[h * 128:(h + 1) * 128]
            for l in range(32):
                ql[h * 64 + l] = (p[l] & 0xF) | ((p[l + 64] & 0xF) << 4)
                ql[h * 64 + l + 32] = (p[l + 32] & 0xF) | ((p[l + 96] & 0xF) << 4)
                qh[h * 32 + l] = (p[l] >> 4) | ((p[l + 32] >> 4) << 2) | ((p[l + 64] >> 4) << 4) | ((p[l + 96] >> 4) << 6)
        out += ql.tobytes() + qh.tobytes() + sc.tobytes() + np.array([d], np.float16).tobytes()
    return bytes(out)


def fake_quantize(w3, qtype, imat):
    if qtype == Q.Q8_0:
        return quants.quantize(np.asarray(w3, np.float32).reshape(-1, w3.shape[-1]), Q.Q8_0).tobytes()
    if qtype == Q.Q6_K:
        return q6_k(w3)
    raise AssertionError(qtype)


def hf_name(n, kind):
    return f"model.language_model.layers.{n}.{kind}"


def kinds_of(n):
    return ["self_attn.o_proj.weight" if n in ATTN else "linear_attn.out_proj.weight",
            "mlp.shared_expert.down_proj.weight", "mlp.experts.down_proj"]


def hf_shape(kind):
    return {"linear_attn.out_proj.weight": [H, INNER], "self_attn.o_proj.weight": [H, INNER],
            "mlp.shared_expert.down_proj.weight": [H, INNER], "mlp.experts.down_proj": [E, H, FF]}[kind]


def to_gguf_layout(kind, w):
    """What the converter does: only out_proj's input columns move (grouped -> tiled V heads)."""
    if kind == "linear_attn.out_proj.weight":
        return w.reshape(H, K_HEADS, V_HEADS // K_HEADS, HEAD_V).transpose(0, 2, 1, 3).reshape(H, INNER)
    return w


class World:
    """Original weights, the edit, an edited checkpoint, and a base quantized from the originals."""

    def __init__(self, d, seed=0, base_from_edited=False, ckpt_in_gguf_layout=False, arch="qwen4exp",
                 base_quantize=fake_quantize, extra_edited=(), base_seed=None, off_basis_noise=0.0,
                 imatrix_entries=True, nan_in=None, zero_expert_in=None):
        rng = np.random.default_rng(seed)
        self.d = Path(d)
        self.orig, self.edited, self.edit = {}, {}, {}
        edited_set = {(n, k) for n in EDITED for k in kinds_of(n)} | set(extra_edited)
        for n in LAYERS:
            for kind in kinds_of(n):
                w = bf16_exact(rng.standard_normal(hf_shape(kind)).astype(np.float32) * 0.1)
                if (n, kind) == zero_expert_in:
                    w[0] = 0  # an all-zero expert, in the base and the checkpoint alike
                self.orig[(n, kind)] = w
                if (n, kind) in edited_set:
                    B = np.linalg.qr(rng.standard_normal((H, 2)))[0].astype(np.float32)
                    w3 = w if w.ndim == 3 else w[None]
                    we = w3 - S * np.einsum("ok,kp,epi->eoi", B, B.T, w3)
                    if off_basis_noise:
                        noise = rng.standard_normal(we.shape).astype(np.float32) * 0.1 * off_basis_noise
                        we = we + noise - np.einsum("ok,kp,epi->eoi", B, B.T, noise)
                    if (n, kind) == zero_expert_in:
                        we[1] = w3[1]  # and another expert carrying none of the edit
                    self.edited[(n, kind)] = bf16_exact(we.reshape(w.shape))
                    self.edit[hf_name(n, kind)] = (B, S)
        # the checkpoint: one shard, index, edit file
        ck = {}
        for (n, kind), w in self.orig.items():
            v = self.edited.get((n, kind), w)
            if ckpt_in_gguf_layout:
                v = to_gguf_layout(kind, v)
            if (n, kind) == nan_in:
                v = v.copy()
                v.reshape(-1)[7] = np.nan
            ck[hf_name(n, kind)] = v
        self.ckdir = self.d / "ckpt"
        self.ckdir.mkdir()
        self._safetensors(self.ckdir / "model-00001-of-00001.safetensors",
                          {k: ("BF16", list(v.shape), to_bf16_bytes(v)) for k, v in ck.items()})
        G.write_json(self.ckdir / "model.safetensors.index.json",
                     {"weight_map": {k: "model-00001-of-00001.safetensors" for k in ck}})
        ed = {}
        for k, (B, s) in self.edit.items():
            ed[k + ".B"] = ("F32", list(B.shape), B.astype("<f4").tobytes())
            ed[k + ".s"] = ("F32", [1], np.array([s], "<f4").tobytes())
        self._safetensors(self.ckdir / "edit.safetensors", ed)
        # the base: part 1 quantized from the originals (or another seed's), part 2 a stand-in
        src = self.orig if base_seed is None else World._weights(base_seed)
        self.base = self.d / "base-00001-of-00002.gguf"
        w = GGUFWriter(str(self.base), arch)
        w.add_uint32(f"{arch}.ssm.group_count", K_HEADS)
        w.add_uint32(f"{arch}.ssm.time_step_rank", V_HEADS)
        self.untouched = np.arange(16, dtype=np.float32)
        w.add_tensor("blk.0.untouched.weight", self.untouched)
        self.base_types = {}
        for (n, kind), orig in src.items():
            v = self.edited.get((n, kind), orig) if base_from_edited else orig
            g = to_gguf_layout(kind, v)
            w3 = g if g.ndim == 3 else g[None]
            qt = Q.Q6_K if kind == "mlp.experts.down_proj" else Q.Q8_0
            raw = np.frombuffer(base_quantize(w3, qt, None), np.uint8)
            w.add_tensor(G.gguf_name(n, kind), raw, raw_shape=list(w3.shape if g.ndim == 3 else w3.shape[1:])[:-1] +
                         [{Q.Q8_0: 34, Q.Q6_K: 210}[qt] * (w3.shape[-1] // {Q.Q8_0: 32, Q.Q6_K: 256}[qt])],
                         raw_dtype=qt)
            self.base_types[G.gguf_name(n, kind)] = qt
        w.write_header_to_file()
        w.write_kv_data_to_file()
        w.write_tensors_to_file()
        w.close()
        (self.d / "base-00002-of-00002.gguf").write_bytes(b"per-layer table")
        # an imatrix with one expert never routed to (count 0)
        self.imatrix = self.d / "imatrix.gguf"
        iw = GGUFWriter(str(self.imatrix), "imatrix")
        for n in (LAYERS if imatrix_entries else ()):
            name = G.gguf_name(n, "mlp.experts.down_proj")
            iw.add_tensor(name + ".in_sum2", np.full(E * FF, 2.0, np.float32))
            iw.add_tensor(name + ".counts", np.array([4.0, 0.0], np.float32))
        if not imatrix_entries:
            iw.add_tensor("unrelated.in_sum2", np.ones(4, np.float32))
            iw.add_tensor("unrelated.counts", np.ones(1, np.float32))
        iw.write_header_to_file()
        iw.write_kv_data_to_file()
        iw.write_tensors_to_file()
        iw.close()
        self.out = self.d / "out" / "graft-00001-of-00002.gguf"
        self.out.parent.mkdir()

    @staticmethod
    def _weights(seed):
        with tempfile.TemporaryDirectory() as d:
            return World(d, seed=seed).orig

    @staticmethod
    def _safetensors(path, tensors):
        hdr, off, blobs = {}, 0, []
        for k, (dt, shape, raw) in tensors.items():
            hdr[k] = {"dtype": dt, "shape": shape, "data_offsets": [off, off + len(raw)]}
            off += len(raw)
            blobs.append(raw)
        h = json.dumps(hdr).encode()
        with open(path, "wb") as f:
            f.write(struct.pack("<Q", len(h)) + h + b"".join(blobs))

    def run(self, quantize=fake_quantize):
        log = []
        G.graft(str(self.base), str(self.imatrix), str(self.out), G.LocalCheckpoint(str(self.ckdir)), quantize,
                log=log.append, check_pins=False)
        return log


class Graft(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)

    def world(self, **kw):
        return World(self.tmp.name, **kw)

    def test_the_edited_tensors_are_replaced_and_the_rest_kept(self):
        w = self.world()
        log = w.run()
        out = {t.name: t for t in GGUFReader(str(w.out)).tensors}
        base = {t.name: t for t in GGUFReader(str(w.base)).tensors}
        self.assertEqual(set(out), set(base))
        for (n, kind), orig in w.orig.items():
            gn = G.gguf_name(n, kind)
            got = bytes(out[gn].data.tobytes())
            if (n, kind) in w.edited:
                g = to_gguf_layout(kind, w.edited[(n, kind)])
                want = fake_quantize(g if g.ndim == 3 else g[None], w.base_types[gn], None)
                self.assertEqual(got, want, gn)
                self.assertNotEqual(got, bytes(base[gn].data.tobytes()), gn)
            else:
                self.assertEqual(got, bytes(base[gn].data.tobytes()), gn)
        np.testing.assert_array_equal(np.asarray(out["blk.0.untouched.weight"].data), w.untouched)
        self.assertEqual(len([l for l in log if l.startswith("proof ")]), 4, log)  # attn, ssm, shexp, exps
        self.assertTrue(all("identical" in l for l in log if l.startswith("proof ")), log)
        p2 = w.d / "out" / "graft-00002-of-00002.gguf"
        self.assertTrue(p2.is_symlink())
        self.assertEqual(os.path.realpath(p2), os.path.realpath(w.d / "base-00002-of-00002.gguf"))
        self.assertFalse(Path(str(w.out) + ".partial").exists())

    def test_every_edited_tensor_reads_one_minus_s_on_its_basis(self):
        log = self.world().run()
        lines = [l for l in log if "ratio=" in l]
        self.assertEqual(len(lines), 6)
        for l in lines:
            self.assertAlmostEqual(float(re.search(r"ratio=([-+.\d]+)", l).group(1)), 1 - S, places=2)
            self.assertAlmostEqual(float(re.search(r"random=([-+.\d]+)", l).group(1)), 1.0, delta=G.RATIO_TOL)

    def test_a_base_that_already_carries_the_edit_is_refused(self):
        w = self.world(base_from_edited=True)
        with self.assertRaisesRegex(G.Refused, "already"):
            w.run()
        self.assertFalse(w.out.exists())

    def test_a_checkpoint_laid_out_another_way_is_refused(self):
        # out_proj handed over already in the converter's order: reordered twice
        w = self.world(ckpt_in_gguf_layout=True)
        with self.assertRaisesRegex(G.Refused, "Q8_0 does not reproduce"):
            w.run()
        self.assertFalse(w.out.exists())

    def test_a_checkpoint_changed_off_the_edits_basis_is_refused(self):
        # Edited on B as published, and also moved elsewhere: the 1 - s arm alone would pass it.
        w = self.world(off_basis_noise=0.5)
        with self.assertRaisesRegex(G.Refused, "not this edit"):
            w.run()
        self.assertFalse(Path(str(w.out) + ".partial").exists(), "a refusal mid-way leaves no half-graft")
        self.assertFalse(w.out.exists())

    def test_a_non_finite_tensor_is_refused_before_anything_is_written(self):
        # NaN reads false against every bound, so without its own check it would be grafted.
        n, kind = sorted((n, k) for n in EDITED for k in kinds_of(n))[0]
        w = self.world(nan_in=(n, kind))
        with self.assertRaisesRegex(G.Refused, "1 non-finite values"):
            w.run()
        self.assertFalse(w.out.exists())
        self.assertFalse(Path(str(w.out) + ".partial").exists())

    def test_a_non_finite_reading_is_refused(self):
        # An all-zero expert makes its per-matrix ratio and off-basis reading 0/0. NaN compares
        # false against every bound, so it would hide another expert that carries no edit.
        n = sorted(n for n in EDITED if "mlp.experts.down_proj" in kinds_of(n))[0]
        w = self.world(zero_expert_in=(n, "mlp.experts.down_proj"))
        with self.assertRaisesRegex(G.Refused, "non-finite reading"):
            w.run()
        self.assertFalse(w.out.exists())

    def test_another_architecture_is_refused(self):
        with self.assertRaisesRegex(G.Refused, "not qwen4exp"):
            self.world(arch="qwen35moe").run()

    def test_a_kind_with_no_unedited_twin_is_refused(self):
        # attn_output edited in both attention layers: nothing to prove its re-encoding on
        w = self.world(extra_edited=[(3, "self_attn.o_proj.weight")])
        with self.assertRaisesRegex(G.Refused, "no unedited self_attn.o_proj.weight"):
            w.run()

    def test_another_base_is_refused(self):
        w = self.world(base_seed=1)
        with self.assertRaisesRegex(G.Refused, "does not reproduce|weighted error"):
            w.run()

    def test_a_k_quant_twin_may_round_differently_if_it_is_as_good(self):
        def other(w3, qtype, imat):
            return q6_k(w3, div=126) if qtype == Q.Q6_K else fake_quantize(w3, qtype, imat)
        log = self.world(base_quantize=other).run()
        exps = [l for l in log if l.startswith("proof blk.") and "ffn_down_exps" in l]
        self.assertEqual(len(exps), 1, log)
        self.assertIn("weighted error", exps[0])  # other bytes, accepted on quality

    def test_a_k_quant_twin_coarser_than_the_base_is_refused(self):
        def coarse(w3, qtype, imat):
            return q6_k(w3, div=8) if qtype == Q.Q6_K else fake_quantize(w3, qtype, imat)
        with self.assertRaisesRegex(G.Refused, "weighted error"):
            self.world(base_quantize=coarse).run()

    def test_a_k_quant_with_no_imatrix_entry_is_refused(self):
        with self.assertRaisesRegex(G.Refused, "no entry for blk.0.ffn_down_exps.weight"):
            self.world(imatrix_entries=False).run()

    def test_the_remote_stage_is_kept_per_revision(self):
        # A tensor staged under another revision (or the old flat layout) is not reused.
        w = self.world()
        stage = w.d / "stage"
        mine = stage / G.REV
        (mine / "tensors").mkdir(parents=True)
        for f, dest in (("model.safetensors.index.json", "index.json"), ("edit.safetensors", "edit.safetensors")):
            (mine / dest).write_bytes((w.ckdir / f).read_bytes())
        name = "model.language_model.layers.0.mlp.shared_expert.down_proj.weight"
        old = stage / "tensors"
        old.mkdir()
        G.write_json(old / f"{name}.json", {"dtype": "BF16", "shape": [H, INNER]})
        (old / f"{name}.bin").write_bytes(b"\0" * (2 * H * INNER))
        fetched = []
        saved = (G.INDEX_SHA256, G.EDIT_SHA256, G.RemoteCheckpoint._curl, G.RemoteCheckpoint._header)
        try:
            G.INDEX_SHA256 = G.sha256(mine / "index.json")
            G.EDIT_SHA256 = G.sha256(mine / "edit.safetensors")
            def no_network(*a):
                fetched.append(a[-1])
                raise G.Refused("fetch")
            G.RemoteCheckpoint._curl = lambda self, args, out: no_network(out)
            G.RemoteCheckpoint._header = lambda self, shard: no_network(shard)
            ck = G.RemoteCheckpoint(str(stage), "1M")
            self.assertEqual(ck.stage, str(mine))
            with self.assertRaises(G.Refused):
                ck.tensor(name)  # not served from the old layout: fetched (here, refused)
            self.assertEqual(fetched, ["model-00001-of-00001.safetensors"], "it went to the network")
            G.write_json(mine / "tensors" / f"{name}.json", {"dtype": "BF16", "shape": [H, INNER]})
            (mine / "tensors" / f"{name}.bin").write_bytes(b"\1" * (2 * H * INNER))
            self.assertEqual(ck.tensor(name)[2], b"\1" * (2 * H * INNER))
        finally:
            G.INDEX_SHA256, G.EDIT_SHA256, G.RemoteCheckpoint._curl, G.RemoteCheckpoint._header = saved

    def test_a_missing_imatrix_is_refused_not_a_traceback(self):
        w = self.world()
        w.imatrix = w.d / "no-such-imatrix.gguf"
        with self.assertRaisesRegex(G.Refused, "no such imatrix"):
            w.run()

    def test_out_and_base_must_be_part_one_of_two(self):
        w = self.world()
        w.out = w.d / "out" / "graft.gguf"
        with self.assertRaisesRegex(G.Refused, "-00001-of-00002"):
            w.run()


class Pieces(unittest.TestCase):
    def test_the_reorder_is_the_converters(self):
        # _LinearAttentionVReorderBase._reorder_v_heads on dim 1, by index
        n = INNER
        idx = np.arange(n).reshape(K_HEADS, V_HEADS // K_HEADS, HEAD_V).transpose(1, 0, 2).reshape(n)
        w = np.random.default_rng(0).standard_normal((H, n)).astype(np.float32)

        class Base:
            fields = {"qwen4exp.ssm.group_count": type("F", (), {"contents": lambda s: K_HEADS})(),
                      "qwen4exp.ssm.time_step_rank": type("F", (), {"contents": lambda s: V_HEADS})()}
        got = G.layout("linear_attn.out_proj.weight", w, Base())[0]
        np.testing.assert_array_equal(got, w[:, idx])
        np.testing.assert_array_equal(G.layout("mlp.shared_expert.down_proj.weight", w, Base())[0], w)

    def test_one_expert_changed_off_the_basis_is_not_diluted_by_the_rest(self):
        # 16 experts, one moved by 0.3 of its own norm in directions the edit does not touch:
        # over the whole tensor that reads 0.3/4, inside the bound; per matrix it does not.
        rng = np.random.default_rng(9)
        e, h, i = 16, 64, 32
        B = np.linalg.qr(rng.standard_normal((h, 2)))[0].astype(np.float32)
        wb = rng.standard_normal((e, h, i)).astype(np.float32)
        w3 = wb - S * np.einsum("ok,kp,epi->eoi", B, B.T, wb)
        noise = rng.standard_normal((h, i)).astype(np.float32)
        noise -= B @ (B.T @ noise)
        w3[5] += noise * (0.3 * np.linalg.norm(wb[5]) / np.linalg.norm(noise))
        ratio, _, off = G.check_edit(w3, wb, B, S, np.random.default_rng(0))
        self.assertAlmostEqual(ratio, 1 - S, places=4)
        self.assertGreater(off, G.OFF_BASIS_MAX)
        self.assertAlmostEqual(off, 0.3, places=2)

    def test_a_few_experts_without_the_edit_are_not_averaged_away(self):
        # 256 experts, 8 left as the base: pooled, the ratio reads about -0.45, inside RATIO_TOL
        # of -0.5, and off B nothing moved. Per matrix, the worst one reads 1.
        rng = np.random.default_rng(11)
        e, h, i = 256, 64, 32
        B = np.linalg.qr(rng.standard_normal((h, 2)))[0].astype(np.float32)
        wb = rng.standard_normal((e, h, i)).astype(np.float32)
        w3 = wb - S * np.einsum("ok,kp,epi->eoi", B, B.T, wb)
        w3[[3, 40, 77, 101, 150, 199, 230, 255]] = wb[[3, 40, 77, 101, 150, 199, 230, 255]]
        pooled = float((np.einsum("ok,eoi->eki", B, w3) * np.einsum("ok,eoi->eki", B, wb)).sum()
                       / (np.einsum("ok,eoi->eki", B, wb) ** 2).sum())
        self.assertLess(abs(pooled - (1 - S)), G.RATIO_TOL, "the case must be one pooling would pass")
        ratio, _, off = G.check_edit(w3, wb, B, S, np.random.default_rng(0))
        self.assertAlmostEqual(ratio, 1.0, places=4)
        self.assertLess(off, 1e-5)

    def test_the_imatrix_is_read_as_llama_quantize_reads_it(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "im.gguf")
            iw = GGUFWriter(p, "imatrix")
            iw.add_tensor("t.in_sum2", np.array([2, 4, 6, 8, 1, 1], np.float32))
            iw.add_tensor("t.counts", np.array([2, 0], np.float32))
            iw.write_header_to_file(); iw.write_kv_data_to_file(); iw.write_tensors_to_file(); iw.close()
            v = G.Imatrix(p).values("t", 3, 2)
            np.testing.assert_array_equal(v, [[1, 2, 3], [1, 1, 1]])
            self.assertIsNone(G.Imatrix(p).values("absent", 3, 2))
            with self.assertRaises(G.Refused):
                G.Imatrix(p).values("t", 2, 2)

    def test_this_files_q6_k_is_ggmls_layout(self):
        x = bf16_exact(np.random.default_rng(3).standard_normal((4, 256)).astype(np.float32))
        back = quants.dequantize(np.frombuffer(q6_k(x[None]), np.uint8), Q.Q6_K).reshape(x.shape)
        self.assertLess(np.abs(back - x).max(), np.abs(x).max() / 40)

    def test_the_pins_here_are_the_scripts_pins(self):
        pins = lambda t: re.search(r"# /// script\n(.*?)# ///", t, re.S).group(1)
        self.assertEqual(pins(SCRIPT.read_text()), pins(Path(__file__).read_text()))

    def test_the_router_pins_the_scripts_revision(self):
        router = (HERE / "start-router.sh").read_text()
        self.assertIn(f"\nQWEN4_UNC_REV={G.REV}\n", router)
        # the build line's download must fetch the imatrix the script will accept
        self.assertIn(f"\nQWEN4_IMATRIX_REV={G.IMATRIX_REV}\n", router)
        self.assertIn("qwen4-uncensor-graft.py", router)


def real_lib():
    p = os.environ.get("QWEN4_GRAFT_LIB") or G.default_lib()
    return p if p and os.path.exists(p) else None


class RealQuantizer(unittest.TestCase):
    def test_ggml_q8_0_is_ggufs_and_q6_k_decodes(self):
        # The only test of the real quantizer: a skip reads like a pass, so
        # MECHA_TEST_REQUIRE_BACKENDS=1 turns it into a failure, as elsewhere.
        if not real_lib():
            if os.environ.get("MECHA_TEST_REQUIRE_BACKENDS") == "1":
                self.fail("MECHA_TEST_REQUIRE_BACKENDS=1 and no libggml-base (QWEN4_GRAFT_LIB, or beside llama-server)")
            self.skipTest("no llama.cpp libggml-base on this machine")
        qz = G.ggml_quantizer(real_lib())
        x = bf16_exact(np.random.default_rng(5).standard_normal((2, 4, 256)).astype(np.float32))
        self.assertEqual(qz(x, Q.Q8_0, None), quants.quantize(x.reshape(-1, 256), Q.Q8_0).tobytes())
        im = np.abs(np.random.default_rng(6).standard_normal((2, 256))).astype(np.float32)
        q = qz(x, Q.Q6_K, im)
        self.assertEqual(len(q), 2 * 4 * 210)
        back = quants.dequantize(np.frombuffer(q, np.uint8), Q.Q6_K).reshape(x.shape)
        self.assertLess(G.weighted_err(back, x, im), 0.05)


if __name__ == "__main__":
    unittest.main(verbosity=2)
