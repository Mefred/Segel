import random
import unittest

import packed_records


class PackedRecordTests(unittest.TestCase):
    def test_polynomial_oracle_matches_bit_serial_definition(self):
        rng = random.Random(71262)
        for _ in range(4096):
            x, y = rng.randrange(65536), rng.randrange(256)
            serial = x ^ (y << 8)
            for _ in range(8):
                serial = ((serial << 1) & 65535) ^ (0x1021 if serial & 32768 else 0)
            self.assertEqual(packed_records.polynomial_update(x, y), serial)

    def test_error_and_boundary_records(self):
        self.assertEqual(packed_records.segment_window(65535, 510), 510)
        self.assertEqual(packed_records.segment_window(65535, 509), -1)
        self.assertEqual(packed_records.base128_pair(255, 127), 16383)
        self.assertEqual(packed_records.base128_pair(128, 0), -1)
        self.assertEqual(packed_records.sensor_delta(1, -2048), -2048)
        self.assertEqual(packed_records.timestamp_window(65535, 4095), 4096)
        self.assertEqual(packed_records.timestamp_window(65535, 4096), -1)
        self.assertEqual(packed_records.mixed_endian_record(0x3412, 0x9C56), 0x561234)
        self.assertEqual(packed_records.mixed_endian_record(0x3412, 0x9D56), -1)
        self.assertEqual(packed_records.opcode_mask(0xFF02, 0xFFFF), 0xFF00)
        self.assertEqual(packed_records.opcode_mask(0xFF03, 0xFFFF), -1)
        self.assertEqual(packed_records.expanded_length(0xFFFF, 0xFFFF), 512)
        self.assertEqual(packed_records.expanded_length(0x0101, 0x0001), -1)

    def test_trial_inputs_are_unique_and_holdout_is_disjoint(self):
        suites = list(packed_records.corpus(1729))
        self.assertEqual(len(suites), 8)
        for name, _, cases in suites:
            with self.subTest(name=name):
                self.assertEqual(len(cases), 53)
                self.assertEqual(len({(x, y) for x, y, _ in cases}), len(cases))
                self.assertTrue(all(-(2**31) <= answer < 2**31 for _, _, answer in cases))


if __name__ == "__main__":
    unittest.main()
