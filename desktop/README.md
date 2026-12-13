# AutoRecord desktop

Tauri 2 + React frontend, Rust application backend, native Windows recorder, and Rust YAMNet inference. The application does not invoke Python or TensorFlow.

## Run on Windows

Install Node.js, Rust and Visual Studio C++ build tools. Run `npm.cmd install` in this directory once, then run `start.cmd` from the repository root, or `npm.cmd run tauri dev` here. The Tauri preflight builds the Rust backend and recorder. Model assets and FFmpeg/FFprobe must be prepared beforehand; they are present on the current development machine.

Development projects stay in the repository's `bookmarks/` directory. Existing project JSON files remain compatible. Model conversion and reference checks still use development Python scripts; the running app does not.

## Recording and finalization

Recording defaults to 60fps, with a 30fps option. The native GPU encoder writes fragmented MP4 so completed fragments remain readable after interruption. This is the selected safe recording format; the recorder does not write MKV directly. Final clip exports use regular MP4. The capture engine's small source patch is documented in `../vendor/windows-capture/AUTORECORD_PATCH.md`.

Audio is compressed to AAC during recording while PCM remains available for recovery. Successful compressed tracks are copied during finalization; with a microphone, the preview mix is encoded once from PCM. If live audio encoding fails, finalization falls back to PCM. Generated intermediates are removed only after the output's video, audio tracks and duration pass validation.

Settings can select up to 16 Windows audio outputs. By default, the default playback and communications endpoints are recorded separately, with duplicates removed. This supports separate SteelSeries Game/Chat or Sonar endpoints; other Sonar routes can be selected explicitly. Microphone mono defaults on and centers its sound in both channels. Both full and replay recordings preserve individual output tracks and device names. The editor shows a waveform row per track, with independent on/off controls used for playback and exports. Exported clips mix only enabled tracks. Existing files already recorded as a single mix cannot be separated afterwards.

Full recording stops after saving and analyzing the source; edited clips export only from the editor. Settings contains microphone recording, microphone mono, laughter auto-save, and stop-time auto-export preferences. With stop-time auto-export on, replay joins collected intervals into one source; off saves each interval as a separate library project. Save preferences before starting a recording.

The toggle before the sidebar's “녹화 화면” title controls screen capture. Turning it off records sound only in either recording mode, saving system audio plus the optional microphone as AAC in M4A. Audio projects use waveform previews in the library and timeline, audio playback, and M4A clip exports. Waveforms decode in the background and keep at most 20,000 peaks per recording; long recordings can take time to prepare. Compatible H.264/AAC MKV imports use stream copy for their MP4 preview.

The keyword microphone test displays an input volume meter updated independently of transcription, plus recognized sentences and match status. Whisper uses a closed intermediate WAV and explicit transcript file so Windows file handles cannot silently suppress recognition results. A Korean Windows TTS regression checks both file input and microphone PCM input against the actual Whisper runtime.

## Timeline

Selected clips show thumbnail strips. The graph below shows saved laughter scores per audio track on a fixed 0–100 scale, with a dashed threshold line. Click to seek; hover for time and scores. Arrow keys move by half a second while the graph is focused. Both source and concatenated clip views align with playback.

Thumbnails use a separate decoder and bounded memory cache. Long graph histories retain interval maxima. Old projects without saved scores require reanalysis for a graph.

## Media size

Measured on 2026-10-17: the Gyan Essentials ZIP is 114,768,076 bytes; its `ffmpeg.exe` and `ffprobe.exe` total 210,644,992 bytes (200.89 MiB). The current shared build's executables and DLLs total 195,226,112 bytes (186.18 MiB), so it remains selected. See `media-size-comparison.json`; `measure-essentials.ps1` downloads and verifies the official archive before measuring. Essentials includes general-purpose functionality, so it is still much larger than an application-specific FFmpeg build.

## Distribution

For the complete release procedure and new-chat handoff, read [DEPLOYMENT.md](../DEPLOYMENT.md).

Windows x64 NSIS installers include the Rust backend, recorder, model and media binaries. Release builds store projects under the app local data directory; updates preserve these files. Development continues using `bookmarks/`.

The app checks `https://github.com/yeongjo/AutoRecord/releases/latest/download/latest.json` at startup and hourly, downloads and verifies signed updates, then displays an update/restart button. Installation checks backend recording, analysis and all editor export jobs again while holding the request lock. Offline checks do not interrupt recording. Development builds skip updates.

To release, update `version` in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` and `package.json`, then run:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File desktop/release.ps1 -Publish
```

Omit `-Publish` to build only. The script uploads the installer, signature and `latest.json` to the public `yeongjo/AutoRecord` repository. It refuses to overwrite an existing release. Recordings, signing keys, models and media binaries are not uploaded. Keep `.release-keys/updater.key` backed up securely: installed apps trust its matching public key and cannot accept a replacement key. Do not include this directory in uploads.

This signature protects the update payload; it is separate from Windows Authenticode signing. The installer currently has no Authenticode certificate, so SmartScreen may show a warning. Clean-PC and real upgrade/restart validation remain release checks. Microsoft process-loopback capture requires Windows build 20348 or later; this preview has been exercised on Windows 11.

## Checks

See `../native/backend/README.md` for Rust tests, migration parity and physical recording verification. `npm.cmd run test:timeline` checks timeline math; `npm.cmd run build` checks React/TypeScript. For the synthetic browser fixture only, run the development Python helper `checks/preview.py` from the repository root with Vite on port 1420, then open `http://127.0.0.1:1420/checks/timeline.html`.
