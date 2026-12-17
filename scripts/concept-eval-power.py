#!/usr/bin/env python3
"""Power of the Tested rule in docs/CONCEPT-EVAL-DESIGN.md (§4), by simulation.

Reads nothing: no session, no store. It is arithmetic about the contract.

    uv run --with numpy python scripts/concept-eval-power.py [BASE_RATE]

One simulated test side has N independent points. A concept matches each
point with probability COVER; where it matches it forecasts Q and the
outcome is 1 with probability Q (the forecast frozen on train is exactly
right, which is kind to the concept); elsewhere it abstains and the paired
difference is zero. A side counts as found when it meets every part of the
Tested rule: at least 8 matches, a gain of at least 0.04, and a one-sided
sign-flip p-value at or under the level. Two levels are printed: 0.05 (one
concept tested) and 0.01 (the first of five under Holm, the worst case).
"""
import sys

import numpy as np

SEED = 20261217
SIDES = 2000
DRAWS = 10000
MATCHES = 8
GAIN = 0.04


def power(rng, n, cover, base, q):
    found = [0, 0, 0]
    for _ in range(SIDES):
        matched = rng.random(n) < cover
        m = int(matched.sum())
        y = (rng.random(m) < q).astype(float)
        d = (base - y) ** 2 - (q - y) ** 2
        gain = d.sum() / n
        if gain <= 0 or m == 0:
            continue
        signs = rng.choice([-1.0, 1.0], size=(DRAWS, m))
        null = (signs * d).sum(axis=1) / n
        p = (1 + int((null >= gain - 1e-12).sum())) / (DRAWS + 1)
        found[0] += p <= 0.05
        if m >= MATCHES and gain >= GAIN:
            found[1] += p <= 0.05
            found[2] += p <= 0.01
    return [f / SIDES for f in found]


def main():
    base = float(sys.argv[1]) if len(sys.argv) > 1 else 0.5
    rng = np.random.default_rng(SEED)
    print(f"base rate {base}; {SIDES} sides a row, {DRAWS} sign-flip draws")
    print("moved cover true_gain points | p_only  rule@0.05  rule@0.01")
    for moved, cover in ((0.4, 0.5), (0.4, 0.25), (0.3, 0.5), (0.3, 0.25), (0.2, 0.5)):
        q = min(base + moved, 0.98)
        for n in (30, 60, 120, 240):
            p_only, one, five = power(rng, n, cover, base, q)
            print(
                f"{q - base:.2f}  {cover:.2f}  {cover * (base - q) ** 2:.3f}     {n:4d}  |"
                f" {p_only:.2f}    {one:.2f}       {five:.2f}"
            )


if __name__ == "__main__":
    main()
