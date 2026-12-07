#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["gguf==0.19.0", "numpy==2.5.3"]
# ///
"""Give unsloth's Qwen4-35B-A3B UD-Q4_K_XL the refusal edit of OpenUncensored's checkpoint.

    uv run qwen4-uncensor-graft.py BASE IMATRIX OUT [--lib LIB] [--stage DIR] [--checkpoint DIR]

BASE is part 1 of unsloth's split UD-Q4_K_XL (`…-00001-of-00002.gguf`, the
`qwen4exp` architecture); part 2, the per-layer embedding table, must sit
beside it. IMATRIX is unsloth's `imatrix_unsloth.gguf_file` from the same
repo, the importance matrix those weights were quantized with. OUT names the
new part 1 and must end in `-00001-of-00002.gguf`: part 2 is not touched,
only linked beside OUT under the matching name, because llama-server opens
the second part by name next to the first.

**What the edit is.** OpenUncensored/Qwen4-35B-A3B-Uncensored (pinned at
REV) changes 78 tensors, the residual writers of layers 8 to 33: the
DeltaNet `linear_attn.out_proj`, the full attention `self_attn.o_proj`, the
shared expert's `down_proj` and all 256 routed experts' `down_proj`. Each
changed as W' = W - s·B·Bᵀ·W, with B a rank-2 orthonormal basis on the
output (hidden) dimension and s = 1.5; its `edit.safetensors` holds B and s
per tensor. This script takes each edited tensor in BF16 from that
checkpoint (by HTTP range from the pinned revision, about 14 GB, or from a
local copy with --checkpoint), lays it out as the converter does, and
re-encodes it to the type BASE holds, through ggml's own quantizer (LIB, the
engine's libggml-base, by default the one beside `llama-server` on PATH)
with unsloth's importance matrix, read the way llama-quantize reads it. The
rest of BASE is copied byte for byte.

**Why that reproduces unsloth's file, checked rather than assumed.** Before
any edited tensor is written, each kind and type the edit touches is re-made
from an *unedited* twin (the same kind and type, in a layer the edit leaves
alone) and compared with BASE: a Q8_0 twin must give BASE's bytes exactly,
and a K-quant twin must come within 0.5% of BASE's importance-weighted error
against the BF16 source. Measured on the GB10 (2026-12-06, ggml b12977):
the `ssm_out`, `attn_output` and `ffn_down_shexp` Q8_0 twins identical;
`ffn_down_exps` Q5_K with 8.2% of blocks differing and weighted error
0.033923 against unsloth's 0.033925, Q6_K 2.7% and 0.017417 against
0.017417 — equally good rounding choices, not a different quantizer. The
`out_proj` reproduces only after the converter's V-head reorder of its input
columns (`_LinearAttentionVReorderBase`: grouped by K head to tiled), which
`layout` applies.

**Per edited tensor**, before it is written: the edit must be there, in this
orientation. With B orthonormal, BᵀW' = (1 - s)·BᵀW, so the projection of the
checkpoint's tensor onto B, against BASE's own dequantized one, must be
1 - s (measured -0.500 on all 78) while a random basis orthogonal to B reads 1;
and off B the two must agree to within quantization noise
(measured at most 0.0420 relative, for any one matrix: the worst Q5_K
expert). A base that already carries the edit
reads 1 on B and is refused, as is a tensor laid out another way.

What it does not measure: refusals after 4-bit quantization of the experts,
or MTP acceptance on the edited weights (OpenUncensored's card names both as
unmeasured). The file is written beside OUT and renamed into place once
every tensor reads back.
"""
import argparse
import ctypes
import hashlib
import json
import os
import shutil
import struct
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

import numpy as np
from gguf import GGMLQuantizationType as Q
from gguf import GGUFReader
from gguf.quants import dequantize

