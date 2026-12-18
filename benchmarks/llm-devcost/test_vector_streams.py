"""Check the independent oracle and the native case numbering."""

import unittest

from vector_streams import INPUTS, TASKS, driver, expected


class StreamTasks(unittest.TestCase):
    def test_sentinel_is_independent_of_the_first_run(self):
        self.assertEqual(expected("changes", []), [91])
        self.assertEqual(expected("changes", [91, 91, -2, -2, 91]), [91, 91, -2, 91])

    def test_rises_compare_neighbors_and_skip_equal_values(self):
        self.assertEqual(expected("rises", []), [91])
        self.assertEqual(expected("rises", [5]), [91])
        self.assertEqual(expected("rises", [5, -3, -3, 0, 1, 0]), [91, 3, 1])

    def test_both_drivers_check_every_sample_set(self):
        for task in TASKS:
            segel = driver("segel", task, "")
            rust = driver("rust", task, "")
            for k, samples in enumerate(INPUTS, 1):
                values = expected(task, samples)
                self.assertIn(f"out.used != {len(values)} {{return {k};}}", segel)
                for i, value in enumerate(values):
                    self.assertIn(f"items[{i}] != {value} {{return {k};}}", segel)
                self.assertIn(f"fill(&{samples},vec![91]) != {values} {{std::process::exit({k});}}", rust)
