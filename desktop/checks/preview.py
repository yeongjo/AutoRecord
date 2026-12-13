from pathlib import Path
import json
import sys
import time

root = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(root))
from editor import Editor, run_ffmpeg, save_project
from score_graph import score_series

folder = root / '.setup-temp/timeline-preview'
folder.mkdir(exist_ok=True)
video = folder / 'synthetic.mp4'
if not video.exists():
    run_ffmpeg(['-y', '-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=4:duration=12',
                '-c:v', 'libx264', '-pix_fmt', 'yuv420p', str(video)])
project = dict(video=str(video), duration=12, clips=[dict(start=0, end=3, selected=True),
    dict(start=3, end=7, selected=False), dict(start=7, end=12, selected=True)],
    bookmarks=[], sample_count=48, max_laughter_score=.85,
    samples=[dict(seconds=index/2, source=source, laughter_score=(.85 if index in (3, 4, 17, 18) else .02) * factor)
             for source, factor in [('audio_1', 1), ('audio_2', .65)] for index in range(24)],
    detection=dict(threshold=.12, hits=1, cooldown=10))
path = folder / 'project.json'
save_project(path, project)
editor = Editor(path)
editor.start(open_browser=False, auto_export=False)
state = dict(id=path.name, project={key:value for key,value in project.items() if key != 'samples'},
             video_url=editor.url+'video', **editor.state)
destination = root / 'desktop/.checks'
destination.mkdir(exist_ok=True)
(destination / 'state.json').write_text(json.dumps(dict(state=state, scores=score_series(project))), encoding='utf-8')
print('Ready for http://127.0.0.1:1420/checks/timeline.html', flush=True)
try:
    while True: time.sleep(1)
finally:
    editor.server.shutdown()
    editor.server.server_close()