REPO = "OpenUncensored/Qwen4-35B-A3B-Uncensored"
REV = "0b86787a3396095bc19ab2746ac58040ee53cc01"
# Content pins: the edit file is LFS (this is its oid), the index a git file.
EDIT_SHA256 = "e21d8173df3f732ae308ce8fbcee6bdf97f51701817b956d5c45ad21a009ce91"
INDEX_SHA256 = "0e83dee470bca51ebfd44394ac57cd7136e3ce497660af7c47c171348242e947"
# unsloth/Qwen4-35B-A3B-GGUF imatrix_unsloth.gguf_file at IMATRIX_REV (LFS oid).
IMATRIX_REV = "85a51187d937d87d799be9a10fa30732ee31432c"
IMATRIX_SHA256 = "47db5944ed3727c94f750061785bdb5949f34e77e8e5ecc715f313d9e5e96694"

# checkpoint suffix (after model.language_model.layers.<n>.) -> GGUF suffix (after blk.<n>.)
KINDS = {
    "linear_attn.out_proj.weight": "ssm_out.weight",
    "self_attn.o_proj.weight": "attn_output.weight",
    "mlp.shared_expert.down_proj.weight": "ffn_down_shexp.weight",
    "mlp.experts.down_proj": "ffn_down_exps.weight",
}
PREFIX = "model.language_model.layers."
RATIO_TOL = 0.05   # |measured - (1 - s)| on B, and |random - 1| off it
OFF_BASIS_MAX = 0.1  # measured at most 0.0420 (one Q5_K expert's noise); a wrong layout is O(1)
KQUANT_ERR_TOL = 0.005


class Refused(Exception):
    pass


def split_name(ck):
    """model.language_model.layers.<n>.<kind> -> (n, kind)"""
    if not ck.startswith(PREFIX):
        raise Refused(f"{ck}: not a language-model layer tensor")
    n, kind = ck[len(PREFIX):].split(".", 1)
    if kind not in KINDS:
        raise Refused(f"{ck}: a kind this script does not map ({kind})")
    return int(n), kind


def gguf_name(n, kind):
    return f"blk.{n}.{KINDS[kind]}"


def bf16_to_f32(raw, shape):
    return (np.frombuffer(raw, dtype="<u2").astype(np.uint32) << 16).view(np.float32).reshape(shape)


def read_json(path):
    with open(path) as f:
        return json.load(f)


def read_bytes(path):
    with open(path, "rb") as f:
        return f.read()


def write_json(path, obj):
    with open(path, "w") as f:
        json.dump(obj, f)


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for b in iter(lambda: f.read(1 << 24), b""):
            h.update(b)
    return h.hexdigest()


# --- the checkpoint: local shards, or ranges of the pinned remote ones -------------------------

class Checkpoint:
    """Tensors by checkpoint name, as (dtype, shape, raw bytes)."""

    def __init__(self, index, edit_path):
        self.index = index
        self.edit_path = edit_path

    def tensor(self, name):
        raise NotImplementedError


class LocalCheckpoint(Checkpoint):
    def __init__(self, d):
        idx = read_json(os.path.join(d, "model.safetensors.index.json"))["weight_map"]
        super().__init__(idx, os.path.join(d, "edit.safetensors"))
        self.dir, self.headers = d, {}

    def tensor(self, name):
        shard = self.index[name]
        if shard not in self.headers:
            with open(os.path.join(self.dir, shard), "rb") as f:
                n = struct.unpack("<Q", f.read(8))[0]
                self.headers[shard] = (json.loads(f.read(n)), 8 + n)
        h, start = self.headers[shard]
        m = h[name]
        s, e = m["data_offsets"]
        with open(os.path.join(self.dir, shard), "rb") as f:
            f.seek(start + s)
            return m["dtype"], m["shape"], f.read(e - s)


