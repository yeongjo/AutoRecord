"""Compare all 521 scores and laughter decisions on synthetic and local audio."""
import argparse
import io
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
os.environ["AUTORECORD_INFERENCE"] = "tensorflow"
os.environ.setdefault("TF_CPP_MIN_LOG_LEVEL", "2")
import numpy as np
from detector import load_yamnet, laughter_score
from file_analysis import audio_windows
from native_detector import NativeYamnet

parser = argparse.ArgumentParser()
parser.add_argument("--video", type=Path, required=True)
args = parser.parse_args()
reference, _, indices = load_yamnet()
worker = NativeYamnet(Path(__file__).parent)
rows = []

def compare(name, audio):
    expected = np.asarray(reference(audio)[0])
    started = time.perf_counter()
    actual = worker(audio)[0]
    elapsed = time.perf_counter() - started
    error = float(np.max(np.abs(expected - actual)))
    old = laughter_score(expected, indices)
    new = laughter_score(actual, indices)
    assert error < .001, (name, error)
    assert (old >= .12) == (new >= .12), (name, old, new)
    rows.append(dict(name=name, max_score_error=error, tensorflow_laughter=old,
                     rust_laughter=new, rust_ms=elapsed * 1000))

try:
    compare("silence", np.zeros(16000, np.float32))
    compare("noise", np.random.default_rng(42).normal(0, .03, 16000).astype(np.float32))
    info = json.loads(subprocess.check_output(["ffprobe", "-v", "error", "-show_streams", "-of", "json", str(args.video)]))
    tracks = [track for track in info["streams"] if track["codec_type"] == "audio"]
    assert tracks, "Real audio required"
    for track in tracks:
        channels = int(track["channels"])
        raw = subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", "-i", str(args.video),
                                       "-t", "15", "-map", f"0:{track['index']}", "-vn", "-ar", "16000",
                                       "-c:a", "pcm_f32le", "-f", "f32le", "pipe:1"])
        for seconds, audio in audio_windows(io.BytesIO(raw), channels):
            compare(f"track_{track['index']}@{seconds:.1f}", audio)
    assert any(row["tensorflow_laughter"] >= .12 for row in rows[2:]), "Include a real laughter-positive window"
    report = dict(windows=len(rows), real_audio_tracks=len(tracks),
                  max_score_error=max(row["max_score_error"] for row in rows),
                  positive_windows=sum(row["tensorflow_laughter"] >= .12 for row in rows),
                  median_rust_ms=statistics.median(row["rust_ms"] for row in rows),
                  p95_rust_ms=sorted(row["rust_ms"] for row in rows)[int(.95 * (len(rows) - 1))],
                  binary_bytes=(Path(__file__).parent / "bin/autorecord-yamnet.exe").stat().st_size,
                  model_bytes=sum(path.stat().st_size for path in (Path(__file__).parent / "models").iterdir()),
                  checks=rows)
    report["payload_bytes"] = report["model_bytes"] + sum(path.stat().st_size for path in (Path(__file__).parent / "bin").iterdir())
    (Path(__file__).parent / "verification.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(json.dumps({key: value for key, value in report.items() if key != "checks"}, indent=2))
finally:
    worker.close()
