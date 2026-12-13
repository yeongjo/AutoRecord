"""Exercise OBS stop/event ordering without touching OBS or audio devices."""
import os
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import MagicMock, patch

import autorecord
from detector import LAUGHTER_CLASSES


class RecordingEditorTests(unittest.TestCase):
    def test_delayed_stop_event_does_not_close_the_next_recording(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as temporary:
            folder = Path(temporary)
            classes = folder / 'classes.csv'
            classes.write_text('index,display_name\n' + ''.join(
                f'{index},"{name}"\n' for index, name in enumerate(LAUGHTER_CLASSES)), encoding='utf-8')
            model = MagicMock()
            model.class_map_path.return_value.numpy.return_value = str(classes).encode()
            events = MagicMock()
            client = MagicMock()
            statuses = iter([(False, 0, None), (True, 2000, None), (False, 2000, None),
                             (True, 100, None), (True, 300, 'first.mp4'), (False, 500, 'second.mp4')])

            def status():
                try:
                    active, duration, stopped = next(statuses)
                except StopIteration:
                    raise KeyboardInterrupt
                if stopped:
                    callback = events.callback.register.call_args.args[0]
                    callback(SimpleNamespace(output_state='OBS_WEBSOCKET_OUTPUT_STOPPED', output_path=stopped))
                return SimpleNamespace(output_active=active, output_duration=duration, output_paused=False)

            client.get_record_status.side_effect = status
            callbacks = []

            def make_hotkey(callback):
                callbacks.append(callback)
                return MagicMock()

            def press_f4(_):
                for _ in range(3):
                    callbacks[0]()

            def connect(obs, port):
                client.get_record_status()
                return client, 'test'

            modules = {'soundcard': MagicMock(), 'tensorflow_hub': SimpleNamespace(load=lambda _: model),
                       'obsws_python': SimpleNamespace(ReqClient=lambda **_: client, EventClient=lambda **_: events)}
            with patch.dict('sys.modules', modules), patch.dict(os.environ, {'OBS_WEBSOCKET_PASSWORD': 'test', 'AUTORECORD_INFERENCE': 'tensorflow'}), \
                 patch('sys.argv', ['autorecord.py']), patch('autorecord.socket.create_connection'), \
                 patch('autorecord.__file__', str(folder / 'autorecord.py')), \
                 patch('autorecord.threading.Thread'), patch('autorecord.time.sleep', side_effect=press_f4), patch('autorecord.Library'), \
                 patch('autorecord.connect_obs', side_effect=connect), \
                 patch('autorecord.F4Hotkey', side_effect=make_hotkey), \
                 patch('autorecord.open_recording') as open_editor, patch('builtins.print'):
                with self.assertRaises(KeyboardInterrupt):
                    autorecord.main()
            self.assertEqual(open_editor.call_count, 2)
            self.assertEqual(open_editor.call_args_list[0].kwargs,
                             dict(samples=[], detection=dict(threshold=.12, hits=1, cooldown=10)))
            first, second = [call.args for call in open_editor.call_args_list]
            self.assertEqual(first[1:3], ('first.mp4', 2))
            self.assertEqual(len(first[3]), 3)
            self.assertTrue(all(mark['source'] == 'manual' for mark in first[3]))
            self.assertEqual(second[1:3], ('second.mp4', .3))
            self.assertNotEqual(first[0], second[0])
            rows = first[0].read_text(encoding='utf-8-sig').strip().splitlines()
            header = rows[0].split(',')
            self.assertEqual(len(rows), 4)
            self.assertEqual(header[:4], ['timecode', 'seconds', 'source', 'laughter_score'])
            self.assertIn('suitability_score', header)
            self.assertIn('top_sounds', header)
            events.disconnect.assert_called_once()


if __name__ == '__main__':
    unittest.main()
