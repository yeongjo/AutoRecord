"""Own the native screen recorder, preserve raw recovery files, and mux audio."""
from datetime import datetime
from contextlib import suppress
import json
import math
from pathlib import Path
import queue
import subprocess
import threading
import time

from editor import run_ffmpeg
from hotkey import F4Hotkey
from media_tools import media_tool


class Recorder:
    def __init__(self, directory):
        self.directory = Path(directory)
        self.binary = Path(__file__).parent / "native/recorder/bin/autorecord-recorder.exe"
        self.process = None
        self.lock = threading.Lock()
        self.status = dict(recording=False, busy=False, seconds=0, bookmarks=0, message="", video=None)
        self.marks = []
        self.hotkey = None

    def monitors(self):
        result = subprocess.run([str(self.binary), "--monitors"], capture_output=True, text=True,
                                encoding="utf-8", timeout=10, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        if result.returncode:
            raise RuntimeError(result.stderr[-2000:] or "화면 목록을 가져오지 못했습니다.")
        return json.loads(result.stdout)

    def snapshot(self):
        with self.lock:
            result = dict(self.status)
            if result["recording"]:
                result["seconds"] = time.monotonic() - self.started
                if self.process.poll() is not None:
                    result.update(interrupted=True, message="녹화가 중단됐습니다. 녹화 복구를 눌러 저장 가능한 파일을 확인하세요.")
            return result

    def bookmark(self):
        with self.lock:
            if not self.status["recording"] or self.status["busy"] or self.process.poll() is not None:
                return dict(ok=False)
            self.marks.append(time.monotonic() - self.started)
            self.status["bookmarks"] = len(self.marks)
            self.mark_path.write_text(json.dumps(self.marks), encoding="utf-8")
            return dict(ok=True, bookmarks=len(self.marks))

    def start(self, monitor, microphone):
        if type(monitor) is not int or monitor < 1 or type(microphone) is not bool:
            raise ValueError("녹화 화면과 마이크 설정을 확인하세요.")
        with self.lock:
            if self.status["recording"] or self.status["busy"]:
                raise ValueError("이미 녹화 또는 저장 중입니다.")
            self.status.update(busy=True, message="녹화를 준비하고 있습니다…", video=None)
        self.folder = self.directory / (datetime.now().strftime("%Y%m%d-%H%M%S-%f") + "-capture")
        self.mark_path = self.folder / "manual-bookmarks.json"
        self.marks = []
        self.error_log = None
        self.process = None
        try:
            self.folder.mkdir(parents=True)
            self.error_log = (self.folder / "recorder.log").open("wb")
            self.process = subprocess.Popen([str(self.binary), str(self.folder), str(monitor), "1" if microphone else "0"],
                                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.error_log,
                                            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            responses = queue.Queue()
            threading.Thread(target=lambda: responses.put(self.process.stdout.readline()), daemon=True).start()
            try:
                response = responses.get(timeout=35)
            except queue.Empty:
                raise RuntimeError("녹화 시작 시간이 초과됐습니다.") from None
            response = json.loads(response) if response else {}
            if response.get("ready") is not True:
                raise RuntimeError((self.folder / "recorder.log").read_text(encoding="utf-8", errors="replace")[-2000:] or "녹화를 시작하지 못했습니다.")
            self.started = time.monotonic() - float(response.get("elapsed", 0))
            self.hotkey = F4Hotkey(self.bookmark)
            message = "녹화 중 · F4로 순간을 표시하세요."
            try:
                self.hotkey.start()
            except OSError as exc:
                self.hotkey.close()
                self.hotkey = None
                message = f"녹화 중 · F4 등록 실패: {exc}. 앱의 북마크 버튼을 사용하세요."
            with self.lock:
                self.status.update(recording=True, busy=False, seconds=0, bookmarks=0, message=message)
        except Exception as exc:
            if self.process and self.process.poll() is None:
                self.process.kill()
                self.process.wait()
            if self.error_log:
                self.error_log.close()
            with self.lock:
                self.status.update(recording=False, busy=False, message=f"녹화 시작 실패: {exc}")
            raise
        return self.snapshot()

    def stop(self):
        with self.lock:
            if not self.status["recording"]:
                raise ValueError("진행 중인 녹화가 없습니다.")
            self.status.update(recording=False, busy=True, message="녹화를 저장하고 있습니다…")
        try:
            if self.hotkey:
                self.hotkey.close()
                self.hotkey = None
            if self.process.poll() is None:
                # The device can fail between poll() and sending the stop request.
                with suppress(OSError):
                    self.process.stdin.write(b"stop\n")
                    self.process.stdin.flush()
            try:
                self.process.wait(timeout=45)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
                raise RuntimeError("녹화 종료 시간이 초과됐습니다. 원시 파일은 녹화 폴더에 보존했습니다.") from None
            interrupted = bool(self.process.returncode)
            video = self.folder / "recording.mp4"
            args = ["-n", "-i", str(self.folder / "video.mp4")]
            sources = [self.folder / name for name in ("desktop.f32le", "microphone.f32le") if (self.folder / name).is_file()]
            if not sources:
                raise RuntimeError(f"녹음 파일이 없습니다. 원시 파일과 recorder.log를 보존했습니다: {self.folder}")
            for source in sources:
                args += ["-f", "f32le", "-ar", "48000", "-ac", "2", "-i", str(source)]
            if len(sources) == 2:
                args += ["-filter_complex", "[1:a][2:a]amix=inputs=2:duration=longest:normalize=0,alimiter=limit=0.98:level=false[mix]"]
            args += ["-map", "0:v:0"]
            if len(sources) == 2:
                args += ["-map", "[mix]", "-metadata:s:a:0", "handler_name=AutoRecord Preview Mix"]
            for index in range(len(sources)):
                args += ["-map", f"{index + 1}:a:0"]
            args += ["-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", "-shortest", str(video)]
            run_ffmpeg(args)
            probe = subprocess.run([media_tool("ffprobe"), "-v", "error", "-show_format", "-show_streams", "-of", "json", str(video)],
                                   capture_output=True, text=True, encoding="utf-8", timeout=15,
                                   creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            if probe.returncode:
                raise RuntimeError("저장한 녹화를 확인하지 못했습니다. 원시 녹화 파일은 보존했습니다.")
            info = json.loads(probe.stdout)
            duration = float(info["format"]["duration"])
            expected_audio = len(sources) + (1 if len(sources) == 2 else 0)
            if (not math.isfinite(duration) or duration <= 0
                    or not any(stream["codec_type"] == "video" for stream in info["streams"])
                    or len([stream for stream in info["streams"] if stream["codec_type"] == "audio"]) < expected_audio):
                raise RuntimeError("녹화의 오디오 또는 길이가 올바르지 않습니다. 원시 녹화 파일은 보존했습니다.")
            # Remove generated intermediates only after the complete recording is verified.
            for source in [self.folder / "video.mp4", *sources]:
                try:
                    source.unlink()
                except OSError:
                    pass
            with self.lock:
                self.status.update(video=str(video), message="중단되기 전까지의 녹화를 복구했습니다. 마지막 구간을 확인하세요." if interrupted else "녹화를 저장했습니다.")
            return dict(video=str(video), manual_bookmarks=[min(at, duration) for at in self.marks])
        except Exception as exc:
            with self.lock:
                self.status["message"] = f"녹화 저장 실패: {exc}. 원시 파일 위치: {self.folder}"
            raise
        finally:
            self.error_log.close()
            with suppress(OSError):
                self.process.stdin.close()
            with suppress(OSError):
                self.process.stdout.close()
            with self.lock:
                self.status["busy"] = False
