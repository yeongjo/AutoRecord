"""Explicit hardware check: record 2 s, bookmark, analyze and open project data."""
import json
from pathlib import Path
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from desktop_backend import dispatch
from editor import Library
from recording import Recorder

folder = ROOT / ".setup-temp" / "desktop-integrated"
folder.mkdir(parents=True, exist_ok=True)
library = Library(folder)
library.start(open_browser=False, auto_export=False)
recorder = Recorder(folder)
try:
    recorder.start(recorder.monitors()[0]["index"], True)
    time.sleep(1)
    recorder.bookmark()
    time.sleep(1)
    dispatch(library, recorder, "record_stop", {})
    deadline = time.monotonic() + 60
    state = {}
    while time.monotonic() < deadline:
        state = dispatch(library, recorder, "analysis", {})
        if state["id"] and not state["busy"]:
            project = dispatch(library, recorder, "project", dict(id=state["id"]))
            if not project["busy"]:
                break
        time.sleep(.2)
    assert state.get("id"), (state, recorder.snapshot())
    assert project["preview_ready"] and not project["busy"], project["message"]
    assert any(mark["source"] == "manual" for mark in project["project"]["bookmarks"])
    assert project["project"]["sample_count"] > 0
    sources = {row["source"] for row in library.editors[state["id"]].project["samples"]}
    assert sources == {"audio_1", "audio_2"}, sources
    assert project["output"] and Path(project["output"]).is_file()
    report = dict(project=state["id"], samples=project["project"]["sample_count"],
                  manual_bookmark=True, preview_ready=True, exported=True)
    (Path(__file__).parent / "verification.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(json.dumps(report))
finally:
    if recorder.status["recording"]:
        recorder.stop()
    library.close()