class RemoteCheckpoint(Checkpoint):
    """Each tensor fetched once into STAGE/<REV>/tensors/<name>.bin (+ .json), by HTTP range from
    the pinned revision, rate-capped; a complete file is never fetched again. Keyed by the
    revision because a tensor's cache is reused on its size alone: a bumped REV must not graft
    the old revision's tensors under the new one's name (review of #953)."""

    def __init__(self, stage, rate):
        stage = os.path.join(stage, REV)
        self.stage, self.rate = stage, rate
        self.url = f"https://huggingface.co/{REPO}/resolve/{REV}/"
        os.makedirs(os.path.join(stage, "tensors"), exist_ok=True)
        for fname, want, dest in (("model.safetensors.index.json", INDEX_SHA256, "index.json"),
                                  ("edit.safetensors", EDIT_SHA256, "edit.safetensors")):
            p = os.path.join(stage, dest)
            if not os.path.exists(p) or sha256(p) != want:
                self._curl([self.url + fname], p)
                if sha256(p) != want:
                    raise Refused(f"{fname} at {REV[:12]} is not the pinned file")
        super().__init__(read_json(os.path.join(stage, "index.json"))["weight_map"],
                         os.path.join(stage, "edit.safetensors"))
        self.headers = {}

    def _curl(self, args, out):
        subprocess.run(["curl", "-sfL", "--retry", "5", "--limit-rate", self.rate, "-o", out + ".part", *args], check=True)
        os.replace(out + ".part", out)

    def _header(self, shard):
        if shard not in self.headers:
            p = os.path.join(self.stage, f"hdr-{shard}.json")
            if not os.path.exists(p):
                raw = subprocess.run(["curl", "-sfL", "-r", "0-7", self.url + shard], capture_output=True, check=True).stdout
                n = struct.unpack("<Q", raw)[0]
                self._curl(["-r", f"8-{7 + n}", self.url + shard], p)
            self.headers[shard] = (read_json(p), 8 + os.path.getsize(p))
        return self.headers[shard]

    def tensor(self, name):
        base = os.path.join(self.stage, "tensors", name)
        if os.path.exists(base + ".json") and os.path.exists(base + ".bin"):
            m = read_json(base + ".json")
            if os.path.getsize(base + ".bin") == 2 * int(np.prod(m["shape"])) and m["dtype"] == "BF16":
                return m["dtype"], m["shape"], read_bytes(base + ".bin")
        shard = self.index[name]
        h, start = self._header(shard)
        m = h[name]
        s, e = m["data_offsets"]
        self._curl(["-r", f"{start + s}-{start + e - 1}", self.url + shard], base + ".bin")
        if os.path.getsize(base + ".bin") != e - s:
            raise Refused(f"{name}: fetched {os.path.getsize(base + '.bin')} bytes, want {e - s}")
        write_json(base + ".json", {"dtype": m["dtype"], "shape": m["shape"]})
        return m["dtype"], m["shape"], read_bytes(base + ".bin")


def read_edit(path):
    raw = read_bytes(path)
    n = struct.unpack("<Q", raw[:8])[0]
    h = json.loads(raw[8:8 + n])
    h.pop("__metadata__", None)

    def t(k):
        m = h[k]
        s, e = m["data_offsets"]
        if m["dtype"] != "F32":
            raise Refused(f"edit {k}: {m['dtype']}, expected F32")
        return np.frombuffer(raw[8 + n + s:8 + n + e], np.float32).reshape(m["shape"])

    names = sorted({k.rsplit(".", 1)[0] for k in h}, key=lambda k: (split_name(k), k))
    return {k: (t(k + ".B"), float(t(k + ".s").reshape(-1)[0])) for k in names}


# --- layout, imatrix, quantizer ------------------------------------------------------------------

