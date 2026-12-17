#!/usr/bin/env python3
"""Power of the Tested rule in docs/CONCEPT-EVAL-DESIGN.md (§4), by simulation.

Reads nothing: no session, no store. It is arithmetic about the contract.

    uv run --with numpy python scripts/concept-eval-power.py [BASE_RATE]

One simulated test side has N independent points. A concept matches each
point with probability COVER; where it matches it forecasts Q and the
outcome is 1 with probability Q (the forecast frozen on train is exactly
right, which is kind to the concept); elsewhere it abstains and the paired
difference is zero. Q is the base rate moved towards whichever end has
room: up at a base rate of one half or under, down above it, where the
concept worth having is the one that says the failure persists. A row that
cannot exist is left out and named, never clamped or printed: a move the
base rate has no room for, or a share of points matched that the base rate
cannot carry (the base rate is over all points, so matching half of them at
0.35 under a base rate of 0.75 would need the rest to succeed at 1.15).
Each row has its own seed, so adding a row changes no other row. A side counts as found when it meets every part of the
Tested rule: at least 8 matches, a gain of at least 0.04, and a one-sided
sign-flip p-value at or under the level. Two levels are printed: 0.05 (one
concept tested) and 0.01 (the first of five under Holm, the worst case).
"""
import sys

SEED = 20261217
SIDES = 2000
DRAWS = 10000
MATCHES = 8
GAIN = 0.04


MOVES = ((0.4, 0.5), (0.4, 0.25), (0.3, 0.5), (0.3, 0.25), (0.2, 0.5))
ROOM = 0.02


def forecast(base, moved):
    """The matched forecast, or None when the base rate has no room for the move."""
    q = base + moved if base <= 0.5 else base - moved
    return q if ROOM <= q <= 1 - ROOM else None


def difference(base, q, y):
    """One matched point's paired difference: baseline error less the concept's."""
    return (base - y) ** 2 - (q - y) ** 2


def left_out(base, moved, cover):
    """Why a row cannot exist at this base rate, or None when it can."""
    q = forecast(base, moved)
    if q is None:
        return f"no room to move by {moved}"
    rest = (base - cover * q) / (1 - cover)
    if not 0.0 <= rest <= 1.0:
        return f"matching {cover} of points at {q:.2f} needs the rest at {rest:.2f}"
    return None


def rows(base):
    """(moved, cover, q) for every row that can exist at this base rate."""
    return [(m, c, forecast(base, m)) for m, c in MOVES if left_out(base, m, c) is None]


def power(rng, n, cover, base, q):
    found = [0, 0, 0]
    for _ in range(SIDES):
        matched = rng.random(n) < cover
        m = int(matched.sum())
        y = (rng.random(m) < q).astype(float)
        d = difference(base, q, y)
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
    import numpy as np

    print(f"base rate {base}; {SIDES} sides a row, {DRAWS} sign-flip draws")
    print("moved cover true_gain points | p_only  rule@0.05  rule@0.01")
    for moved, cover in MOVES:
        why = left_out(base, moved, cover)
        if why:
            print(f"{moved:.2f}  {cover:.2f}  left out at a base rate of {base}: {why}")
    for moved, cover, q in rows(base):
        for n in (30, 60, 120, 240):
            seed = [SEED, round(moved * 100), round(cover * 100), n]
            p_only, one, five = power(np.random.default_rng(seed), n, cover, base, q)
            print(
                f"{abs(q - base):.2f}  {cover:.2f}  {cover * (base - q) ** 2:.3f}     {n:4d}  |"
                f" {p_only:.2f}    {one:.2f}       {five:.2f}"
            )


if __name__ == "__main__":
    main()
