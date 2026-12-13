import json
from pathlib import Path
import tempfile
import threading
import unittest
from unittest.mock import MagicMock, patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import autorecord
from editor import Library, make_clips, save_project


class LibraryTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temporary.cleanup)
        self.folder = Path(self.temporary.name)
        self.library = Library(self.folder)
        self.url = self.library.start(open_browser=False, auto_export=False)
        self.addCleanup(self.library.close)

    def project(self, name='20261017-150000'):
        video = self.folder / (name + '.mp4')
        video.write_bytes(b'original video')
        path = self.folder / (name + '.json')
        save_project(path, dict(video=str(video), duration=10, bookmarks=[], clips=make_clips([], 10)))
        return path, video

    def post(self, route, data, headers=None):
        with urlopen(Request(self.url + route, data=json.dumps(data).encode(), headers=headers or {})) as response:
            return json.load(response)

    def test_all_projects_are_listed_without_reading_score_histories(self):
        for index in range(25):
            self.project(f'20261017-15{index:04}')
        with patch('editor.json.loads', side_effect=AssertionError('Should not parse scores for listing')):
            items = self.library.recordings()
        self.assertEqual(len(items), 25)
        self.assertGreater(items[0]['id'], items[-1]['id'])
        with urlopen(self.url + 'recordings') as response:
            self.assertEqual(len(json.load(response)), 25)
        with urlopen(self.url) as response:
            self.assertIn('전체 녹화', response.read().decode())

    def test_open_existing_project_reuses_editor_and_preserves_selection(self):
        path, video = self.project()
        with patch('editor.run_ffmpeg') as ffmpeg, patch('editor.export_video') as export:
            result = self.post('open', dict(id=path.name))
            self.assertEqual(result, self.post('open', dict(id=path.name)))
            with urlopen(result['url'] + 'project') as response:
                state = json.load(response)
            self.assertEqual(state['library_url'], self.url)
            self.assertFalse(state['project']['clips'][0]['selected'])
            ffmpeg.assert_not_called()
            export.assert_not_called()
        self.assertEqual(video.read_bytes(), b'original video')

    def test_default_delete_preserves_original_and_edited_videos(self):
        path, video = self.project()
        csv = path.with_suffix('.csv')
        preview = path.with_suffix('.preview.mp4')
        edited = path.with_name(path.stem + '-edited-example.mp4')
        for target in (csv, preview, edited):
            target.write_bytes(b'related')
        self.post('open', dict(id=path.name))
        self.post('delete', dict(id=path.name, confirm=True))
        for target in (path, csv, preview):
            self.assertFalse(target.exists())
        self.assertTrue(video.exists())
        self.assertTrue(edited.exists())
        self.assertEqual(self.library.editors, {})
        self.assertEqual(self.library.recordings(), [])

    def test_original_deletion_requires_explicit_matching_confirmation(self):
        path, video = self.project()
        for data in [dict(id=path.name), dict(id=path.name, confirm=True, original=True),
                     dict(id=path.name, confirm=True, original='yes')]:
            with self.assertRaises(HTTPError) as failed:
                self.post('delete', data)
            self.assertEqual(failed.exception.code, 400)
            self.assertTrue(path.exists())
            self.assertTrue(video.exists())
        details = self.post('details', dict(id=path.name))
        self.assertTrue(details['exists'])
        self.post('delete', dict(id=path.name, confirm=True, original=True, video_confirmation=details['video']))
        self.assertFalse(path.exists())
        self.assertFalse(video.exists())

    def test_busy_editor_cannot_be_deleted(self):
        path, video = self.project()
        self.post('open', dict(id=path.name))
        self.library.editors[path.name].state['busy'] = True
        with self.assertRaises(HTTPError):
            self.post('delete', dict(id=path.name, confirm=True))
        self.assertTrue(path.exists())
        self.assertTrue(video.exists())

    def test_path_traversal_cross_origin_and_missing_video(self):
        path, video = self.project()
        for name in ('../outside.json', str(path), 'missing.json', path.stem + '.mp4'):
            with self.assertRaises(HTTPError):
                self.post('delete', dict(id=name, confirm=True))
        with self.assertRaises(HTTPError) as blocked:
            self.post('delete', dict(id=path.name, confirm=True), headers={'Origin': 'https://example.com'})
        self.assertEqual(blocked.exception.code, 403)
        self.assertTrue(path.exists())
        video.unlink()
        with self.assertRaises(HTTPError):
            self.post('open', dict(id=path.name))
        self.post('delete', dict(id=path.name, confirm=True))
        self.assertFalse(path.exists())

    def test_library_launch_does_not_connect_obs_or_load_audio(self):
        with patch('sys.argv', ['autorecord.py', '--library']), \
             patch('autorecord.Library') as library, patch('autorecord.threading.Event') as event, \
             patch('autorecord.socket.create_connection') as connect, patch('builtins.print'):
            event.return_value.wait.side_effect = KeyboardInterrupt
            with self.assertRaises(KeyboardInterrupt):
                autorecord.main()
        connect.assert_not_called()
        library.return_value.start.assert_called_once_with(auto_export=False)
        library.return_value.close.assert_called_once()

    def test_file_analysis_job_progress_result_and_single_job_limit(self):
        path, video = self.project()
        editor = MagicMock(path=path, url='http://local-editor', state={})
        release = threading.Event()
        self.addCleanup(release.set)
        finished = threading.Event()
        def analyze(source, directory, progress, model, *, manual_bookmarks=None):
            release.wait(timeout=5)
            progress(50, 'halfway')
            return editor
        with patch('file_analysis.analyze_video', side_effect=analyze) as analyze_file:
            self.post('analyze', dict(video=str(video)))
            with self.assertRaises(HTTPError):
                self.post('analyze', dict(video=str(video)))
            release.set()
            for _ in range(100):
                if not self.library.analysis['busy']:
                    break
                finished.wait(.01)
            self.assertFalse(self.library.analysis['busy'])
        with urlopen(self.url + 'analysis') as response:
            state = json.load(response)
        self.assertFalse(state['busy'])
        self.assertEqual(state['progress'], 100)
        self.assertEqual(state['url'], 'http://local-editor')
        self.assertIs(self.library.editors[path.name], editor)
        self.assertEqual(editor.state['library_url'], self.url)
        analyze_file.assert_called_once()

    def test_failed_analysis_restores_controls_and_reports_error(self):
        _, video = self.project()
        with patch('file_analysis.analyze_video', side_effect=ValueError('no audio')):
            self.post('analyze', dict(video=str(video)))
            wait = threading.Event()
            for _ in range(100):
                if not self.library.analysis['busy']:
                    break
                wait.wait(.01)
        self.assertFalse(self.library.analysis['busy'])
        self.assertEqual(self.library.analysis['message'], 'no audio')
        self.assertIsNone(self.library.analysis['url'])
        self.assertTrue(video.exists())


if __name__ == '__main__':
    unittest.main()