def layout(kind, w, base):
    """The checkpoint tensor as the converter writes it, as [n_mat, rows, n_per_row] float32."""
    if kind == "linear_attn.out_proj.weight":
        # convert_hf_to_gguf's _LinearAttentionVReorderBase: the input columns' V heads go from
        # grouped by K head to tiled — [out, k_heads, v_per_k, head_v] with the middle two swapped.
        fk, fv = base.fields.get("qwen4exp.ssm.group_count"), base.fields.get("qwen4exp.ssm.time_step_rank")
        if fk is None or fv is None:
            raise Refused("BASE names no ssm.group_count or ssm.time_step_rank: the V-head reorder cannot be laid out")
        k_heads, v_heads = int(fk.contents()), int(fv.contents())
        o, i = w.shape
        w = w.reshape(o, k_heads, v_heads // k_heads, i // v_heads).transpose(0, 2, 1, 3).reshape(o, i)
    return np.ascontiguousarray(w if w.ndim == 3 else w[None], dtype=np.float32)


class Imatrix:
    def __init__(self, path):
        self.t = {t.name: t for t in GGUFReader(path).tensors}

    def values(self, name, n_per_row, n_mat):
        """llama-quantize's load_imatrix: in_sum2 / counts per matrix, 1 where a count is 0."""
        s, c = self.t.get(name + ".in_sum2"), self.t.get(name + ".counts")
        if s is None or c is None:
            return None
        sums = np.asarray(s.data, np.float32).reshape(-1)
        counts = np.asarray(c.data, np.float32).reshape(-1)
        if sums.size != n_per_row * n_mat or counts.size != n_mat:
            raise Refused(f"imatrix {name}: {sums.size} sums and {counts.size} counts for {n_mat} x {n_per_row}")
        v = np.ones((n_mat, n_per_row), np.float32)
        np.divide(sums.reshape(n_mat, n_per_row), counts[:, None], out=v, where=counts[:, None] > 0)
        return np.ascontiguousarray(v, np.float32)


def ggml_quantizer(lib):
    """ggml_quantize_chunk, one call per matrix with that matrix's imatrix slice, as
    llama-quant does for an expert tensor. Returns quantize(w3, qtype, imatrix) -> bytes."""
    g = ctypes.CDLL(lib)
    g.ggml_quantize_chunk.restype = ctypes.c_size_t
    g.ggml_quantize_chunk.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_int64,
                                      ctypes.c_int64, ctypes.c_int64, ctypes.c_void_p]
    g.ggml_quantize_init.argtypes = [ctypes.c_int]

    def quantize(w3, qtype, imat):
        n_mat, rows, npr = w3.shape
        g.ggml_quantize_init(int(qtype))
        outs = [None] * n_mat

        def one(e):
            buf = ctypes.create_string_buffer(rows * npr * 4)
            n = g.ggml_quantize_chunk(int(qtype), w3[e].ctypes.data, buf, 0, rows, npr,
                                      imat[e].ctypes.data if imat is not None else None)
            outs[e] = buf.raw[:n]

        with ThreadPoolExecutor(min(8, os.cpu_count() or 1)) as ex:
            list(ex.map(one, range(n_mat)))
        return b"".join(outs)

    return quantize


def default_lib():
    exe = shutil.which("llama-server")
    if exe:
        p = os.path.join(os.path.dirname(os.path.realpath(exe)), "libggml-base.so")
        for cand in (p, p[:-3] + ".dylib"):
            if os.path.exists(cand):
                return cand
    return None


# --- checks ------------------------------------------------------------------------------------

def base_matrix(t, shape3):
    return dequantize(np.asarray(t.data).reshape(-1), t.tensor_type).reshape(shape3).astype(np.float32)


def weighted_err(dq, w3, imat):
    wv = (imat if imat is not None else np.ones((w3.shape[0], w3.shape[2]), np.float32))[:, None, :]
    return float(np.sqrt(((dq - w3) ** 2 * wv).sum() / ((w3 ** 2) * wv).sum()))


