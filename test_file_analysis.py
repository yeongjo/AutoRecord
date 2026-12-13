import io
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

import numpy as np

from editor import run_ffmpeg
from file_analysis import analyze_video, audio_windows


class FileAnalysisTests(unittest.TestCase):
    def test_streamed_windows_downmix_overlap_and_keep_short_tail(self):
        class PartialReads(io.BytesIO):
            def read(self, size):
                return super().read(min(size, 4096))
        audio = np.column_stack((np.full(36000, .2), np.full(36000, .6))).astype('<f4')
        windows = list(audio_windows(PartialReads(audio.tobytes()), 2))
        self.assertEqual([seconds for seconds, _ in windows], [0, .5, 1, 1.5])
        for _, window in windows:
            self.assertEqual(window.shape, (16000,))
            self.assertEqual(window.dtype, np.float32)
        np.testing.assert_allclose(windows[0][1], .4)
        np.testing.assert_allclose(windows[-1][1][:12000], .4)
        np.testing.assert_array_equal(windows[-1][1][12000:], 0)
        self.assertEqual(list(audio_windows(io.BytesIO(), 2)), [])
        with self.assertRaises(ValueError):
            list(audio_windows(io.BytesIO(b'bad'), 2))

    def test_short_audio_and_invalid_samples(self):
        window = list(audio_windows(io.BytesIO(np.ones(1600, dtype='<f4').tobytes()), 1))
        self.assertEqual(len(window), 1)
        np.testing.assert_array_equal(window[0][1][:1600], 1)
        np.testing.assert_array_equal(window[0][1][1600:], 0)
        with self.assertRaises(ValueError):
            list(audio_windows(io.BytesIO(np.array([np.nan], dtype='<f4').tobytes()), 1))

    @unittest.skipUnless(shutil.which('ffmpeg') and shutil.which('ffprobe'), 'FFmpeg required')
    def test_real_file_decode_all_tracks_creates_editable_project(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as temporary:
            folder = Path(temporary)
            source = folder / 'source.mp4'
            run_ffmpeg(['-f', 'lavfi', '-i', 'color=c=blue:s=160x90:r=25:d=2.25',
                        '-f', 'lavfi', '-i', 'sine=frequency=440:duration=2.25',
                        '-map', '0:v', '-map', '1:a', '-map', '1:a', '-c:v', 'libx264', '-c:a', 'aac', str(source)])
            original = source.read_bytes()
            model = lambda audio: (np.array([[.17, .03]], dtype=np.float32), None, None)
            progress = []
            with patch('editor.Editor.start', return_value='http://local') as start:
                editor = analyze_video(source, folder, lambda value, message: progress.append(value),
                                       (model, {0: 'Laughter', 1: 'Speech'}, [0]))
            project = json.loads(editor.path.read_text(encoding='utf-8'))
            self.assertEqual({sample['source'] for sample in project['samples']}, {'audio_1', 'audio_2'})
            self.assertTrue(project['bookmarks'])
            self.assertGreaterEqual(project['sample_count'], 8)
            self.assertTrue(project['clips'][0]['selected'])
            self.assertAlmostEqual(project['clips'][0]['end'], project['duration'])
            self.assertTrue(editor.path.with_suffix('.csv').exists())
            self.assertEqual(source.read_bytes(), original)
            self.assertEqual(progress, sorted(progress))
            start.assert_called_once_with(open_browser=False, auto_export=True)

    def test_missing_or_non_video_input_is_rejected(self):
        with self.assertRaises(ValueError):
            analyze_video(Path(__file__).with_suffix('.mp4'), Path(__file__).parent, lambda *_: None)
        with self.assertRaises(ValueError):
            analyze_video(Path(__file__), Path(__file__).parent, lambda *_: None)


if __name__ == '__main__':
    unittest.main()
