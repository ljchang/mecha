#!/usr/bin/env python3
"""Power of the Tested rule in docs/CONCEPT-EVAL-DESIGN.md (§4), computed exactly.

Reads nothing: no session, no store. It is arithmetic about the contract,
with no sampling and so no seed.

    python3 scripts/concept-eval-power.py [BASE_RATE [POINTS ...]]

With no sizes it prints 30, 60, 120 and 240 points; a generation's report
passes its own base rate and its own test side.

A test side has N independent points. A concept matches each point with
probability COVER; where it matches it forecasts Q and the outcome is 1 with
probability Q (the forecast frozen on train is exactly right, which is kind
to the concept); elsewhere it abstains and the paired difference is zero. Q
is the base rate moved towards whichever end has room: up at a base rate of
one half or under, down above it, where the concept worth having is the one
that says the failure persists. A row that cannot exist is left out and
named, never clamped or printed: a move the base rate has no room for, or a
share of points matched that the base rate cannot carry (the base rate is
over all points, so matching half of them at 0.35 under a base rate of 0.75
would need the rest to succeed at 1.15).

A side counts as found when it meets every part of the Tested rule: at
least 8 matches, a gain of at least 0.04, and the exact one-sided binomial
p-value at or under the level. Two levels are printed: 0.05 (one concept
tested) and 0.01 (the first of five under Holm, the worst case).

The test. A matched point's paired difference is (b - q)(b + q - 2y), so
its mean is above zero exactly when the true matched rate is on the
concept's side of the midpoint (b + q) / 2. "No better than the baseline"
is therefore a statement about one binomial rate, and the p-value is its
exact tail at the midpoint.
"""
import sys
from math import exp, lgamma, log, log1p

MATCHES = 8
GAIN = 0.04
MOVES = ((0.4, 0.5), (0.4, 0.25), (0.3, 0.5), (0.3, 0.25), (0.2, 0.5))
SIZES = (30, 60, 120, 240)
# A forecast nearer an end than this is not a row: the smoothed rate of §3
# cannot reach it from the 8 train matches the rule asks for (9 / 10 at most
# from 8, and 0.98 only from 48 that all went one way).
ROOM = 0.02
LOOKS = (20, 40, 60)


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


def pmf(k, n, p):
    # Combine the factors in logs. The coefficient can overflow even when
    # the mass is near the mode. Handle certain outcomes before log(0).
    if k < 0 or k > n:
        return 0.0
    if p == 0 or p == 1:
        return float(k == n * p)
    coefficient = lgamma(n + 1) - lgamma(k + 1) - lgamma(n - k + 1)
    return exp(coefficient + k * log(p) + (n - k) * log1p(-p))


def p_value(k, m, base, q):
    """Exact one-sided p for k successes in m matches: the chance of a result
    at least this far towards the concept when the true matched rate sits at
    the midpoint, where the concept is exactly no better than the baseline."""
    mid = (base + q) / 2
    if q > base:
        return sum(pmf(j, m, mid) for j in range(k, m + 1))
    return sum(pmf(j, m, mid) for j in range(0, k + 1))


def gain(k, m, n, base, q):
    return (k * difference(base, q, 1.0) + (m - k) * difference(base, q, 0.0)) / n


def found(n, cover, base, q, level, rate=None, rule=True):
    """The chance a side meets the rule. `rate` is the true matched success
    rate (the forecast itself unless given); `rule=False` asks the p-value alone."""
    rate = q if rate is None else rate
    total = 0.0
    for m in range(0, n + 1):
        pm = pmf(m, n, cover)
        if pm == 0.0 or (rule and m < MATCHES):
            continue
        inner = 0.0
        for k in range(0, m + 1):
            if rule and gain(k, m, n, base, q) < GAIN - 1e-12:
                continue
            if m > 0 and p_value(k, m, base, q) <= level:
                inner += pmf(k, m, rate)
        total += pm * inner
    return total


def needed(m, base, q, level):
    """The fewest matches going the concept's way that pass at this level, or None."""
    order = range(0, m + 1) if q > base else range(m, -1, -1)
    for k in order:
        if p_value(k, m, base, q) <= level and gain(k, m, m, base, q) > 0:
            return k if q > base else m - k
    return None


def any_look(base, q, level, rate=None):
    """The chance the shadow gate of §6 admits at any of its looks. The looks
    are nested (the 40 contain the 20), so this is the joint chance, not the
    sum of three. `rate` is the true matched success rate, the forecast
    itself unless given."""
    rate = q if rate is None else rate
    way = rate if q > base else 1 - rate
    still, admitted, seen = {0: 1.0}, 0.0, 0
    for m in LOOKS:
        need, step, after = needed(m, base, q, level), m - seen, {}
        for had, weight in still.items():
            for more in range(step + 1):
                total = had + more
                share = weight * pmf(more, step, way)
                if need is not None and total >= need:
                    admitted += share
                else:
                    after[total] = after.get(total, 0.0) + share
        still, seen = after, m
    return admitted


def main():
    base = float(sys.argv[1]) if len(sys.argv) > 1 else 0.5
    sizes = tuple(int(a) for a in sys.argv[2:]) or SIZES
    print(f"base rate {base}; exact")
    print("moved cover true_gain points | p_only  rule@0.05  rule@0.01")
    for moved, cover in MOVES:
        why = left_out(base, moved, cover)
        if why:
            print(f"{moved:.2f}  {cover:.2f}  left out at a base rate of {base}: {why}")
    for moved, cover, q in rows(base):
        for n in sizes:
            print(
                f"{abs(q - base):.2f}  {cover:.2f}  {cover * (base - q) ** 2:.3f}     {n:4d}  |"
                f" {found(n, cover, base, q, 0.05, rule=False):.2f}"
                f"    {found(n, cover, base, q, 0.05):.2f}"
                f"       {found(n, cover, base, q, 0.01):.2f}"
            )
    level = 0.05 / len(LOOKS)
    print("shadow gate (§6), level 0.05 / 3: matches that must go the concept's way,")
    print("then the chance of admission at any look: for a concept that is right,")
    print("and for one no better than the baseline")
    for b, q in ((0.5, 0.9), (0.5, 0.8), (0.75, 0.35)):
        counts = ", ".join(f"{needed(m, b, q, level)} of {m}" for m in LOOKS)
        print(
            f"  baseline {b}, forecast {q}: {counts};"
            f" right {any_look(b, q, level):.2f},"
            f" no better {any_look(b, q, level, rate=(b + q) / 2):.3f}"
        )


if __name__ == "__main__":
    main()
