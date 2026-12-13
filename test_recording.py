import io
import json
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

from recording import Recorder


class RecordingTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temporary.cleanup)
        self.folder = Path(self.temporary.name)
        self.recorder = Recorder(self.folder)
        self.recorder.folder = self.folder
        self.recorder.mark_path = self.folder / 'manual-bookmarks.json'
        self.recorder.started = time.monotonic() - 3
        self.recorder.status['recording'] = True
        self.recorder.error_log = io.BytesIO()
        self.recorder.process = Mock(returncode=1, stdin=io.BytesIO(), stdout=io.BytesIO())
        self.recorder.process.poll.return_value = 1
        self.recorder.marks = [1, 4]
        self.raw = [self.folder / name for name in ('video.mp4', 'desktop.f32le', 'microphone.f32le')]
        for path in self.raw:
            path.write_bytes(b'raw recovery data')

    def probe(self, audio_tracks):
        return Mock(returncode=0, stdout=json.dumps(dict(format=dict(duration='3'),
                    streams=[dict(codec_type='video')] + [dict(codec_type='audio')] * audio_tracks)))

    def test_interrupted_session_can_be_stopped_and_salvaged(self):
        state = self.recorder.snapshot()
        self.assertTrue(state['recording'])  # Keep the recovery button reachable.
        self.assertTrue(state['interrupted'])
        self.assertFalse(state['busy'])
        self.assertFalse(self.recorder.bookmark()['ok'])
        with patch('recording.run_ffmpeg') as mux, patch('recording.media_tool', return_value='ffprobe'), \
                patch('recording.subprocess.run', return_value=self.probe(3)):
            result = self.recorder.stop()
        self.assertEqual(result['manual_bookmarks'], [1, 3])
        self.assertIn('handler_name=AutoRecord Preview Mix', mux.call_args.args[0])
        self.assertTrue(all(not path.exists() for path in self.raw))
        self.assertFalse(self.recorder.snapshot()['busy'])
        self.assertIn('복구', self.recorder.snapshot()['message'])

    def test_missing_mixed_track_preserves_all_raw_files(self):
        with patch('recording.run_ffmpeg'), patch('recording.media_tool', return_value='ffprobe'), \
                patch('recording.subprocess.run', return_value=self.probe(2)):
            with self.assertRaises(RuntimeError):
                self.recorder.stop()
        self.assertTrue(all(path.is_file() for path in self.raw))
        self.assertFalse(self.recorder.snapshot()['busy'])
        self.assertFalse(self.recorder.snapshot()['recording'])
        self.assertIn(str(self.folder), self.recorder.snapshot()['message'])

    def test_no_audio_refuses_to_remove_video(self):
        for path in self.raw[1:]:
            path.unlink()
        with patch('recording.run_ffmpeg') as mux:
            with self.assertRaises(RuntimeError):
                self.recorder.stop()
        mux.assert_not_called()
        self.assertTrue(self.raw[0].is_file())


if __name__ == '__main__':
    unittest.main()
