import queue
import threading
import unittest
from unittest.mock import MagicMock, patch

import numpy as np

from autorecord import capture
from detector import Gate


class CaptureTests(unittest.TestCase):
    def test_one_second_windows_every_half_second(self):
        device = MagicMock()
        recorder = device.recorder.return_value.__enter__.return_value
        stop = threading.Event()
        chunks, errors = queue.Queue(), queue.Queue()
        blocks = [np.column_stack((np.full(8000, n), np.full(8000, n + 0.2)))
                  for n in (0.0, 0.2, 0.4, 0.6)]
        pending = iter(blocks)

        def record(numframes):
            self.assertEqual(numframes, 8000)
            block = next(pending)
            if block is blocks[-1]:
                stop.set()
            return block

        recorder.record.side_effect = record
        with patch("autorecord.time.monotonic", side_effect=[0.5, 1.0, 1.5, 2.0]):
            capture(device, "mic", chunks, errors, stop)

        self.assertTrue(errors.empty())
        device.recorder.assert_called_once_with(samplerate=16000, blocksize=16000)
        self.assertEqual(chunks.qsize(), 3)
        for index, expected_end in enumerate((1.0, 1.5, 2.0)):
            ended_at, audio = chunks.get_nowait()
            self.assertEqual(ended_at, expected_end)
            self.assertEqual(audio.dtype, np.float32)
            expected = np.concatenate(blocks[index:index + 2]).mean(axis=1)
            np.testing.assert_allclose(audio, expected, atol=1e-7)
            self.assertEqual(len(audio), 16000)

    def test_queue_overflow_reports_error(self):
        device = MagicMock()
        device.recorder.return_value.__enter__.return_value.record.return_value = np.zeros((8000, 2))
        chunks, errors = queue.Queue(maxsize=1), queue.Queue()
        chunks.put("occupied")
        capture(device, "discord", chunks, errors, threading.Event())
        self.assertIn("discord: inference cannot keep up", errors.get_nowait())
        self.assertEqual(chunks.get_nowait(), "occupied")

    def test_capture_failure_reports_error_without_partial_window(self):
        device = MagicMock()
        device.recorder.return_value.__enter__.return_value.record.side_effect = [
            np.zeros((8000, 2)), RuntimeError("device lost")]
        chunks, errors = queue.Queue(), queue.Queue()
        capture(device, "mic", chunks, errors, threading.Event())
        self.assertTrue(chunks.empty())
        self.assertEqual(errors.get_nowait(), "mic: device lost")

    def test_overlapping_persistence_and_cooldown(self):
        gate = Gate(threshold=0.12, hits_required=3, cooldown=10)
        self.assertFalse(gate.update(0.8, 5.0))
        self.assertFalse(gate.update(0.8, 5.5))
        self.assertTrue(gate.update(0.8, 6.0))
        for start in np.arange(6.5, 16.0, 0.5):
            self.assertFalse(gate.update(0.8, start))
        self.assertTrue(gate.update(0.8, 16.0))


if __name__ == "__main__":
    unittest.main()
