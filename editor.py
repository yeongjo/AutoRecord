"""Local, non-destructive laughter clip editor (no third-party web dependencies)."""
import argparse
import json
import math
import mimetypes
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import threading
import uuid
import webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from detector import Gate
from media_tools import media_tool


def select_bookmarks(samples, threshold, hits=1, cooldown=10):
    if type(threshold) not in (int, float) or not 0 < threshold <= 1:
        raise ValueError("웃음 기준값은 0 초과 1 이하여야 합니다.")
    gates, previous, marks = {}, {}, []
    last_mark = -math.inf
    for sample in sorted(samples, key=lambda sample: sample["seconds"]):
        source, seconds = sample["source"], sample["seconds"]
        gate = gates.setdefault(source, Gate(threshold, 2 * hits - 1, cooldown))
        if seconds - previous.get(source, -math.inf) > .75:
            gate.hits = 0
        previous[source] = seconds
        if gate.update(sample["laughter_score"], seconds) and seconds - last_mark >= cooldown:
            marks.append(sample)
            last_mark = seconds
    return marks


def select_laughter_windows(samples, threshold, hits=1):
    if type(threshold) not in (int, float) or not 0 < threshold <= 1:
        raise ValueError("웃음 기준값은 0 초과 1 이하여야 합니다.")
    pending, previous, confirmed, selected = {}, {}, set(), []
    required = 2 * hits - 1
    for sample in sorted(samples, key=lambda sample: sample["seconds"]):
        source, seconds, score = sample["source"], sample["seconds"], sample["laughter_score"]
        qualifies = math.isfinite(score) and score >= threshold
        if seconds - previous.get(source, -math.inf) > .75 or not qualifies:
            pending[source] = []
            confirmed.discard(source)
        previous[source] = seconds
        if not qualifies:
            continue
        if source in confirmed:
            selected.append(sample)
        else:
            pending[source].append(sample)
            if len(pending[source]) >= required:
                # Once persistence is confirmed, retain the beginning and every following window.
                selected.extend(pending[source])
                pending[source] = []
                confirmed.add(source)
    return sorted(selected, key=lambda sample: sample["seconds"])


def make_clips(bookmarks, duration, before=8, after=3):
    if any(type(value) not in (int, float) or not 0 <= value <= 60 for value in (before, after)):
        raise ValueError("앞뒤 여유 시간은 각각 0~60초여야 합니다.")
    intervals = []
    for mark in bookmarks:
        manual = mark.get("source") == "manual"
        start = max(0, mark["seconds"] - before)
        end = min(duration, mark["seconds"] + after + (0 if manual else 1))
        if end > start:
            intervals.append((start, end, mark))
    clips = []
    for start, end, mark in sorted(intervals, key=lambda interval: interval[0]):
        if clips and start <= clips[-1]["end"]:
            clips[-1]["end"] = max(clips[-1]["end"], end)
            clips[-1]["bookmarks"].append(mark)
        else:
            clips.append(dict(start=start, end=end, selected=True, bookmarks=[mark]))
    for clip in clips:
        scores = [m["laughter_score"] for m in clip["bookmarks"] if m.get("laughter_score") is not None]
        clip["suitability_score"] = round(max(scores) * 100, 1) if scores else None
    timeline = []
    cursor = 0
    for clip in clips:
        if cursor < clip["start"]:
            timeline.append(dict(start=cursor, end=clip["start"], selected=False, bookmarks=[], suitability_score=0))
        timeline.append(clip)
        cursor = clip["end"]
    if cursor < duration:
        timeline.append(dict(start=cursor, end=duration, selected=False, bookmarks=[], suitability_score=0))
    return timeline


def validate_clips(clips, duration):
    if not isinstance(clips, list) or len(clips) > 10000:
        raise ValueError("Invalid clips")
    previous_end = 0
    for clip in clips:
        start, end = clip["start"], clip["end"]
        if (type(start) not in (int, float) or type(end) not in (int, float)
                or not math.isfinite(start) or not math.isfinite(end)
                or not 0 <= start < end <= duration or start < previous_end
                or type(clip["selected"]) is not bool):
            raise ValueError("Clips must be ordered, non-overlapping and inside the recording")
        previous_end = end
    return clips