def check_edit(w3, wb, B, s, rng):
    """(ratio on B, ratio on a random basis, largest relative change off B of any one matrix) of
    checkpoint w3 vs base wb."""
    pe, pb = np.einsum("ok,eoi->eki", B, w3), np.einsum("ok,eoi->eki", B, wb)
    # The worst matrix, not the pooled sum: a few of 256 experts carrying none of the edit would
    # average back inside RATIO_TOL, and they move off B by nothing, so the off-basis arm below
    # cannot see them either (review of #953). Measured per expert on the real graft (2026-12-07):
    # every one within 0.0023 of 1 - s, so the per-matrix reading costs no tolerance.
    per = (pe * pb).sum(axis=(1, 2)) / (pb * pb).sum(axis=(1, 2))
    ratio = float(per[np.abs(per - (1 - s)).argmax()])
    # A random basis orthogonal to B, which the edit leaves exactly alone, so it reads 1 whatever
    # the width; anything else means the tensors differ beyond the edit.
    R = rng.standard_normal(B.shape).astype(np.float32)
    R = np.linalg.qr(R - B @ (B.T @ R))[0].astype(np.float32)
    pr, prb = np.einsum("ok,eoi->eki", R, w3), np.einsum("ok,eoi->eki", R, wb)
    rand = float((pr * prb).sum() / (prb * prb).sum())
    # Per matrix, the worst one: over all 256 experts at once, a change confined to one or two
    # would be diluted into quantization noise (review of #953).
    d = (w3 - np.einsum("ok,eki->eoi", B, pe)) - (wb - np.einsum("ok,eki->eoi", B, pb))
    off = float((np.linalg.norm(d, axis=(1, 2)) / np.linalg.norm(wb, axis=(1, 2))).max())
    return ratio, rand, off


