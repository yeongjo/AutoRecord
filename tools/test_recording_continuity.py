"""Windows hardware regression: frequent replay bookmarks must not interrupt capture.

Run with .venv/Scripts/python.exe tools/test_recording_continuity.py [--baseline].
Uses the optional audio probe dependencies already in analysis/volume-probe/vendor.
Test captures stay under .setup-temp; existing recordings are never touched.
"""
import json
from pathlib import Path
import subprocess
import sys
import threading
import time
import wave
import winsound

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'analysis/volume-probe/vendor'))
from pycaw.pycaw import AudioUtilities


def longest_silence(audio):
    # Ignore startup/shutdown and detect missing tone in 10 ms windows.
    audio = audio[48000:-48000]
    audio = audio[:len(audio) // 480 * 480].reshape(-1, 480)
    quiet = np.sqrt(np.mean(audio ** 2, axis=1)) < 1e-5
    best = run = 0
    for value in quiet:
        run = run + 1 if value else 0
        best = max(best, run)
    return best * .01


def main():
    baseline = '--baseline' in sys.argv
    folder = ROOT / '.setup-temp' / ('continuity-' + str(time.time_ns()))
    folder.mkdir(parents=True)
    tone = folder / 'tone.wav'
    samples = (.025 * np.sin(2 * np.pi * 997 * np.arange(48000) / 48000) * 32767).astype('<i2')
    with wave.open(str(tone), 'wb') as output:
        output.setnchannels(1)
        output.setsampwidth(2)
        output.setframerate(48000)
        output.writeframes(samples.tobytes())
    endpoint = AudioUtilities.GetSpeakers().EndpointVolume
    original_mute = endpoint.GetMute()
    binary = ROOT / ('.setup-temp/continuity-baseline-recorder.exe' if baseline else 'native/recorder/bin/autorecord-recorder.exe')
    capture = folder / 'capture'
    capture.mkdir()
    events = []
    process = None
    try:
        endpoint.SetMute(True, None)
        winsound.PlaySound(str(tone), winsound.SND_FILENAME | winsound.SND_ASYNC | winsound.SND_LOOP)
        with (folder / 'recorder.log').open('wb') as errors:
            process = subprocess.Popen([
                str(binary), str(capture), '1', '1', '60', '1280x720',
                str(ROOT / 'desktop/src-tauri/resources/media/ffmpeg.exe'), '--replay', '30',
            ], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors, text=True, encoding='utf-8',
                creationflags=subprocess.CREATE_NO_WINDOW)
            ready = threading.Event()

            def read():
                for line in process.stdout:
                    event = json.loads(line)
                    if event.get('ready'):
                        ready.set()
                    if 'replay_snapshot' in event:
                        events.append(event)

            reader = threading.Thread(target=read)
            reader.start()
            assert ready.wait(20), 'Recorder did not start'
            print('Capturing 32 seconds with 30 rapid save requests and regular segment rotation', flush=True)
            start = time.monotonic()
            for at in [2 + index * .2 for index in range(30)] + [30]:
                time.sleep(max(0, start + at - time.monotonic()))
                process.stdin.write('save\n')
                process.stdin.flush()
            time.sleep(max(0, start + 32 - time.monotonic()))
            process.stdin.write('stop\n')
            process.stdin.flush()
            process.wait(timeout=35)
            reader.join(timeout=5)
            assert not reader.is_alive()
            assert process.returncode == 0, (folder / 'recorder.log').read_text(encoding='utf-8')
    finally:
        winsound.PlaySound(None, 0)
        endpoint.SetMute(original_mute, None)
        if process and process.poll() is None:
            process.kill()
            process.wait()
    assert events, 'No saved snapshots'
    (folder / 'events.json').write_text(json.dumps(events, indent=2), encoding='utf-8')
    segments = {segment['file']: segment for event in events for segment in event['segments']}
    probe = ROOT / 'desktop/src-tauri/resources/media/ffprobe.exe'
    timestamps = []
    for name, segment in segments.items():
        data = json.loads(subprocess.check_output([
            str(probe), '-v', 'error', '-select_streams', 'v:0', '-show_packets',
            '-show_entries', 'packet=pts_time', '-of', 'json', str(capture / name),
        ], encoding='utf-8', creationflags=subprocess.CREATE_NO_WINDOW))
        timestamps.extend(segment['start'] + float(packet['pts_time']) for packet in data['packets'])
    timestamps.sort()
    gaps = np.diff(timestamps)
    chunks = sorted(capture.glob('desktop-*.f32le'), key=lambda path: int(path.stem.split('-')[-1]))
    audio = np.concatenate([np.fromfile(path, dtype='<f4') for path in chunks]).reshape(-1, 2).mean(axis=1)
    report = dict(baseline=baseline, snapshot_count=len(events), video_frames=len(timestamps),
                  max_video_gap_seconds=float(max(gaps)),
                  largest_gap_at_seconds=float(timestamps[int(np.argmax(gaps))]),
                  longest_tone_dropout_seconds=longest_silence(audio),
                  audio_seconds=len(audio) / 48000)
    (folder / 'results.json').write_text(json.dumps(report, indent=2), encoding='utf-8')
    print(json.dumps(report, indent=2), flush=True)
    print('Artifacts: ' + str(folder), flush=True)
    if not baseline:
        assert report['max_video_gap_seconds'] < .15, report
        assert report['longest_tone_dropout_seconds'] < .05, report


if __name__ == '__main__':
    main()