def save_project(path, project):
    temporary = path.with_suffix(".json.tmp")
    temporary.write_text(json.dumps(project, ensure_ascii=False, indent=2, allow_nan=False), encoding="utf-8")
    temporary.replace(path)


def run_ffmpeg(arguments):
    result = subprocess.run([media_tool("ffmpeg"), "-hide_banner", "-loglevel", "error", "-nostdin", *arguments],
                            capture_output=True, text=True, encoding="utf-8", errors="replace",
                            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    if result.returncode:
        raise RuntimeError(result.stderr[-3000:] or "FFmpeg failed")


def export_video(project, project_path):
    clips = [c for c in validate_clips(project["clips"], project["duration"]) if c["selected"]]
    if not clips:
        raise ValueError("No selected clips. Original recording is preserved.")
    output = project_path.with_name(project_path.stem + "-edited-" + uuid.uuid4().hex[:8] + ".mp4")
    with tempfile.TemporaryDirectory(dir=project_path.parent) as temporary:
        folder = Path(temporary)
        for index, clip in enumerate(clips):
            run_ffmpeg(["-n", "-ss", str(clip["start"]), "-i", project["video"],
                        "-t", str(clip["end"] - clip["start"]), "-map", "0:v:0", "-map", "0:a?",
                        "-c:v", "libx264", "-threads", "2", "-preset", "fast", "-crf", "20", "-c:a", "aac",
                        "-avoid_negative_ts", "make_zero", str(folder / f"{index}.mp4")])
        (folder / "clips.txt").write_text("".join(f"file '{i}.mp4'\n" for i in range(len(clips))), encoding="utf-8")
        assembled = folder / "edited.mp4"
        run_ffmpeg(["-n", "-f", "concat", "-safe", "1", "-i", str(folder / "clips.txt"),
                    "-map", "0", "-c", "copy", "-movflags", "+faststart", str(assembled)])
        shutil.move(str(assembled), str(output))
    return str(output)


class Editor:
    def __init__(self, path=None):
        self.path = Path(path).resolve() if path is not None else None
        self.project = json.loads(self.path.read_text(encoding="utf-8")) if self.path else None
        if self.project is not None:
            validate_clips(self.project["clips"], self.project["duration"])
        self.token = secrets.token_urlsafe(24)
        self.lock = threading.Lock()
        self.state = dict(busy=False, message="", output=self.project.get("last_output") if self.project else None, preview_ready=False)
        if self.path and not self.state["output"]:
            outputs = [path for path in self.path.parent.glob("*.mp4") if path.name.startswith(self.path.stem + "-edited-")]
            if outputs:
                self.state["output"] = str(max(outputs, key=lambda path: path.stat().st_mtime))
        self.deleted = False
        self.preview = Path(self.project["video"]) if self.project is not None else None

    def render(self, export=True):
        with self.lock:
            if self.deleted:
                raise ValueError("삭제된 프로젝트입니다.")
            if self.state["busy"]:
                return
            self.state.update(busy=True, message="자동 편집 영상을 저장하는 중…")
            snapshot = json.loads(json.dumps({key: self.project[key] for key in ("video", "duration", "clips")}))
        def work():
            try:
                if self.preview.suffix.lower() not in (".mp4", ".webm"):
                    # shortcut: encode the whole MKV preview; use an on-demand proxy for long recordings.
                    preview = self.path.with_suffix(".preview.mp4")
                    if not preview.exists():
                        temporary = preview.with_suffix(".tmp.mp4")
                        try:
                            run_ffmpeg(["-y", "-i", snapshot["video"], "-map", "0:v:0", "-map", "0:a:0?",
                                        "-c:v", "libx264", "-threads", "2", "-preset", "ultrafast", "-crf", "25",
                                        "-c:a", "aac", "-movflags", "+faststart", str(temporary)])
                            temporary.replace(preview)
                        finally:
                            temporary.unlink(missing_ok=True)
                    self.preview = preview
                self.state["preview_ready"] = True
                if export and any(clip["selected"] for clip in snapshot["clips"]):
                    output = export_video(snapshot, self.path)
                    with self.lock:
                        self.project["last_output"] = output
                        save_project(self.path, self.project)
                        self.state.update(output=output, message="편집 영상 저장 완료: " + output)
                elif export:
                    self.state["message"] = "선택된 구간이 없습니다. 웃음 기준값을 낮추거나 구간을 직접 선택하세요. 원본은 보존되어 있습니다."
                else:
                    self.state["message"] = "프로젝트를 불러왔습니다."
            except Exception as exc:
                self.state["message"] = str(exc)
                print(f"Editor: {exc}", flush=True)
            finally:
                self.state["busy"] = False
        threading.Thread(target=work, daemon=True).start()

    def start(self, open_browser=True, auto_export=True):
        editor = self
        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def reply(self, code, data, kind="application/json"):
                payload = data if isinstance(data, bytes) else json.dumps(data, ensure_ascii=False).encode("utf-8")
                self.send_response(code)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(payload)))
                self.send_header("Cache-Control", "no-store")
                self.send_header("X-Content-Type-Options", "nosniff")
                self.end_headers()
                self.wfile.write(payload)

            def route(self):
                prefix = "/" + editor.token
                if not self.path.startswith(prefix + "/"):
                    return None
                return self.path[len(prefix):]

            def do_GET(self):
                route = self.route()
                if route == "/":
                    page = "library.html" if editor.project is None else "editor.html"
                    self.reply(200, Path(__file__).with_name(page).read_bytes(), "text/html; charset=utf-8")
                elif route == "/recordings" and editor.project is None:
                    self.reply(200, editor.recordings())
                elif route == "/analysis" and editor.project is None:
                    with editor.lock:
                        self.reply(200, dict(editor.analysis))
                elif route == "/project" and editor.project is not None:
                    with editor.lock:
                        # Scores stay on the server; polling must not resend hours of samples.
                        project = {key: value for key, value in editor.project.items() if key != "samples"}
                        self.reply(200, dict(project=project, **editor.state))
                elif route == "/video" and editor.project is not None:
                    try:
                        with editor.preview.open("rb") as video:
                            size = editor.preview.stat().st_size
                            start, end = 0, size - 1
                            requested = self.headers.get("Range")
                            if requested:
                                import re
                                match = re.fullmatch(r"bytes=(\d+)-(\d*)", requested)
                                if not match:
                                    self.reply(416, {"error": "Invalid range"})
                                    return
                                start = int(match[1])
                                end = min(int(match[2]), end) if match[2] else end
                                if start > end:
                                    self.reply(416, {"error": "Range outside video"})
                                    return
                            self.send_response(206 if requested else 200)
                            self.send_header("Content-Type", mimetypes.guess_type(str(editor.preview))[0] or "video/mp4")
                            self.send_header("Accept-Ranges", "bytes")
                            # Only the desktop frontend may read video pixels for its thumbnails.
                            origin = self.headers.get("Origin")
                            self.send_header("Vary", "Origin")
                            if origin in ("http://127.0.0.1:1420", "http://localhost:1420",
                                          "http://tauri.localhost", "https://tauri.localhost", "tauri://localhost"):
                                self.send_header("Access-Control-Allow-Origin", origin)
                            self.send_header("Content-Length", str(end - start + 1))
                            if requested:
                                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
                            self.end_headers()
                            video.seek(start)
                            remaining = end - start + 1
                            while remaining:
                                block = video.read(min(1024 * 1024, remaining))
                                if not block:
                                    break
                                self.wfile.write(block)
                                remaining -= len(block)
                    except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                        pass
                    except OSError as exc:
                        self.reply(404, {"error": str(exc)})
                else:
                    self.reply(404, {"error": "Not found"})

            def do_POST(self):
                allowed = ("/open", "/details", "/delete", "/pick", "/analyze") if editor.project is None else ("/save", "/export", "/reselect", "/folder", "/bookmark")
                if self.route() not in allowed:
                    self.reply(404, {"error": "Not found"})
                    return
                if self.headers.get("Origin") not in (None, f"http://127.0.0.1:{self.server.server_port}"):
                    self.reply(403, {"error": "Invalid origin"})
                    return
                try:
                    length = int(self.headers.get("Content-Length", "0"))
                    if not 0 < length <= 2_000_000:
                        raise ValueError("Invalid request size")
                    data = json.loads(self.rfile.read(length))
                    if editor.project is None:
                        self.reply(200, editor.action(self.route(), data))
                        return
                    if self.route() == "/folder":
                        output = editor.state["output"]
                        if not output or not Path(output).is_file() or Path(output).resolve().parent != editor.path.parent:
                            raise ValueError("저장된 편집 영상을 찾을 수 없습니다. 먼저 편집 영상을 저장하세요.")
                        os.startfile(str(Path(output).resolve().parent))
                        self.reply(200, {"ok": True})
                        return
                    if self.route() == "/bookmark":
                        with editor.lock:
                            if editor.deleted:
                                raise ValueError("Project was deleted")
                            seconds = data["seconds"]
                            duration = editor.project["duration"]
                            if type(seconds) not in (int, float) or not math.isfinite(seconds) or not 0 <= seconds <= duration:
                                raise ValueError("Invalid bookmark time")
                            clips = validate_clips(data["clips"], duration)
                            mark = dict(seconds=seconds, source="manual", laughter_score=None)
                            window = [c for c in make_clips([mark], duration, data["before"], data["after"]) if c["selected"]]
                            if not window:
                                raise ValueError("Bookmark padding must include a non-empty interval")
                            start, end = window[0]["start"], window[0]["end"]
                            # Preserve existing edits, including excluded intervals and gaps.
                            updated = []
                            for clip in clips:
                                if clip["start"] < start:
                                    updated.append(dict(clip, end=min(clip["end"], start)))
                                if clip["end"] > end:
                                    updated.append(dict(clip, start=max(clip["start"], end)))
                            overlapping = [c for c in clips if c["start"] < end and c["end"] > start]
                            marks = [m for c in overlapping for m in c.get("bookmarks", []) if start <= m["seconds"] <= end]
                            updated.append(dict(window[0], bookmarks=marks + [mark]))
                            updated.sort(key=lambda c: c["start"])
                            project = dict(editor.project, clips=validate_clips(updated, duration),
                                           bookmarks=editor.project.get("bookmarks", []) + [mark])
                            save_project(editor.path, project)
                            editor.project = project
                            self.reply(200, dict(project={k: v for k, v in project.items() if k != "samples"}, seconds=seconds))
                        return
                    if self.route() == "/reselect":
                        with editor.lock:
                            if editor.deleted:
                                raise ValueError("삭제된 프로젝트입니다.")
                            if "samples" not in editor.project:
                                raise ValueError("이전 프로젝트에는 전체 점수가 없습니다. 기준을 바꾸려면 원본 재분석이 필요합니다.")
                            detection = dict(editor.project["detection"], threshold=data["threshold"])
                            marks = select_bookmarks(editor.project["samples"], **detection)
                            manual = [mark for mark in editor.project["bookmarks"] if mark.get("source") == "manual"]
                            windows = select_laughter_windows(editor.project["samples"], detection["threshold"], detection["hits"])
                            padding = editor.project.get("padding", dict(before=8, after=3))
                            padding = {key: data.get(key, padding.get(key, fallback)) for key, fallback in
                                       (("before", 8), ("after", 3))}
                            project = dict(editor.project, detection=detection, bookmarks=marks + manual, padding=padding,
                                           clips=make_clips(windows + manual, editor.project["duration"], **padding))
                            save_project(editor.path, project)
                            editor.project = project
                            selected = sum(clip["selected"] for clip in project["clips"])
                            editor.state["message"] = ""
                        self.reply(200, {"ok": True})
                        return
                    clips = validate_clips(data["clips"], editor.project["duration"])
                    with editor.lock:
                        if editor.deleted:
                            raise ValueError("삭제된 프로젝트입니다.")
                        project = dict(editor.project, clips=clips)
                        save_project(editor.path, project)
                        editor.project = project
                    if self.route() == "/export":
                        editor.render()
                    self.reply(200, {"ok": True})
                except (ValueError, KeyError, TypeError, OSError) as exc:
                    self.reply(400, {"error": str(exc)})

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.state["preview_ready"] = self.preview is not None and self.preview.suffix.lower() in (".mp4", ".webm")
        self.url = f"http://127.0.0.1:{self.server.server_port}/{self.token}/"
        if open_browser:
            webbrowser.open(self.url)
        if self.project is not None and (auto_export or not self.state["preview_ready"]):
            self.render(export=auto_export)
        return self.url


