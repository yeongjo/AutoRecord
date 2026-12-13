"""Explicit hardware check of graceful and forcibly interrupted fragmented MP4."""
import json
from pathlib import Path
import queue
import subprocess
import sys
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
binary = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / 'native/recorder/bin/autorecord-recorder.exe'
ffprobe = ROOT / 'desktop/src-tauri/resources/media/ffprobe.exe'
ffmpeg = ROOT / 'desktop/src-tauri/resources/media/ffmpeg.exe'
folder = ROOT / '.setup-temp' / ('recording-recovery-' + str(time.time_ns()))
folder.mkdir(parents=True)
report = []
for mode, seconds in [('graceful', 3), ('interrupted', 6)]:
    capture = folder / mode
    capture.mkdir()
    with (capture / 'recorder.log').open('wb') as errors:
        process = subprocess.Popen([str(binary), str(capture), '1', '0', '60', str(ffmpeg)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors)
        replies = queue.Queue()
        threading.Thread(target=lambda: replies.put(process.stdout.readline()), daemon=True).start()
        try:
            ready = replies.get(timeout=30)
            assert ready and json.loads(ready)['ready'], (capture / 'recorder.log').read_text()
            time.sleep(seconds)
            if mode == 'interrupted':
                process.kill()
                process.wait(timeout=10)
            else:
                process.communicate(b'stop\n', timeout=30)
                assert process.returncode == 0, (capture / 'recorder.log').read_text()
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
            process.stdin.close()
            process.stdout.close()
    video = capture / 'video.mp4'
    probe = subprocess.run([str(ffprobe), '-v', 'error', '-select_streams', 'v:0', '-show_streams', '-show_format', '-count_packets', '-of', 'json', str(video)], capture_output=True, timeout=30)
    assert probe.returncode == 0, probe.stderr.decode(errors='replace')
    info = json.loads(probe.stdout)
    stream = info['streams'][0]
    assert int(stream['nb_read_packets']) > 0
    assert stream['r_frame_rate'] == '60/1', stream['r_frame_rate']
    assert b'moof' in video.read_bytes(), 'File is not fragmented MP4'
    if mode == 'graceful':
        assert (capture / 'desktop.m4a.ready').is_file(), 'Realtime audio encoding did not finish'
    assert (capture / 'desktop.f32le').stat().st_size > 0, 'Recovery PCM is missing'
    report.append(dict(mode=mode, duration=float(info['format']['duration']), fps=stream['r_frame_rate'], packets=int(stream['nb_read_packets'])))
print(json.dumps(report, indent=2))
(Path(__file__).parent / 'recovery-verification.json').write_text(json.dumps(report, indent=2), encoding='utf-8')
