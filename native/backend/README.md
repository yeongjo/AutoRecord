# Rust application backend

`autorecord-backend.exe` replaces `desktop_backend.py` and the runtime roles of `editor.py`, `recording.py`, `file_analysis.py` and `score_graph.py`. React keeps its existing IPC API and project JSON format. The Tauri application launches only this Rust worker. YAMNet is linked directly from the existing Rust library, so the app also no longer needs a separate inference process.

The worker owns project validation and atomic saves, clip/bookmark selection, bounded graph data, token-protected video range streaming with restricted thumbnail CORS, Windows file selection, global F4 registration, recorder control/recovery, media previews, FFmpeg analysis/export and close protection. Source recordings are preserved during editing and export. Temporary capture files are removed only after the final video's tracks and duration are verified.

## Build

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File native\backend\build.ps1
```

`desktop/prepare-native.ps1` runs this build and the recorder build before Tauri development/build commands. Runtime arguments are `--root RESOURCE_ROOT --directory PROJECT_DIRECTORY`; paths are provided by Tauri rather than inferred from Python or PATH.

## Verification

```powershell
cd native/backend
cargo test --locked
cd ../..
.venv\Scripts\python.exe native\backend\verify.py --record
```

The Python script is a development comparison tool. It runs the Rust worker with Python removed from its PATH, compares 24 deterministic cases of clip selection/bookmarks/graphs with the old implementation, checks validation and protected media, and compares real video analysis scores. `--record` additionally records the current display, system audio and microphone briefly, adds a bookmark and verifies automatic analysis followed by explicit export. It asserts that analysis itself does not export a video and checks real-time audio encoding. It writes only generated test projects under `.setup-temp/`.

Latest measured results are in `verification.json`: 24 selection cases matched; 12 real decoded audio windows matched with maximum laughter-score difference 0; protected media and analysis/export passed; physical capture/bookmark/analysis/export passed. Seven Rust tests also cover atomic edit rejection, manual bookmark preservation, bounded score data, channel downmixing, range/origin checks and failed recording startup cleanup.

The existing Python implementations remain as references and model development tools. No Python interpreter, NumPy, TensorFlow, Tk or OBS client is part of the desktop runtime path.

Recording defaults to 60fps (30fps selectable) and the capture stage uses fragmented MP4. Audio is pre-encoded during recording with PCM retained until final output validation. `native/recorder/verify_recovery.py` explicitly tests graceful completion and forcibly terminated captures; see `recovery-verification.json`. On the short hardware check, finalization took about 0.42 seconds. This is not a long-session performance benchmark. The preview mix and post-recording laughter analysis still require processing.

Installer validation, long recordings, device loss during capture and hardware diversity still need further physical testing. FFmpeg currently remains a separately executed bundled tool; its official Essentials variant was measured and is not smaller than the current shared payload when both FFmpeg and FFprobe are included.
