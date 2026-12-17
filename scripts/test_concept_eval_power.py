#!/usr/bin/env python3
"""What the power script's table rests on, without running the simulation."""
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


if __name__ == "__main__":
    unittest.main()
