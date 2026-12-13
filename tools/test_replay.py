"""Windows regression: rapid bookmarks, static-screen tails, audio, and final replay assembly."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import wave
import winsound

import numpy as np
from test_recording_continuity import AudioUtilities, longest_silence


def main():
    workspace = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser()
    parser.add_argument('seconds', nargs='?', type=int, default=32)
    parser.add_argument('--manual', action='store_true')
    parser.add_argument('--fps', type=int, choices=[30, 60], default=60)
    options = parser.parse_args()
    seconds, automatic = options.seconds, not options.manual
    assert seconds >= 10
    test_parent = workspace / '.setup-temp'
    test_parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='replay-smoke-', dir=test_parent) as temporary:
        root = Path(temporary).resolve()
        assert root.parent == test_parent.resolve()
        recorder = root / 'native/recorder/bin/autorecord-recorder.exe'
        recorder.parent.mkdir(parents=True)
        shutil.copy2(workspace / 'native/recorder/bin/autorecord-recorder.exe', recorder)
        for relative in ['desktop/src-tauri/resources/media', 'native/yamnet/models']:
            destination = root / relative
            destination.mkdir(parents=True)
            for file in (workspace / relative).iterdir():
                if file.is_file():
                    (destination / file.name).hardlink_to(file)
        directory = root / 'bookmarks'
        backend = subprocess.Popen([str(workspace / 'native/backend/bin/autorecord-backend.exe'), '--root', str(root), '--directory', str(directory)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding='utf-8')
        tone = root / 'tone.wav'
        with wave.open(str(tone), 'wb') as output:
            output.setnchannels(1)
            output.setsampwidth(2)
            output.setframerate(48000)
            output.writeframes((.025 * np.sin(2 * np.pi * 997 * np.arange(48000) / 48000) * 32767).astype('<i2').tobytes())
        endpoint = AudioUtilities.GetSpeakers().EndpointVolume
        original_mute = endpoint.GetMute()

        def request(route, data=None):
            backend.stdin.write(json.dumps({'route': route, 'data': data or {}}) + '\n')
            backend.stdin.flush()
            response = json.loads(backend.stdout.readline())
            assert 'error' not in response, response
            return response['result']

        def until(predicate, timeout=90):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                status = request('recording')
                assert not status.get('interrupted'), status
                assert not status.get('save_error'), status
                assert not status.get('live_error'), status
                if predicate(status):
                    return status
                time.sleep(.3)
            raise AssertionError(('timeout', status))

        try:
            endpoint.SetMute(True, None)
            winsound.PlaySound(str(tone), winsound.SND_FILENAME | winsound.SND_ASYNC | winsound.SND_LOOP)
            status = request('record_start', {'monitor': 1, 'microphone': True, 'fps': options.fps, 'resolution': '1280x720', 'replay': True, 'auto_laughter': automatic, 'checks_per_second': 24})
            assert status['recording'] and status['replay'] and status['auto_laughter'] == automatic, status
            assert 'F4 등록 실패' not in status['message'], status
            assert not request('can_close')
            print(f'{options.fps} fps replay: 30 rapid bookmarks, 24 checks/sec, {seconds}s capture', flush=True)
            until(lambda status: status['seconds'] >= 2)
            for _ in range(30):
                assert request('record_bookmark')['ok']
                time.sleep(.2)
            until(lambda status: status['seconds'] >= seconds, seconds + 30)
            assert request('record_bookmark')['ok']
            request('record_stop')
            status = until(lambda status: not status['recording'] and not status['busy'], 120)
            assert request('can_close')
            assert not list(directory.glob('*-capture'))
            assert len(request('recordings')) == 1
            video = Path(status['video'])
            project = json.loads(video.with_suffix('.json').read_text(encoding='utf-8'))
            assert sum(mark['source'] == 'manual' for mark in project['bookmarks']) == 31
            assert project['sample_count'] == len(project['samples']) > 0
            assert all(0 <= sample['seconds'] <= project['duration'] for sample in project['samples'])
            graph = request('project_scores', {'id': video.with_suffix('.json').name})
            assert graph['available'] and len(graph['series']) == 2 and all(series['points'] for series in graph['series']), graph
            probe_binary = root / 'desktop/src-tauri/resources/media/ffprobe.exe'
            ffmpeg = root / 'desktop/src-tauri/resources/media/ffmpeg.exe'
            probe = json.loads(subprocess.check_output([str(probe_binary), '-v', 'error', '-show_streams', '-show_format', '-of', 'json', str(video)], encoding='utf-8'))
            duration = float(probe['format']['duration'])
            assert len(probe['streams']) == 4
            for stream in probe['streams']:
                assert abs(float(stream.get('start_time', 0))) < .2, stream
                assert abs(float(stream['duration']) - duration) < .15, stream
            packets = json.loads(subprocess.check_output([str(probe_binary), '-v', 'error', '-select_streams', 'v:0', '-show_packets', '-show_entries', 'packet=pts_time', '-of', 'json', str(video)], encoding='utf-8'))['packets']
            timestamps = sorted(float(packet['pts_time']) for packet in packets)
            max_gap = float(max(np.diff(timestamps)))
            pcm = subprocess.check_output([str(ffmpeg), '-v', 'error', '-i', str(video), '-map', '0:a:1', '-ac', '1', '-ar', '48000', '-f', 'f32le', '-'])
            dropout = longest_silence(np.frombuffer(pcm, dtype='<f4'))
            decoded = subprocess.run([str(ffmpeg), '-v', 'error', '-xerror', '-i', str(video), '-map', '0', '-f', 'null', '-'], capture_output=True)
            assert decoded.returncode == 0 and not decoded.stderr, decoded.stderr.decode('utf-8', errors='replace')
            report = dict(fps=options.fps, captured_seconds=seconds, duration=duration, manual_bookmarks=31,
                          max_video_gap_seconds=max_gap, longest_tone_dropout_seconds=dropout,
                          samples=project['sample_count'], decode_errors=False)
            (test_parent / f'replay-continuity-{options.fps}.json').write_text(json.dumps(report, indent=2), encoding='utf-8')
            print(json.dumps(report, indent=2), flush=True)
            assert max_gap < .15 and dropout < .05, report
        finally:
            winsound.PlaySound(None, 0)
            endpoint.SetMute(original_mute, None)
            backend.stdin.close()
            try:
                backend.wait(timeout=10)
            except subprocess.TimeoutExpired:
                backend.kill()
                backend.wait()


if __name__ == '__main__':
    main()
