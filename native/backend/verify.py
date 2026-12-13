"""Development-only migration check against the Python reference and real FFmpeg.

The Rust worker receives a PATH without Python. --record also captures the current
screen/system audio/microphone for two seconds and checks automatic analysis/export.
"""
import json
import os
from pathlib import Path
import queue
import random
import subprocess
import sys
import threading
import time
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from editor import make_clips, select_bookmarks, select_laughter_windows
from score_graph import score_series

folder = ROOT / '.setup-temp' / ('rust-migration-' + str(time.time_ns()))
folder.mkdir(parents=True)
environment = dict(os.environ, PATH=str(Path(os.environ['SystemRoot']) / 'System32'))
binary = ROOT / 'native/backend/bin/autorecord-backend.exe'
errors = (folder / 'backend.log').open('wb')
worker = subprocess.Popen([str(binary), '--root', str(ROOT), '--directory', str(folder)],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors, env=environment)
responses = queue.Queue()
def read():
    for line in worker.stdout:
        responses.put(json.loads(line))
threading.Thread(target=read, daemon=True).start()

def call(route, **data):
    worker.stdin.write(json.dumps(dict(route=route, data=data)).encode() + b'\n')
    worker.stdin.flush()
    response = responses.get(timeout=90)
    if 'error' in response:
        raise ValueError(response['error'])
    return response['result']

def finish_analysis(expect_output=False):
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline:
        state = call('analysis')
        if not state['busy']:
            assert state.get('id'), (state, call('recording'))
            project = call('project', id=state['id'])
            if not project['busy']:
                if expect_output:
                    assert project.get('output') and Path(project['output']).is_file(), project
                return state['id'], project
        time.sleep(.1)
    raise AssertionError('Analysis/export timed out')

