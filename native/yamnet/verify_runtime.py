"""Run real file analysis/export with site-packages disabled and NumPy alone."""
import argparse
import importlib.util
import json
from pathlib import Path
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / ".setup-temp" / "native-runtime"))
assert importlib.util.find_spec("tensorflow") is None, "Run this check with python -S"
assert importlib.util.find_spec("tensorflow_hub") is None
from file_analysis import analyze_video

parser = argparse.ArgumentParser()
parser.add_argument("--video", type=Path, required=True)
args = parser.parse_args()
directory = ROOT / ".setup-temp" / "native-runtime-projects"
directory.mkdir(exist_ok=True)
editor = analyze_video(args.video, directory, lambda *_: None)
try:
    deadline = time.monotonic() + 60
    while editor.state["busy"] and time.monotonic() < deadline:
        time.sleep(.1)
    assert not editor.state["busy"], "Export timed out"
    assert editor.state["output"], editor.state["message"]
    assert Path(editor.state["output"]).is_file()
    project = json.loads(editor.path.read_text(encoding="utf-8"))
    assert project["sample_count"] > 0 and project["bookmarks"]
    assert "tensorflow" not in sys.modules
    print(json.dumps(dict(tensorflow_available=False, sample_count=project["sample_count"],
                          bookmarks=len(project["bookmarks"]), exported=True)))
finally:
    editor.server.shutdown()
    editor.server.server_close()