class Library(Editor):
    def __init__(self, directory):
        super().__init__()
        self.directory = Path(directory).resolve()
        self.directory.mkdir(exist_ok=True)
        self.editors = {}
        self.model_data = None
        self.closed = False
        self.analysis = dict(busy=False, progress=0, message="", url=None)

    def recordings(self):
        # List filenames only, without loading every recording's full score history.
        return [dict(id=path.name, name=path.stem) for path in sorted(self.directory.glob("*.json"), reverse=True)
                if path.is_file() and not path.is_symlink()]

    def action(self, route, data):
        if route == "/pick":
            from file_analysis import choose_video
            return dict(path=choose_video())
        if route == "/analyze":
            from file_analysis import analyze_video
            if not isinstance(data.get("video"), str) or not data["video"].strip():
                raise ValueError("분석할 영상 경로를 입력하세요.")
            video = Path(data["video"]).resolve()
            if not video.is_file() or video.suffix.lower() not in (".mp4", ".mkv", ".webm", ".mov", ".flv", ".ts", ".avi", ".m4v"):
                raise ValueError("분석할 영상 파일의 전체 경로를 확인하세요.")
            with self.lock:
                if self.analysis["busy"]:
                    raise ValueError("이미 분석 중입니다. 완료 후 다른 영상을 선택하세요.")
                self.analysis.update(busy=True, progress=0, message="분석을 시작합니다…", url=None)
            def progress(value, message):
                with self.lock:
                    if self.closed:
                        raise RuntimeError("분석을 종료했습니다. 원본은 보존됩니다.")
                    self.analysis.update(progress=value, message=message)
            def work():
                try:
                    editor = analyze_video(video, self.directory, progress, self.model_data,
                                           manual_bookmarks=data.get("manual_bookmarks"))
                    editor.state["library_url"] = self.url
                    with self.lock:
                        if self.closed:
                            editor.server.shutdown()
                            editor.server.server_close()
                            return
                        self.editors[editor.path.name] = editor
                        self.analysis.update(progress=100, message="분석 완료. 편집기에서 확인하세요.", url=editor.url)
                except Exception as exc:
                    with self.lock:
                        self.analysis["message"] = str(exc)
                finally:
                    with self.lock:
                        self.analysis["busy"] = False
            threading.Thread(target=work, daemon=True).start()
            return dict(ok=True)
        name = data["id"]
        if not isinstance(name, str) or Path(name).name != name:
            raise ValueError("Invalid project name")
        path = (self.directory / name).resolve()
        if path.parent != self.directory or path.suffix != ".json" or not path.is_file():
            raise ValueError("프로젝트를 찾을 수 없습니다. 목록을 새로고침하세요.")
        with self.lock:
            if route == "/open":
                editor = self.editors.get(name)
                if editor is None:
                    editor = Editor(path)
                    if not Path(editor.project["video"]).is_file():
                        raise ValueError("원본 영상이 이동되거나 삭제되었습니다: " + editor.project["video"])
                    editor.state["library_url"] = self.url
                    editor.start(open_browser=False, auto_export=False)
                    self.editors[name] = editor
                return dict(url=editor.url)
            if route == "/details":
                project = json.loads(path.read_text(encoding="utf-8"))
                return dict(video=project["video"], exists=Path(project["video"]).is_file())
            if route != "/delete" or data.get("confirm") is not True:
                raise ValueError("삭제 확인이 필요합니다.")
            original = data.get("original", False)
            if type(original) is not bool:
                raise ValueError("Invalid delete option")
            video = None
            if original:
                project = json.loads(path.read_text(encoding="utf-8"))
                video = Path(project["video"]).resolve()
                if (data.get("video_confirmation") != str(video)
                        or video.suffix.lower() not in (".mp4", ".mkv", ".webm", ".mov", ".flv", ".ts", ".avi")
                        or video == path or video.is_dir()):
                    raise ValueError("원본 영상 경로를 확인해 주세요.")
            editor = self.editors.get(name)
            if editor is not None:
                with editor.lock:
                    if editor.state["busy"]:
                        raise ValueError("영상 변환·저장 중에는 삭제할 수 없습니다. 완료 후 다시 시도하세요.")
                    editor.deleted = True
                editor.server.shutdown()
                editor.server.server_close()
                del self.editors[name]
            # Keep the project until its related files are removed, so failed deletions can be retried.
            if video is not None:
                video.unlink(missing_ok=True)
            for target in (path.with_suffix(".csv"), path.with_suffix(".preview.mp4")):
                if target.resolve().parent != self.directory:
                    raise ValueError("프로젝트 폴더 밖의 파일은 삭제할 수 없습니다.")
                target.unlink(missing_ok=True)
            path.unlink()
            return dict(ok=True)

    def close(self):
        with self.lock:
            self.closed = True
            editors = list(self.editors.values())
        self.server.shutdown()
        self.server.server_close()
        for editor in editors:
            editor.server.shutdown()
            editor.server.server_close()


