"""Analyze existing local recordings, streaming audio instead of loading a whole file."""
import csv
from datetime import datetime
import json
import math
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from detector import laughter_score, load_yamnet, timecode
from media_tools import media_tool


def choose_video():
    script = (
        "import tkinter as tk; from tkinter import filedialog; "
        "root=tk.Tk(); root.withdraw(); root.attributes('-topmost',True); "
        "path=filedialog.askopenfilename(parent=root,title='웃음 분석할 녹화파일 선택',"
        "filetypes=[('영상','*.mp4 *.mkv *.webm *.mov *.flv *.ts *.avi *.m4v'),('모든 파일','*.*')]); "
        "print(path); root.destroy()"
    )
    result = subprocess.run([sys.executable, "-X", "utf8", "-c", script], capture_output=True,
                            text=True, encoding="utf-8", creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    if result.returncode:
        raise OSError("파일 선택창을 열지 못했습니다. 영상의 전체 경로를 직접 입력하세요.")
    return result.stdout.strip()


def audio_windows(stream, channels):
    import numpy as np

    def read_frames(frames):
        size = frames * channels * 4
        raw = bytearray()
        while len(raw) < size:
            block = stream.read(size - len(raw))
            if not block:
                break
            raw.extend(block)
        if len(raw) % (channels * 4):
            raise ValueError("Decoded audio ended inside a sample")
        audio = np.frombuffer(raw, dtype="<f4").reshape(-1, channels).mean(axis=1)
        if not np.isfinite(audio).all():
            raise ValueError("Decoded audio contains invalid samples")
        return audio

    audio = read_frames(16000)
    if not len(audio):
        return
    size = len(audio)
    window = np.pad(audio, (0, 16000 - size)).astype(np.float32)
    seconds = 0
    yield seconds, window
    if size < 16000:
        return
    while True:
        audio = read_frames(8000)
        if not len(audio):
            return
        size = len(audio)
        window = np.concatenate((window[8000:], np.pad(audio, (0, 8000 - size)))).astype(np.float32)
        seconds += .5
        yield seconds, window
        if size < 8000:
            return


def analyze_video(video, directory, progress, model_data=None, *, manual_bookmarks=None):
    import numpy as np
    from editor import open_recording, select_bookmarks

    video = Path(video).resolve()
    if not video.is_file() or video.suffix.lower() not in (".mp4", ".mkv", ".webm", ".mov", ".flv", ".ts", ".avi", ".m4v"):
        raise ValueError("분석할 영상 파일의 전체 경로를 확인하세요.")
    ffmpeg, ffprobe = media_tool("ffmpeg"), media_tool("ffprobe")
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    probe = subprocess.run([ffprobe, "-v", "error", "-show_format", "-show_streams", "-of", "json", str(video)],
                           capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=30, creationflags=flags)
    if probe.returncode:
        raise ValueError("영상 정보를 읽지 못했습니다: " + probe.stderr[-1000:])
    info = json.loads(probe.stdout)
    tracks = [track for track in info["streams"] if track["codec_type"] == "audio"
              and "AutoRecord Preview Mix" not in (track.get("tags", {}).get("title"), track.get("tags", {}).get("handler_name"))]
    duration = float(info["format"]["duration"])
    if not any(track["codec_type"] == "video" for track in info["streams"]) or not tracks:
        raise ValueError("영상과 오디오 트랙이 모두 있는 파일이 필요합니다.")
    if not math.isfinite(duration) or duration <= 0:
        raise ValueError("영상 길이가 올바르지 않습니다.")
    manual_bookmarks = [] if manual_bookmarks is None else manual_bookmarks
    if not isinstance(manual_bookmarks, list) or any(type(at) not in (int, float) or not math.isfinite(at) or not 0 <= at <= duration for at in manual_bookmarks):
        raise ValueError("수동 북마크 시간이 올바르지 않습니다.")
    progress(0, "웃음 분석 모델을 준비하는 중…")
    model, names, indices = model_data if model_data is not None else load_yamnet()
    samples = []
    for number, track in enumerate(tracks):
        channels = int(track["channels"])
        if not 1 <= channels <= 64:
            raise ValueError("Unsupported audio channel count")
        # Preserve track offsets on the recording timeline, with silence before delayed audio.
        command = [ffmpeg, "-v", "error", "-nostdin", "-copyts", "-start_at_zero", "-i", str(video),
                   "-map", f"0:{track['index']}", "-vn", "-af", "aresample=16000:async=1:first_pts=0",
                   "-ar", "16000", "-c:a", "pcm_f32le", "-f", "f32le", "pipe:1"]
        with tempfile.TemporaryFile(dir=directory) as errors:
            process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=errors, creationflags=flags)
            try:
                count = 0
                seconds = -1
                for seconds, audio in audio_windows(process.stdout, channels):
                    if seconds >= duration:
                        break
                    scores = np.asarray(model(audio)[0])
                    peaks = scores.max(axis=0)
                    if not np.isfinite(peaks).all():
                        raise ValueError("웃음 모델에서 올바르지 않은 점수가 반환되었습니다.")
                    score = laughter_score(scores, indices)
                    top = np.argsort(peaks)[-3:][::-1]
                    rms, peak = float(np.sqrt(np.mean(audio ** 2))), float(np.max(np.abs(audio)))
                    samples.append(dict(seconds=seconds, source=f"audio_{number + 1}", laughter_score=score,
                                        suitability_score=round(score * 100, 1),
                                        rms_dbfs=20 * math.log10(max(rms, 1e-6)),
                                        peak_dbfs=20 * math.log10(max(peak, 1e-6)),
                                        top_sounds=[dict(label=names[i], score=float(peaks[i])) for i in top]))
                    count += 1
                    progress(min(99, int(100 * (number + min(1, (seconds + 1) / duration)) / len(tracks))),
                             f"오디오 {number + 1}/{len(tracks)} · {seconds:.1f}/{duration:.1f}초 분석 중")
                if seconds >= duration:
                    process.stdout.close()
                    process.terminate()
                    process.wait()
                elif process.wait() or not count:
                    errors.seek(0)
                    raise ValueError("오디오 분석 실패: " + errors.read()[-1500:].decode("utf-8", errors="replace"))
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()
                process.stdout.close()
    samples.sort(key=lambda sample: sample["seconds"])
    detection = dict(threshold=.12, hits=1, cooldown=10)
    marks = select_bookmarks(samples, **detection)
    marks.extend(dict(seconds=at, source="manual", laughter_score=None) for at in manual_bookmarks)
    marks.sort(key=lambda mark: mark["seconds"])
    path = Path(directory) / (datetime.now().strftime("%Y%m%d-%H%M%S-%f") + "-import-" + video.stem[:40] + ".csv")
    with path.open("x", newline="", encoding="utf-8-sig") as output:
        writer = csv.writer(output)
        writer.writerow(["timecode", "seconds", "source", "laughter_score", "suitability_score", "rms_dbfs", "peak_dbfs", "top_sounds"])
        for mark in marks:
            writer.writerow([timecode(mark["seconds"]), mark["seconds"], mark["source"], mark["laughter_score"],
                             mark.get("suitability_score"), mark.get("rms_dbfs"), mark.get("peak_dbfs"), json.dumps(mark.get("top_sounds", []), ensure_ascii=False)])
    return open_recording(path, video, duration, marks, samples=samples, detection=detection,
                          open_browser=False, auto_export=True)