def graft(base_p, imatrix_p, out_p, ckpt, quantize, log=print, check_pins=True):
    suffix = "-00001-of-00002.gguf"
    if not base_p.endswith(suffix) or not out_p.endswith(suffix):
        raise Refused(f"BASE and OUT must both end in {suffix}: part 1 of a two-part split")
    base_p2, out_p2 = base_p[:-len(suffix)] + "-00002-of-00002.gguf", out_p[:-len(suffix)] + "-00002-of-00002.gguf"
    if not os.path.isfile(base_p2):
        raise Refused(f"{base_p2}: BASE's second part is not beside it")
    if not os.path.isfile(imatrix_p):
        raise Refused(f"{imatrix_p}: no such imatrix")
    for p in (base_p, base_p2, imatrix_p):
        for o in (out_p, out_p2):
            if os.path.exists(o) and os.path.samefile(p, o) and not (o == out_p2 and os.path.islink(o)):
                raise Refused(f"{o} is an input; the graft is written beside its inputs, never over one")
    if check_pins and sha256(imatrix_p) != IMATRIX_SHA256:
        raise Refused(f"{imatrix_p}: not unsloth's pinned imatrix_unsloth.gguf_file")
    if check_pins and isinstance(ckpt, LocalCheckpoint) and sha256(ckpt.edit_path) != EDIT_SHA256:
        raise Refused(f"{ckpt.edit_path}: not the pinned edit.safetensors")
    base = GGUFReader(base_p)
    f = base.fields.get("general.architecture")
    arch = f.contents() if f is not None else "unnamed"
    if arch != "qwen4exp":
        raise Refused(f"{base_p}: architecture {arch}, not qwen4exp")
    bt = {t.name: t for t in base.tensors}
    im = Imatrix(imatrix_p)
    edits = read_edit(ckpt.edit_path)
    rng = np.random.default_rng(0)

    def load(ck, n, kind):
        dtype, shape, raw = ckpt.tensor(ck)
        if dtype != "BF16":
            raise Refused(f"{ck}: {dtype}, expected BF16")
        gn = gguf_name(n, kind)
        t = bt.get(gn)
        if t is None:
            raise Refused(f"{base_p} has no {gn}")
        w3 = layout(kind, bf16_to_f32(raw, shape), base)
        if not np.isfinite(w3).all():
            # Only edit.safetensors and the index are pinned by hash, never a shard or a staged
            # tensor, and a NaN passes every check below (it propagates into each ratio as nan,
            # and nan compares false): a corrupt fetch would be grafted (review of #953).
            raise Refused(f"{ck}: {int((~np.isfinite(w3)).sum())} non-finite values: a corrupt fetch or shard")
        if list(w3.shape[::-1]) != [int(x) for x in t.shape] + [1] * (3 - len(t.shape)):
            raise Refused(f"{ck}: shape {shape} against {gn} {list(t.shape)}: not the same model")
        v = im.values(gn, w3.shape[2], w3.shape[0])
        if v is None and t.tensor_type != Q.Q8_0:
            # unsloth's K-quants were made with it; without it this would be another quantization
            raise Refused(f"the imatrix has no entry for {gn}, a {t.tensor_type.name} tensor")
        return gn, t, w3, v

    # The proof: each (kind, type) the edit touches, re-made from an unedited twin.
    edited = {split_name(k) for k in edits}
    pairs = {}
    for n, kind in edited:
        if gguf_name(n, kind) not in bt:
            raise Refused(f"{base_p} has no {gguf_name(n, kind)}")
        pairs.setdefault((kind, bt[gguf_name(n, kind)].tensor_type), []).append(n)
    layers = sorted({int(k.split(".")[3]) for k in ckpt.index if k.startswith(PREFIX)})
    for (kind, qt), ns in sorted(pairs.items(), key=lambda kv: (kv[0][0], kv[0][1].name)):
        # The twin nearest the edited layers of this pair: the same kind and type, untouched.
        lo, hi = min(ns), max(ns)
        cands = [n for n in layers if (n, kind) not in edited and gguf_name(n, kind) in bt
                 and bt[gguf_name(n, kind)].tensor_type == qt and PREFIX + f"{n}.{kind}" in ckpt.index]
        twin = min(cands, key=lambda n: (lo - n if n < lo else n - hi, n), default=None)
        if twin is None:
            raise Refused(f"no unedited {kind} in {qt.name} to prove the re-encoding on; refusing to graft")
        gn, t, w3, v = load(PREFIX + f"{twin}.{kind}", twin, kind)
        q = quantize(w3, qt, v)
        ref = bytes(t.data.tobytes())
        if len(q) != len(ref):
            raise Refused(f"proof {gn}: re-encoded to {len(q)} bytes, BASE holds {len(ref)}")
        if q == ref:
            log(f"proof {gn:30s} {qt.name}: identical")
            continue
        if qt == Q.Q8_0:
            raise Refused(f"proof {gn}: Q8_0 does not reproduce BASE's bytes: another base, layout or quantizer")
        ours = weighted_err(base_matrix_from_bytes(q, qt, w3.shape), w3, v)
        theirs = weighted_err(base_matrix(t, w3.shape), w3, v)
        if abs(ours - theirs) > KQUANT_ERR_TOL * theirs:
            raise Refused(f"proof {gn}: weighted error {ours:.6f} against BASE's {theirs:.6f}: another base or quantizer")
        log(f"proof {gn:30s} {qt.name}: weighted error {ours:.6f} vs {theirs:.6f}")

    tmp = out_p + ".partial"
    try:
        shutil.copyfile(base_p, tmp)
        written = _write(tmp, edits, load, quantize, rng, log)
    except BaseException:
        if os.path.exists(tmp):
            os.remove(tmp)  # a refusal or a stop mid-way leaves no 24 GB half-graft behind
        raise
    check = {t.name: t for t in GGUFReader(tmp).tensors}
    for gn, h in written:
        if hashlib.sha256(bytes(check[gn].data.tobytes())).hexdigest() != h:
            raise Refused(f"read-back of {gn} failed; {tmp} left for inspection")
    os.replace(tmp, out_p)
    if os.path.lexists(out_p2):
        os.remove(out_p2)
    os.symlink(os.path.realpath(base_p2), out_p2)
    log(f"grafted {len(written)} tensors: {out_p} (part 2 linked: {out_p2})")
    return written


