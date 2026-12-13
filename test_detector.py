import unittest
import numpy as np
from detector import Gate, laughter_score, timecode, volume_meter


class DetectorTests(unittest.TestCase):
    def test_short_laugh_is_not_averaged_away(self):
        scores = np.array([[0.8, 0.99], [0.0, 0.99]])
        self.assertEqual(laughter_score(scores, [0]), 0.8)

    def test_laughter_subclass_and_unrelated_sound(self):
        scores = np.array([[0.01, 0.02, 0.99], [0.03, 0.7, 0.99]])
        self.assertEqual(laughter_score(scores, [0, 1]), 0.7)
        self.assertEqual(laughter_score(np.zeros((2, 3)), [0, 1]), 0)

    def test_invalid_laughter_score_does_not_trigger_gate(self):
        score = laughter_score(np.array([[0.8], [np.nan]]), [0])
        self.assertFalse(Gate(hits_required=1).update(score, 1))

    def test_volume_meter(self):
        silence = volume_meter(0, 0)
        self.assertIn("[--------------------]", silence)
        self.assertIn("-120.0 dBFS", silence)
        self.assertIn("-20.0 dBFS", volume_meter(0.1, 0.5))
        self.assertNotIn("NEAR CLIP", volume_meter(0.1, 0.5))
        self.assertIn("[####################]", volume_meter(1, 1))
        self.assertIn("NEAR CLIP", volume_meter(0.1, 1))

    def test_consecutive_hits_and_cooldown(self):
        gate = Gate()
        self.assertFalse(gate.update(0.8, 1))
        self.assertFalse(gate.update(0.1, 2))
        self.assertFalse(gate.update(0.8, 3))
        self.assertTrue(gate.update(0.8, 4))
        self.assertFalse(gate.update(0.8, 5))
        self.assertFalse(gate.update(0.8, 6))
        self.assertTrue(gate.update(0.8, 14))

    def test_invalid_and_timecode(self):
        gate = Gate()
        gate.update(0.9, 1)
        self.assertFalse(gate.update(float("nan"), 2))
        self.assertFalse(gate.update(0.9, 3))
        self.assertFalse(gate.update(0.9, -1))
        self.assertEqual(timecode(3661.125), "01:01:01.125")
        self.assertEqual(timecode(59.9996), "00:01:00.000")


if __name__ == "__main__":
    unittest.main()
