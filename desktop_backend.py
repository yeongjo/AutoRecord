"""Legacy Python reference bridge; the desktop app now launches native/backend."""
import argparse
import contextlib
import json
from pathlib import Path
import sys
import threading
from urllib.request import Request, urlopen
from urllib.error import HTTPError

from editor import Library
from recording import Recorder
from score_graph import score_series


def dispatch(library, recorder, route, data):
    if route == "recordings":
        return library.recordings()
    if route == "analysis":
        with library.lock:
            result = dict(library.analysis)
            result["id"] = next((name for name, editor in library.editors.items() if editor.url == result["url"]), None)
            return result
    if route == "recording":
        return recorder.snapshot()
    if route == "monitors":
        return recorder.monitors()
    if route == "can_close":
        capture = recorder.snapshot()
        with library.lock:
            result = not library.analysis["busy"] and not capture["recording"] and not capture["busy"]
            for editor in library.editors.values():
                with editor.lock:
                    result = result and not editor.state["busy"]
            return result
    if route == "record_start":
        if library.analysis["busy"]:
            raise ValueError("영상 분석이 끝난 뒤 녹화를 시작하세요.")
        return recorder.start(data.get("monitor"), data.get("microphone"))
    if route == "record_bookmark":
        return recorder.bookmark()
    if route == "record_stop":
        with recorder.lock:
            if not recorder.status["recording"] or recorder.status["busy"]:
                raise ValueError("진행 중인 녹화가 없거나 이미 저장 중입니다.")
            recorder.status["busy"] = True
        def finish():
            try:
                recording = recorder.stop()
                library.action("/analyze", recording)
            except Exception as exc:
                with recorder.lock:
                    if recorder.status["video"]:
                        recorder.status["message"] = f"녹화는 저장했지만 분석을 시작하지 못했습니다: {exc}. 영상: {recorder.status['video']}"
        threading.Thread(target=finish, daemon=True).start()
        return dict(ok=True)
    if route in ("open", "project", "project_action", "project_scores"):
        library.action("/open", dict(id=data.get("id")))
        editor = library.editors[data["id"]]
        if route == "project_scores":
            with editor.lock:
                return score_series(editor.project)
        if route != "project_action":
            with editor.lock:
                return dict(id=data["id"], project={key: value for key, value in editor.project.items() if key != "samples"},
                            video_url=editor.url + "video", **editor.state)
        action = data.get("action")
        if action not in ("save", "export", "reselect", "folder", "bookmark"):
            raise ValueError("Unsupported project action")
        request = Request(editor.url + action, json.dumps(data.get("payload", {})).encode("utf-8"),
                          headers={"Content-Type": "application/json"})
        try:
            with urlopen(request, timeout=30) as response:
                return json.load(response)
        except HTTPError as exc:
            raise ValueError(json.load(exc).get("error", "프로젝트 작업 실패")) from None
    if route in ("details", "pick", "analyze", "delete"):
        if route == "analyze" and (recorder.snapshot()["recording"] or recorder.snapshot()["busy"]):
            raise ValueError("녹화 저장이 끝난 뒤 영상을 분석하세요.")
        return library.action("/" + route, data)
    raise ValueError("Unsupported desktop request")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--directory", type=Path, required=True)
    args = parser.parse_args()
    args.directory.mkdir(parents=True, exist_ok=True)
    protocol = sys.stdout
    with contextlib.redirect_stdout(sys.stderr):
        library = Library(args.directory)
        library.start(open_browser=False, auto_export=False)
        recorder = Recorder(args.directory)
        try:
            for line in sys.stdin:
                try:
                    request = json.loads(line)
                    route = request["route"]
                    data = request.get("data", {})
                    result = dispatch(library, recorder, route, data)
                    response = dict(result=result)
                except Exception as exc:
                    response = dict(error=str(exc))
                protocol.write(json.dumps(response, ensure_ascii=False) + "\n")
                protocol.flush()
        finally:
            library.close()


if __name__ == "__main__":
    main()