def _write(tmp, edits, load, quantize, rng, log):
    """Check and re-encode each edited tensor into TMP in place; the (name, sha256) written."""
    written = []
    with open(tmp, "r+b") as fo:
        for ck, (B, s) in edits.items():
            t0 = time.time()
            n, kind = split_name(ck)
            gn, t, w3, v = load(ck, n, kind)
            if B.shape[0] != w3.shape[1]:
                raise Refused(f"{ck}: basis on {B.shape[0]} rows, the tensor has {w3.shape[1]}")
            ratio, rand, off = check_edit(w3, base_matrix(t, w3.shape), B, s, rng)
            if not all(np.isfinite(x) for x in (ratio, rand, off)):
                # NaN reads false against every bound below: a non-finite or all-zero matrix in
                # the base (0/0 per matrix) would be written unchecked (review of #956).
                raise Refused(f"{gn}: ratio {ratio}, random basis {rand}, off-basis {off}: a non-finite reading, "
                              "from a non-finite or all-zero matrix in BASE or the checkpoint")
            if abs(ratio - 1) < RATIO_TOL:
                raise Refused(f"{gn}: already equal to the checkpoint on the edit's basis (ratio {ratio:+.3f}): "
                              "BASE already carries the edit, or the checkpoint does not")
            if abs(ratio - (1 - s)) > RATIO_TOL or abs(rand - 1) > RATIO_TOL or off > OFF_BASIS_MAX:
                raise Refused(f"{gn}: ratio {ratio:+.3f} (want {1 - s:+.3f}), random basis {rand:+.3f}, "
                              f"off-basis {off:.4f}: not this edit, or not this layout")
            q = quantize(w3, t.tensor_type, v)
            if len(q) != t.n_bytes:
                raise Refused(f"{gn}: re-encoded to {len(q)} bytes, BASE holds {t.n_bytes}")
            fo.seek(t.data_offset)
            fo.write(q)
            written.append((gn, hashlib.sha256(q).hexdigest()))
            log(f"{gn:30s} {t.tensor_type.name} s={s:.2f} ratio={ratio:+.3f} random={rand:+.3f} "
                f"off-basis={off:.4f} {time.time() - t0:.0f}s")
    return written


def base_matrix_from_bytes(q, qt, shape3):
    return dequantize(np.frombuffer(q, np.uint8), qt).reshape(shape3).astype(np.float32)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("base")
    ap.add_argument("imatrix")
    ap.add_argument("out")
    ap.add_argument("--lib", help="libggml-base (default: beside llama-server on PATH)")
    ap.add_argument("--stage", help="where fetched tensors are kept, under a directory per revision "
                    "(default: OUT's directory/.qwen4-uncensor-stage)")
    ap.add_argument("--checkpoint", help="a local copy of the checkpoint (index, shards, edit.safetensors): nothing is fetched")
    ap.add_argument("--rate", default="10M", help="curl --limit-rate for the fetch (default 10M)")
    a = ap.parse_args(argv)
    lib = a.lib or default_lib()
    if not lib or not os.path.exists(lib):
        sys.exit("no libggml-base found: pass --lib, or put the engine's llama-server on PATH")
    try:
        ckpt = (LocalCheckpoint(a.checkpoint) if a.checkpoint else
                RemoteCheckpoint(a.stage or os.path.join(os.path.dirname(os.path.abspath(a.out)), ".qwen4-uncensor-stage"), a.rate))
        graft(a.base, a.imatrix, a.out, ckpt, ggml_quantizer(lib), log=lambda m: print(m, flush=True))
    except Refused as e:
        sys.exit(f"refused: {e}")


if __name__ == "__main__":
    main()
