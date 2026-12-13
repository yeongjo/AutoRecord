"""Hardware regression: change Windows volume during recording; check PCM and AAC.

Uses optional pycaw/comtypes under analysis/volume-probe/vendor, not runtime deps.
Restores the output volume/mute even when a check fails. Leaves local probe files.
"""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import time
import wave
import winsound

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'analysis/volume-probe/vendor'))
from pycaw.pycaw import AudioUtilities

binary = ROOT / 'native/recorder/bin/autorecord-recorder.exe'
ffmpeg = ROOT / 'desktop/src-tauri/resources/media/ffmpeg.exe'
folder = ROOT / '.setup-temp' / ('native-volume-' + str(time.time_ns()))
folder.mkdir(parents=True)
tone = folder / 'tone.wav'
samples = (.025 * np.sin(2 * np.pi * 997 * np.arange(48000) / 48000) * 32767).astype('<i2')
with wave.open(str(tone), 'wb') as output:
    output.setparams((1, 2, 48000, 0, 'NONE', 'not compressed'))
    output.writeframes(samples.tobytes())


def tone_dbfs(audio, start):
    window = audio[int(start * 48000):int(start * 48000) + 48000]
    assert len(window) == 48000, (start, len(audio))
    # Integrate nearby bins: capture clock drift/gaps change phase at exactly 997 Hz.
    spectrum = np.fft.rfft(window, axis=0)
    power = (2 * np.sum(np.abs(spectrum[989:1006]) ** 2, axis=0) / len(window) ** 2).mean()
    return float(10 * np.log10(max(power, 1e-20)))


endpoint = AudioUtilities.GetSpeakers().EndpointVolume
original_volume, original_mute = endpoint.GetMasterVolumeLevelScalar(), endpoint.GetMute()
results = []
longest_silence_ms = None
try:
    winsound.PlaySound(str(tone), winsound.SND_FILENAME | winsound.SND_ASYNC | winsound.SND_LOOP)
    for mode in ('system', 'device', 'device_compensated'):
        capture = folder / mode
        capture.mkdir()
        options = [] if mode == 'system' else ['--audio-options', json.dumps({'audio_capture_mode': mode})]
        with (capture / 'recorder.log').open('wb') as errors:
            process = subprocess.Popen([str(binary), str(capture), 'audio', '0', '60', '2x2', str(ffmpeg), *options],
                                       stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors)
            windows = []
            try:
                ready = json.loads(process.stdout.readline())
                assert ready['ready'] is True, ready
                origin = time.monotonic() - ready['elapsed']
                states = [(0, False), (.8, False), (.1, False), (.5, False), (1, False), (.8, True), (0, False)] if mode != 'device' else [(0, False), (.8, False)]
                for volume, muted in states:
                    endpoint.SetMasterVolumeLevelScalar(volume, None)
                    endpoint.SetMute(muted, None)
                    time.sleep(.6)
                    windows.append((volume, muted, time.monotonic() - origin + .1))
                    time.sleep(1.3)
                process.communicate(b'stop\n', timeout=30)
                assert process.returncode == 0, (capture / 'recorder.log').read_text(encoding='utf-8')
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()
                process.stdin.close()
                process.stdout.close()
        pcm = np.fromfile(capture / 'desktop.f32le', dtype='<f4').reshape(-1, 2)
        if mode == 'system':
            silent = np.max(np.abs(pcm[24000:-24000]), axis=1) < 1e-9
            edges = np.diff(np.r_[False, silent, False].astype(np.int8))
            runs = np.flatnonzero(edges == -1) - np.flatnonzero(edges == 1)
            longest_silence_ms = float(max(runs, default=0) / 48)
            assert longest_silence_ms < 20, ('Gap during volume/mute change', longest_silence_ms)
        assert (capture / 'desktop.m4a.ready').is_file(), 'Live AAC did not finish'
        decoded = subprocess.check_output([str(ffmpeg), '-v', 'error', '-i', str(capture / 'desktop.m4a'), '-f', 'f32le', '-ar', '48000', '-ac', '2', 'pipe:1'])
        aac = np.frombuffer(decoded, dtype='<f4').reshape(-1, 2)
        for volume, muted, start in windows:
            row = dict(mode=mode, volume=volume, muted=muted, pcm_dbfs=tone_dbfs(pcm, start), aac_dbfs=tone_dbfs(aac, start))
            results.append(row)
            print(json.dumps(row), flush=True)
finally:
    winsound.PlaySound(None, 0)
    endpoint.SetMasterVolumeLevelScalar(original_volume, None)
    endpoint.SetMute(original_mute, None)
    (folder / 'results.json').write_text(json.dumps(results, indent=2), encoding='utf-8')

system = [r for r in results if r['mode'] == 'system']
assert len(system) == 7, results
for codec in ('pcm_dbfs', 'aac_dbfs'):
    levels = [r[codec] for r in system]
    assert min(levels) > -50, (codec, levels)
    assert max(levels) - min(levels) < .2, (codec, levels)
    corrected = [r[codec] for r in results if r['mode'] == 'device_compensated' and r['volume'] > 0 and not r['muted']]
    assert len(corrected) == 4 and all(abs(level - levels[0]) < .2 for level in corrected), (codec, corrected, levels[0])
report = dict(binary_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(), longest_silence_ms=longest_silence_ms, results=results)
(Path(__file__).parent / 'volume-verification.json').write_text(json.dumps(report, indent=2), encoding='utf-8')
