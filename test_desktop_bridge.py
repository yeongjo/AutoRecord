import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

from desktop_backend import dispatch
from editor import Library, save_project
from recording import Recorder


class DesktopBridgeTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.folder = Path(self.temporary.name)
        self.video = self.folder / 'source.mp4'
        self.video.write_bytes(b'original')
        self.path = self.folder / 'session.json'
        save_project(self.path, dict(version=1, video=str(self.video), duration=12,
                                    clips=[dict(start=0, end=12, selected=True)], bookmarks=[],
                                    samples=[dict(seconds=3, source='mic', laughter_score=.2)],
                                    detection=dict(threshold=.12, hits=1, cooldown=10), sample_count=1))
        self.library = Library(self.folder)
        self.library.start(open_browser=False, auto_export=False)
        self.recorder = Recorder(self.folder)

    def tearDown(self):
        self.library.close()
        self.temporary.cleanup()

    def call(self, route, **data):
        return dispatch(self.library, self.recorder, route, data)

    def test_react_project_actions_validate_and_preserve_original(self):
        state = self.call('project', id=self.path.name)
        self.assertNotIn('samples', state['project'])
        self.assertEqual(self.call('project_scores', id=self.path.name)['series'],
                         [dict(source='mic', points=[[3, .2]])])
        self.assertTrue(state['video_url'].endswith('/video'))
        original = self.path.read_bytes()
        with self.assertRaises(ValueError):
            self.call('project_action', id=self.path.name, action='save', payload=dict(clips=[dict(start=5, end=2, selected=True)]))
        self.assertEqual(self.path.read_bytes(), original)
        self.call('project_action', id=self.path.name, action='bookmark', payload=dict(seconds=8, before=1, after=1, clips=state['project']['clips']))
        self.call('project_action', id=self.path.name, action='reselect', payload=dict(threshold=.9, before=1, after=1))
        project = self.call('project', id=self.path.name)['project']
        self.assertEqual([(clip['start'], clip['end']) for clip in project['clips'] if clip['selected']], [(7, 9)])
        self.assertTrue(any(mark['source'] == 'manual' for mark in project['bookmarks']))
        self.assertEqual(self.video.read_bytes(), b'original')
        with self.assertRaises(ValueError):
            self.call('project', id='../session.json')
        with self.assertRaises(ValueError):
            self.call('project_scores', id='../session.json')

    def test_failed_recording_start_does_not_leave_close_blocked(self):
        with patch('recording.subprocess.Popen', side_effect=OSError('capture unavailable')):
            with self.assertRaises(OSError):
                self.recorder.start(1, False)
        self.assertFalse(self.recorder.snapshot()['busy'])
        self.assertTrue(self.call('can_close'))
        with self.assertRaises(ValueError):
            self.recorder.start(True, False)

    def test_recording_blocks_close_and_other_analysis(self):
        self.recorder.process = Mock()
        self.recorder.process.poll.return_value = None
        self.recorder.started = 0
        self.recorder.status['recording'] = True
        self.assertFalse(self.call('can_close'))
        with self.assertRaises(ValueError):
            self.call('analyze', video=str(self.video))
        self.recorder.status['recording'] = False


if __name__ == '__main__':
    unittest.main()