def open_recording(csv_path, video, duration, bookmarks, *, samples=None, detection=None, open_browser=True, auto_export=True):
    try:
        probe = media_tool("ffprobe")
    except RuntimeError:
        probe = None
    if probe:
        result = subprocess.run([probe, "-v", "error", "-show_entries", "format=duration",
                                 "-of", "default=noprint_wrappers=1:nokey=1", str(video)],
                                capture_output=True, text=True, timeout=15,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        if result.returncode == 0:
            try:
                measured = float(result.stdout.strip())
                if math.isfinite(measured) and measured > 0:
                    duration = measured
            except ValueError:
                pass
    path = Path(csv_path).with_suffix(".json")
    project = dict(version=1, video=str(Path(video).resolve()), duration=duration,
                   score_basis="laughter-family maximum; heuristic, not calibrated preference",
                   bookmarks=bookmarks, padding=dict(before=8, after=3), clips=make_clips(bookmarks, duration))
    if samples is not None:
        detection = detection or dict(threshold=.12, hits=1, cooldown=10)
        windows = select_laughter_windows(samples, detection["threshold"], detection["hits"])
        manual = [mark for mark in bookmarks if mark.get("source") == "manual"]
        project.update(samples=samples, detection=detection, clips=make_clips(windows + manual, duration),
                       sample_count=len(samples), max_laughter_score=max((s["laughter_score"] for s in samples), default=0))
    save_project(path, project)
    editor = Editor(path)
    print("Editor: " + editor.start(open_browser=open_browser, auto_export=auto_export), flush=True)
    return editor


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path, nargs="?")
    args = parser.parse_args()
    editor = Editor(args.project) if args.project else Library(Path(__file__).parent / "bookmarks")
    print(editor.start(auto_export=False), flush=True)
    try:
        threading.Event().wait()
    except KeyboardInterrupt:
        if isinstance(editor, Library):
            editor.close()
        else:
            editor.server.shutdown()
