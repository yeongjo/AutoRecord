import json
import shutil
import subprocess
from pathlib import Path
import tempfile
import unittest
from unittest.mock import MagicMock, patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from editor import Editor, export_video, make_clips, open_recording, save_project, select_bookmarks, select_laughter_windows, validate_clips


class EditorTests(unittest.TestCase):
    def test_playback_bookmark_preserves_edits_and_persists(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as temporary:
            path = Path(temporary) / 'project.json'
            project = dict(video='source.mp4', duration=30, bookmarks=[], clips=make_clips([], 30))
            save_project(path, project)
            editor = Editor(path)
            url = editor.start(open_browser=False, auto_export=False)
            try:
                clips = [dict(start=2, end=4, selected=True, bookmarks=[], suitability_score=None)]
                body = dict(seconds=15, clips=clips, before=3, after=2)
                with urlopen(Request(url + 'bookmark', data=json.dumps(body).encode())) as response:
                    result = json.load(response)
                saved = json.loads(path.read_text(encoding='utf-8'))
                self.assertEqual([(c['start'], c['end']) for c in saved['clips']], [(2, 4), (12, 17)])
                self.assertEqual(saved['bookmarks'], [dict(seconds=15, source='manual', laughter_score=None)])
                self.assertEqual(result['project'], saved)
                for seconds in [-1, 31, True, float('nan')]:
                    body['seconds'] = seconds
                    with self.assertRaises(HTTPError):
                        urlopen(Request(url + 'bookmark', data=json.dumps(body).encode()))
                self.assertEqual(json.loads(path.read_text(encoding='utf-8')), saved)
            finally:
                editor.server.shutdown()
                editor.server.server_close()

    def test_manual_bookmarks_merge_with_each_other_and_laughter(self):
        manual = [dict(seconds=s, source='manual', laughter_score=None) for s in (10, 18, 25)]
        clips = make_clips(manual, 40, before=5, after=5)
        chosen = [clip for clip in clips if clip['selected']]
        self.assertEqual([(c['start'], c['end']) for c in chosen], [(5, 30)])
        self.assertEqual(chosen[0]['bookmarks'], manual)
        self.assertIsNone(chosen[0]['suitability_score'])
        clips = make_clips(manual, 40, before=1, after=1)
        self.assertEqual(sum(c['selected'] for c in clips), 3)
        mixed = [dict(seconds=12, source='mic', laughter_score=.2),
                 dict(seconds=20, source='manual', laughter_score=None)]
        selected = [c for c in make_clips(mixed, 40) if c['selected']]
        self.assertEqual([(c['start'], c['end']) for c in selected], [(4, 23)])
        self.assertEqual(selected[0]['suitability_score'], 20)

    def test_padding_controls_merging_and_validates_input(self):
        marks = [dict(seconds=s, laughter_score=.2) for s in (10, 20)]
        selected = lambda clips: [(c['start'], c['end']) for c in clips if c['selected']]
        self.assertEqual(selected(make_clips(marks, 40, before=0, after=0)), [(10, 11), (20, 21)])
        self.assertEqual(selected(make_clips(marks, 40, before=6, after=3)), [(4, 24)])
        self.assertEqual(selected(make_clips(marks, 40, before=60, after=60)), [(0, 40)])
        for value in (-1, 61, float('nan'), float('inf'), True, '8', None):
            for key in ('before', 'after'):
                with self.assertRaises(ValueError):
                    make_clips(marks, 40, **{key: value})

    def test_continuous_laughter_extends_past_bookmark_cooldown(self):
        samples = [dict(seconds=10 + i * .5, source='mic', laughter_score=.2) for i in range(59)]
        marks = select_bookmarks(samples, .12)
        self.assertEqual([mark['seconds'] for mark in marks], [10, 20, 30])
        clips = make_clips(select_laughter_windows(samples, .12), 60)
        self.assertEqual([(c['start'], c['end']) for c in clips if c['selected']], [(2, 43)])
        self.assertEqual(len(clips[1]['bookmarks']), 59)

    def test_padding_connects_across_sources_and_splits_only_when_separated(self):
        for second, expected in [(22, [(2, 26)]), (22.5, [(2, 14), (14.5, 26.5)])]:
            samples = [dict(seconds=10, source='mic', laughter_score=.2),
                       dict(seconds=second, source='discord', laughter_score=.3)]
            clips = make_clips(select_laughter_windows(samples, .12), 40)
            self.assertEqual([(c['start'], c['end']) for c in clips if c['selected']], expected)

    def test_persistence_keeps_the_beginning_and_tail_without_crossing_gaps(self):
        samples = [dict(seconds=s, source='mic', laughter_score=.2) for s in [10, 10.5, 11, 11.5, 12, 20, 20.5]]
        selected = select_laughter_windows(samples, .12, hits=2)
        self.assertEqual([sample['seconds'] for sample in selected], [10, 10.5, 11, 11.5, 12])
        samples.insert(1, dict(seconds=10.25, source='discord', laughter_score=.2))
        self.assertEqual(select_laughter_windows(samples, .12, hits=2), selected)

    def test_completed_recording_builds_clips_from_all_scores(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as temporary:
            samples = [dict(seconds=10 + i * .5, source='mic', laughter_score=.2) for i in range(19)]
            with patch('editor.media_tool', side_effect=RuntimeError('no probe')), patch('editor.Editor.start', return_value='http://local'):
                editor = open_recording(Path(temporary) / 'session.csv', 'source.mp4', 30, [samples[0]], samples=samples)
            self.assertEqual(editor.project['bookmarks'], [samples[0]])
            self.assertEqual([(c['start'], c['end']) for c in editor.project['clips'] if c['selected']], [(2, 23)])

    def test_saved_scores_can_recover_a_low_score_without_model_inference(self):
        samples = [dict(seconds=1, source='mic', laughter_score=.17),
                   dict(seconds=1.1, source='discord', laughter_score=.18),
                   dict(seconds=12, source='mic', laughter_score=.16)]
        self.assertEqual(select_bookmarks(samples, .45), [])
        self.assertEqual(select_bookmarks(samples, .12), [samples[0], samples[2]])
        for threshold in [0, -1, 2, float('nan'), True, '0.12']:
            with self.assertRaises(ValueError):
                select_bookmarks(samples, threshold)
        sparse = [dict(seconds=s, source='mic', laughter_score=.2) for s in [0, .5, 4]]
        self.assertEqual(select_bookmarks(sparse, .12, hits=2), [])

    def test_aborted_video_request_is_not_replied_to_twice(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as temporary:
            folder = Path(temporary)
            video = folder / 'source.mp4'
            video.write_bytes(b'video data')
            path = folder / 'session.json'
            save_project(path, dict(video=str(video), duration=10, clips=make_clips([], 10)))
            editor = Editor(path)
            with patch('editor.ThreadingHTTPServer') as server, patch('editor.threading.Thread'):
                editor.start(open_browser=False, auto_export=False)
                handler_class = server.call_args.args[1]
            handler = object.__new__(handler_class)
            handler.path = '/' + editor.token + '/video'
            handler.headers = {}
            handler.send_response = MagicMock()
            handler.send_header = MagicMock()
            handler.end_headers = MagicMock()
            handler.wfile = MagicMock()
            handler.wfile.write.side_effect = ConnectionAbortedError(10053, 'Browser stopped reading')
            handler.do_GET()
            handler.send_response.assert_called_once_with(200)

    def test_no_selection_is_a_normal_editor_status(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as temporary:
            path = Path(temporary) / 'session.json'
            save_project(path, dict(video='source.mp4', duration=10, clips=make_clips([], 10)))
            editor = Editor(path)
            with patch('editor.threading.Thread') as thread, patch('editor.export_video') as export:
                editor.render()
                thread.call_args.kwargs['target']()
            export.assert_not_called()
            self.assertFalse(editor.state['busy'])
            self.assertIn('기준값', editor.state['message'])

    @unittest.skipUnless(shutil.which('ffmpeg') and shutil.which('ffprobe'), 'FFmpeg required')
    def test_real_multitrack_video_export(self):
        from editor import run_ffmpeg
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as temporary:
            folder = Path(temporary)
            source = folder / 'source.mkv'
            run_ffmpeg(['-f', 'lavfi', '-i', 'color=c=blue:s=160x90:r=25:d=4',
                        '-f', 'lavfi', '-i', 'sine=frequency=440:duration=4',
                        '-map', '0:v', '-map', '1:a', '-map', '1:a',
                        '-c:v', 'libx264', '-c:a', 'aac', '-shortest', str(source)])
            original = source.read_bytes()
            clips = [dict(start=0, end=1, selected=True), dict(start=1, end=3, selected=False),
                     dict(start=3, end=4, selected=True)]
            output = export_video(dict(video=str(source), duration=4, clips=clips), folder / 'session.json')
            result = subprocess.run(['ffprobe', '-v', 'error', '-show_streams', '-show_format',
                                     '-of', 'json', output], capture_output=True, text=True, check=True)
            info = json.loads(result.stdout)
            self.assertAlmostEqual(float(info['format']['duration']), 2, delta=.25)
            self.assertEqual([s['codec_type'] for s in info['streams']], ['video', 'audio', 'audio'])
            self.assertEqual(source.read_bytes(), original)

    def test_merge_clamp_and_exclude_gaps(self):
        marks = [dict(seconds=s, laughter_score=v) for s, v in [(2, .5), (9, .9), (28, .7)]]
        clips = make_clips(marks, 30)
        self.assertEqual([(c['start'], c['end'], c['selected']) for c in clips],
                         [(0, 13, True), (13, 20, False), (20, 30, True)])
        self.assertEqual(clips[0]['suitability_score'], 90)
        self.assertEqual(len(clips[0]['bookmarks']), 2)
        validate_clips(clips, 30)
        self.assertFalse(make_clips([], 30)[0]['selected'])

    def test_invalid_edits(self):
        for start, end in [(-1, 2), (3, 2), (0, 31), (float('nan'), 2), (0, float('inf'))]:
            with self.assertRaises(ValueError):
                validate_clips([dict(start=start, end=end, selected=True)], 30)
        with self.assertRaises(ValueError):
            validate_clips([dict(start=0, end=10, selected=True), dict(start=5, end=15, selected=False)], 30)

    def test_local_editor_ranges_save_and_access_control(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as temporary:
            folder = Path(temporary)
            video = folder / 'original.mp4'
            video.write_bytes(b'0123456789')
            path = folder / 'session.json'
            samples = [dict(seconds=3, source='mic', laughter_score=.17),
                       dict(seconds=9, source='mic', laughter_score=.17)]
            project = dict(video=str(video), duration=10, bookmarks=[], clips=make_clips([], 10),
                           samples=samples, detection=dict(threshold=.45, hits=1, cooldown=10), sample_count=1)
            save_project(path, project)
            editor = Editor(path)
            url = editor.start(open_browser=False, auto_export=False)
            try:
                with urlopen(url) as response:
                    self.assertIn('AutoRecord', response.read().decode())
                with urlopen(Request(url + 'video', headers={'Range': 'bytes=2-5', 'Origin': 'http://127.0.0.1:1420'})) as response:
                    self.assertEqual(response.status, 206)
                    self.assertEqual(response.read(), b'2345')
                    self.assertEqual(response.headers['Content-Range'], 'bytes 2-5/10')
                    self.assertEqual(response.headers['Access-Control-Allow-Origin'], 'http://127.0.0.1:1420')
                with urlopen(Request(url + 'video', headers={'Origin': 'https://untrusted.example'})) as response:
                    self.assertIsNone(response.headers['Access-Control-Allow-Origin'])
                for suffix in ['../../original.mp4', 'unknown']:
                    with self.assertRaises(HTTPError):
                        urlopen(url + suffix)
                project['clips'][0]['selected'] = True
                body = json.dumps({'clips': project['clips']}).encode()
                with urlopen(Request(url + 'save', data=body)) as response:
                    self.assertEqual(response.status, 200)
                self.assertTrue(json.loads(path.read_text(encoding='utf-8'))['clips'][0]['selected'])
                with urlopen(Request(url + 'reselect', data=b'{"threshold":0.12}')) as response:
                    self.assertEqual(response.status, 200)
                saved = json.loads(path.read_text(encoding='utf-8'))
                self.assertEqual(saved['bookmarks'], samples[:1])
                self.assertEqual([(c['start'], c['end']) for c in saved['clips'] if c['selected']], [(0, 10)])
                self.assertEqual(saved['detection']['threshold'], .12)
                with urlopen(Request(url + 'reselect', data=b'{"threshold":0.12,"before":1.5,"after":0.5}')):
                    pass
                saved = json.loads(path.read_text(encoding='utf-8'))
                self.assertEqual(saved['padding'], dict(before=1.5, after=.5))
                self.assertEqual([(c['start'], c['end']) for c in saved['clips'] if c['selected']], [(1.5, 4.5), (7.5, 10)])
                self.assertEqual(Editor(path).project['padding'], saved['padding'])
                with self.assertRaises(HTTPError) as invalid:
                    urlopen(Request(url + 'reselect', data=b'{"threshold":0.12,"before":-1,"after":3}'))
                self.assertEqual(invalid.exception.code, 400)
                self.assertEqual(json.loads(path.read_text(encoding='utf-8')), saved)
                with urlopen(url + 'project') as response:
                    self.assertNotIn('samples', json.load(response)['project'])
                with urlopen(Request(url + 'reselect', data=b'{"threshold":0.45}')):
                    pass
                self.assertEqual(editor.project['bookmarks'], [])
                self.assertEqual(editor.project['padding'], dict(before=1.5, after=.5))
                manual = dict(seconds=5, source='manual', laughter_score=None)
                editor.project['bookmarks'].append(manual)
                with urlopen(Request(url + 'reselect', data=b'{"threshold":0.99,"before":1.5,"after":2}')):
                    pass
                self.assertEqual(editor.project['bookmarks'], [manual])
                self.assertEqual([(c['start'], c['end']) for c in editor.project['clips'] if c['selected']], [(3.5, 7)])
                with self.assertRaises(HTTPError) as blocked:
                    urlopen(Request(url + 'save', data=body, headers={'Origin': 'https://example.com'}))
                self.assertEqual(blocked.exception.code, 403)
                self.assertEqual(video.read_bytes(), b'0123456789')
                edited = path.with_name(path.stem + '-edited-test.mp4')
                edited.write_bytes(b'edited')
                self.assertEqual(Editor(path).state['output'], str(edited))
                editor.state['output'] = str(edited)
                with patch('editor.os.startfile') as open_folder:
                    with urlopen(Request(url + 'folder', data=b'{"path":"C:/ignored"}')) as response:
                        self.assertEqual(response.status, 200)
                    open_folder.assert_called_once_with(str(folder.resolve()))
                edited.unlink()
                with patch('editor.os.startfile') as open_folder:
                    with self.assertRaises(HTTPError):
                        urlopen(Request(url + 'folder', data=b'{}'))
                    open_folder.assert_not_called()
            finally:
                editor.server.shutdown()
                editor.server.server_close()

    def test_export_only_selected_and_preserve_original(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as temporary:
            folder = Path(temporary)
            video = folder / 'source.mp4'
            video.write_bytes(b'original')
            project = dict(video=str(video), duration=30,
                           clips=make_clips([dict(seconds=15, laughter_score=.8)], 30))
            commands = []
            def ffmpeg(arguments):
                commands.append(arguments)
                Path(arguments[-1]).write_bytes(b'edited')
            with patch('editor.run_ffmpeg', side_effect=ffmpeg):
                output = Path(export_video(project, folder / 'session.json'))
            self.assertEqual(len(commands), 2)
            self.assertEqual(commands[0][commands[0].index('-ss') + 1], '7')
            self.assertEqual(output.read_bytes(), b'edited')
            self.assertEqual(video.read_bytes(), b'original')
            self.assertEqual(len(list(folder.iterdir())), 2)
            for clip in project['clips']:
                clip['selected'] = False
            with self.assertRaises(ValueError):
                export_video(project, folder / 'session.json')

    def test_completed_recording_uses_media_duration_and_saves_metadata(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as temporary:
            folder = Path(temporary)
            mark = dict(seconds=2, laughter_score=.8, source='mic', top_sounds=[dict(label='Laughter', score=.8)])
            with patch('editor.media_tool', return_value='ffprobe'), \
                 patch('editor.subprocess.run') as run, patch('editor.Editor.start', return_value='http://local') as start:
                run.return_value.returncode = 0
                run.return_value.stdout = '12.5'
                editor = open_recording(folder / 'session.csv', folder / 'video.mp4', 12, [mark])
            self.assertEqual(editor.project['duration'], 12.5)
            self.assertEqual(editor.project['bookmarks'][0], mark)
            self.assertTrue((folder / 'session.json').exists())
            start.assert_called_once_with(open_browser=True, auto_export=True)


if __name__ == '__main__':
    unittest.main()
