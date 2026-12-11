"""Checks for bounded elaboration of prefix conditional values."""

import unittest

from representation import parse


class PrefixValues(unittest.TestCase):
    def test_conditional_values_elaborate_to_lazy_bodies(self):
        text = "(let lo i32 (if (< x y) x y) (return (if (< lo 0) lo -1)))"
        with self.assertRaises(ValueError):
            parse(text)
        result = parse(text, conditional_values=True)
        self.assertEqual(result["op"], "if")
        self.assertEqual(result["yes"]["value"]["name"], "x")
        self.assertEqual(result["no"]["value"]["name"], "y")
        self.assertEqual(result["yes"]["next"]["no"]["value"]["operator"], "neg")

    def test_conditional_expansion_is_bounded(self):
        text = "(return x)"
        for index in range(12):
            text = f"(let t{index} i32 (if (< x y) x y) {text})"
        with self.assertRaisesRegex(ValueError, "expansion budget"):
            parse(text, conditional_values=True)
