"""Run YAMNet in the Rust worker without importing TensorFlow."""
import json
from pathlib import Path
import queue
import subprocess
import threading
import weakref


def _stop(process):
    if process.poll() is None:
        process.kill()
    process.wait()
    process.stdin.close()
    process.stdout.close()


def _read_output(stream, responses):
    try:
        for line in stream:
            responses.put(json.loads(line))
    except (OSError, ValueError) as exc:
        responses.put(dict(error=str(exc)))
    finally:
        responses.put(dict(error="Rust 웃음 감지 프로그램이 종료됐습니다."))


class NativeYamnet:
    def __init__(self, directory):
        directory = Path(directory)
        self.process = subprocess.Popen(
            [str(directory / "bin" / "autorecord-yamnet.exe"), str(directory / "models")],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        self._cleanup = weakref.finalize(self, _stop, self.process)
        self.responses = queue.Queue()
        self.lock = threading.Lock()
        threading.Thread(target=_read_output, args=(self.process.stdout, self.responses), daemon=True).start()
        try:
            if self._response(60).get("ready") is not True:
                raise RuntimeError("Rust 웃음 모델 준비 응답이 올바르지 않습니다.")
        except Exception:
            self.close()
            raise

    def _response(self, timeout):
        try:
            response = self.responses.get(timeout=timeout)
        except queue.Empty:
            raise RuntimeError("Rust 웃음 감지 응답 시간이 초과됐습니다.") from None
        if "error" in response:
            raise RuntimeError(response["error"])
        return response

    def __call__(self, audio):
        import numpy as np

        audio = np.asarray(audio, dtype="<f4")
        if audio.shape != (16000,) or not np.isfinite(audio).all():
            raise ValueError("웃음 감지 입력은 유효한 16 kHz 모노 1초 오디오여야 합니다.")
        with self.lock:
            try:
                self.process.stdin.write(audio.tobytes())
                self.process.stdin.flush()
                result = self._response(15)
                scores = np.asarray(result["scores"], dtype=np.float32)
                if scores.shape != (2, 521) or not np.isfinite(scores).all() or np.any((scores < 0) | (scores > 1)):
                    raise ValueError("Rust 웃음 모델의 점수가 올바르지 않습니다.")
                return scores, None, None
            except Exception:
                self.close()
                raise

    def close(self):
        self._cleanup()
