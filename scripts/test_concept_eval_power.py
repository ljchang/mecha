#!/usr/bin/env python3
"""What the evaluation contract's power table rests on."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location(
    "power", Path(__file__).with_name("concept-eval-power.py")
)
power = importlib.util.module_from_spec(spec)
spec.loader.exec_module(power)

BASES = (0.1, 0.25, 0.4, 0.5, 0.6, 0.7, 0.75, 0.8, 0.9)


class Table(unittest.TestCase):
    def test_the_true_gain_column_is_the_expected_difference(self):
        # With the outcome 1 at rate q, the mean matched difference is (q - b)^2.
        for base in BASES:
            for _, _, q in power.rows(base):
                mean = q * power.difference(base, q, 1.0) + (1 - q) * power.difference(base, q, 0.0)
                self.assertAlmostEqual(mean, (q - base) ** 2, places=12)

    def test_no_two_rows_repeat_at_any_base_rate(self):
        # A clamped forecast made rows identical above a base rate of 0.58.
        for base in BASES:
            printed = [(cover, round(q, 9)) for _, cover, q in power.rows(base)]
            self.assertEqual(len(printed), len(set(printed)), base)

    def test_a_move_is_the_size_it_says_or_is_left_out(self):
        low, high = power.ROOM, 1 - power.ROOM
        for base in BASES:
            for moved, _ in power.MOVES:
                q = power.forecast(base, moved)
                if q is None:
                    self.assertFalse(low <= base + moved <= high and base <= 0.5)
                    self.assertFalse(low <= base - moved <= high and base > 0.5)
                else:
                    self.assertAlmostEqual(abs(q - base), moved, places=12)
                    self.assertTrue(low <= q <= high)

    def test_the_move_goes_where_there_is_room(self):
        self.assertGreater(power.forecast(0.5, 0.4), 0.5)
        self.assertLess(power.forecast(0.75, 0.4), 0.75)
        self.assertIsNone(power.forecast(0.4, 0.4 + 0.2))

    def test_every_row_is_a_concept_that_can_exist(self):
        # The base rate is over all points: what the unmatched ones must do
        # to keep it has to be a rate too.
        for base in BASES:
            for _, cover, q in power.rows(base):
                rest = (base - cover * q) / (1 - cover)
                self.assertTrue(0.0 <= rest <= 1.0, (base, cover, q, rest))
        # Half the points at 0.35 under a base rate of 0.75 is not one.
        self.assertIsNotNone(power.left_out(0.75, 0.4, 0.5))
        self.assertIsNone(power.left_out(0.75, 0.4, 0.25))
        self.assertEqual(len(power.rows(0.5)), len(power.MOVES))


class Test(unittest.TestCase):
    def test_large_binomial_masses_and_certain_outcomes(self):
        # The central coefficient alone overflows a float well before 5,000.
        self.assertAlmostEqual(sum(power.pmf(k, 5000, 0.5) for k in range(5001)), 1, places=10)
        self.assertEqual(power.pmf(0, 5000, 0), 1)
        self.assertEqual(power.pmf(5000, 5000, 1), 1)
        self.assertEqual(power.pmf(1, 5000, 0), 0)
        self.assertEqual(power.pmf(4999, 5000, 1), 0)

    def test_the_mean_difference_is_zero_exactly_at_the_midpoint(self):
        # The null the p-value is taken at is the one the contract names.
        for base, q in ((0.5, 0.9), (0.75, 0.35), (0.2, 0.5)):
            mid = (base + q) / 2
            mean = mid * power.difference(base, q, 1.0) + (1 - mid) * power.difference(base, q, 0.0)
            self.assertAlmostEqual(mean, 0.0, places=12)

    def test_a_concept_no_better_than_the_baseline_passes_no_more_than_the_level(self):
        # A sign-flip test on these differences passed such a concept 0.107
        # of the time at a level of 0.05: its two values differ in size, so
        # equal signs is not a mean of zero.
        for base, q in ((0.5, 0.9), (0.5, 0.98), (0.75, 0.35), (0.3, 0.6)):
            mid = (base + q) / 2
            for m in (8, 20, 40, 60):
                size = power.found(m, 1.0, base, q, 0.05, rate=mid, rule=False)
                self.assertLessEqual(size, 0.05 + 1e-12, (base, q, m, size))

    def test_three_looks_at_a_third_of_the_level_stay_under_it(self):
        for base, q in ((0.5, 0.9), (0.5, 0.98), (0.75, 0.35), (0.3, 0.6)):
            mid = (base + q) / 2
            # The sum of the three looks bounds the joint chance from above,
            # and the joint chance is what the design quotes.
            bound = sum(
                power.found(m, 1.0, base, q, 0.05 / 3, rate=mid, rule=False) for m in power.LOOKS
            )
            joint = power.any_look(base, q, 0.05 / 3, rate=mid)
            self.assertLessEqual(bound, 0.05)
            self.assertLessEqual(joint, bound + 1e-12)
            self.assertGreaterEqual(
                joint, power.found(20, 1.0, base, q, 0.05 / 3, rate=mid, rule=False) - 1e-12
            )

    def test_the_shadow_figures_the_design_quotes(self):
        level = 0.05 / 3
        self.assertEqual(round(power.any_look(0.5, 0.9, level), 2), 0.97)
        self.assertEqual(round(power.any_look(0.5, 0.8, level), 2), 0.64)
        for base, q in ((0.5, 0.9), (0.5, 0.8), (0.75, 0.35)):
            self.assertLess(power.any_look(base, q, level, rate=(base + q) / 2), 0.03)

    def test_the_counts_the_design_quotes_for_the_shadow_gate(self):
        self.assertEqual([power.needed(m, 0.5, 0.9, 0.05 / 3) for m in (20, 40, 60)], [19, 35, 50])
        self.assertEqual(power.needed(20, 0.75, 0.35, 0.05 / 3), 15)

    def test_the_first_row_of_the_design_table(self):
        self.assertEqual(round(power.found(30, 0.5, 0.5, 0.9, 0.05), 2), 0.47)
        self.assertEqual(round(power.found(30, 0.5, 0.5, 0.9, 0.01), 2), 0.17)
        self.assertEqual(round(power.found(60, 0.5, 0.5, 0.9, 0.05), 2), 0.81)


if __name__ == "__main__":
    unittest.main()