report = {}
reference = None
try:
    ffmpeg = ROOT / 'desktop/src-tauri/resources/media/ffmpeg.exe'
    video = folder / '테스트 영상.mp4'
    subprocess.run([str(ffmpeg), '-hide_banner', '-loglevel', 'error', '-nostdin', '-n',
                    '-f', 'lavfi', '-i', 'testsrc2=size=320x180:rate=12:duration=3.25',
                    '-f', 'lavfi', '-i', 'sine=frequency=440:duration=3.25',
                    '-f', 'lavfi', '-i', 'sine=frequency=880:duration=3.25',
                    '-map', '0:v', '-map', '1:a', '-map', '2:a', '-ac', '2',
                    '-c:v', 'libx264', '-c:a', 'aac', str(video)], check=True, env=environment)
    for seed in range(24):
        rng = random.Random(seed)
        samples = [dict(seconds=i / 2, source=source, laughter_score=rng.choice([0, .04, .13, .2, .99]))
                   for source in ('mic', 'desktop') for i in range(80)]
        manual = [dict(seconds=25, source='manual', laughter_score=None)]
        detection = dict(threshold=.12, hits=rng.choice([1, 2, 3]), cooldown=rng.choice([0, 1, 10]))
        project = dict(version=1, video=str(video), duration=40, samples=samples, bookmarks=manual,
                       clips=make_clips(manual, 40), padding=dict(before=8, after=3), detection=detection)
        path = folder / f'comparison-{seed}.json'
        path.write_text(json.dumps(project), encoding='utf-8')
        before, after, threshold = rng.choice([0, .5, 8]), rng.choice([0, 1, 3]), rng.choice([.12, .2, .9])
        detection['threshold'] = threshold
        marks = select_bookmarks(samples, **detection) + manual
        windows = select_laughter_windows(samples, threshold, detection['hits']) + manual
        expected = make_clips(windows, 40, before, after)
        call('project_action', id=path.name, action='reselect', payload=dict(threshold=threshold, before=before, after=after))
        result = call('project', id=path.name)['project']
        assert result['clips'] == expected, (seed, result['clips'], expected)
        assert result['bookmarks'] == marks, seed
        assert call('project_scores', id=path.name) == score_series(project), seed
        saved = path.read_bytes()
        try:
            call('project_action', id=path.name, action='save', payload=dict(clips=[dict(start=2, end=1, selected=True)]))
            raise AssertionError('Accepted invalid clips')
        except ValueError:
            assert path.read_bytes() == saved
        call('delete', id=path.name, confirm=True)
        assert video.is_file()
    for invalid in ('../project.json', 'C:\\project.json'):
        try:
            call('project', id=invalid)
            raise AssertionError('Accepted unsafe path')
        except ValueError:
            pass
    call('analyze', video=str(video), manual_bookmarks=[1.5])
    project_id, state = finish_analysis()
    assert not state.get('output'), 'Analysis must not start an automatic export'
    call('project_action', id=project_id, action='export', payload=dict(clips=state['project']['clips']))
    project_id, state = finish_analysis(expect_output=True)
    actual = json.loads((folder / project_id).read_text(encoding='utf-8'))
    with urlopen(Request(state['video_url'], headers={'Range': 'bytes=0-15', 'Origin': 'http://127.0.0.1:1420'})) as response:
        assert response.status == 206 and len(response.read()) == 16
        assert response.headers['Access-Control-Allow-Origin'] == 'http://127.0.0.1:1420'
    from file_analysis import analyze_video
    reference_folder = folder / 'python-reference'
    reference_folder.mkdir()
    reference = analyze_video(video, reference_folder, lambda *_: None, manual_bookmarks=[1.5])
    expected = reference.project
    assert len(actual['samples']) == len(expected['samples'])
    differences = [abs(a['laughter_score'] - b['laughter_score']) for a, b in zip(actual['samples'], expected['samples'])]
    assert max(differences) < 1e-5, max(differences)
    assert [(c['start'], c['end'], c['selected']) for c in actual['clips']] == [(c['start'], c['end'], c['selected']) for c in expected['clips']]
    assert call('can_close')
    report = dict(selection_cases=24, sample_count=len(actual['samples']), max_score_difference=max(differences),
                  rust_analysis_and_export=True, no_automatic_export=True, protected_media_and_cors=True, python_not_on_worker_path=True)
    if '--record' in sys.argv:
        call('record_start', monitor=call('monitors')[0]['index'], microphone=True)
        assert not call('can_close')
        time.sleep(1)
        assert call('record_bookmark')['ok']
        time.sleep(1)
        call('record_stop')
        deadline = time.monotonic() + 60
        while call('recording')['busy'] and time.monotonic() < deadline:
            time.sleep(.1)
        capture = call('recording')
        assert capture.get('video'), capture
        assert capture.get('audio_preencoded'), capture
        report['recording_save_seconds'] = capture['save_seconds']
        recording_id, state = finish_analysis()
        assert not state.get('output'), 'Recording analysis must not start an automatic export'
        call('project_action', id=recording_id, action='export', payload=dict(clips=state['project']['clips']))
        recording_id, state = finish_analysis(expect_output=True)
        recorded = json.loads((folder / recording_id).read_text(encoding='utf-8'))
        assert any(mark['source'] == 'manual' for mark in recorded['bookmarks'])
        assert {row['source'] for row in recorded['samples']} == {'audio_1', 'audio_2'}
        assert call('can_close')
        report['hardware_recording_bookmark_analysis_export'] = True
        report['realtime_audio_encoding'] = True
    print(json.dumps(report, indent=2))
    (Path(__file__).parent / 'verification.json').write_text(json.dumps(report, indent=2), encoding='utf-8')
finally:
    if reference is not None:
        while reference.state['busy']:
            time.sleep(.1)
        reference.server.shutdown()
        reference.server.server_close()
    worker.stdin.close()
    try:
        worker.wait(timeout=5)
    except subprocess.TimeoutExpired:
        worker.kill()
        worker.wait()
    worker.stdout.close()
    errors.close()
