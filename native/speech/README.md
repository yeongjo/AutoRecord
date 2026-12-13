# Local keyword bookmarks

The desktop Settings dialog stores the bookmark shortcut, detection switch, and
keyword list in localStorage. They apply to the next recording. The defaults are
F4 and 웃겨, 개웃겨, 미친놈, 시발, 병신, 시바, 개버러지, 컷. An empty list disables detection.

`desktop/prepare-speech.ps1` downloads the official whisper.cpp v1.8.3 Windows CPU
runtime, multilingual Whisper small model (~488 MB), and Silero VAD v6.2.0 (~0.9 MB). `prepare-native.ps1` runs
it automatically; the Tauri installer includes the runtime and model. No network
service or Python installation is used during recording.

Each recorded audio track is transcribed in Korean, checked at most every two
seconds. Each window continues from the last processed audio with one second of
overlap, capped at twelve seconds to catch up when inference is slow. Quiet windows
are skipped. VAD keeps speech with 200 ms padding and a 100 ms minimum so short
words such as 컷 are retained. Default beam search and temperature fallback are
kept. Intentionally repeated words are not removed from transcripts or test hits.
Matching ignores spaces,
punctuation, and letter case. A match invokes the same bookmark operation as the
global shortcut; matches within five seconds share a bookmark. Recognition has
some latency and can miss or mishear words. Disabling microphone recording also
excludes the microphone from keyword detection.

Inference runs on a separate worker with one latest pending endpoint per track;
new audio replaces stale queued endpoints, and microphone is processed first.
CPU inference uses up to eight threads, limited by available parallelism.
Stopping a recording
prevents a pending result from being applied to a later session. Errors appear
in the recording panel without stopping capture.

Settings also offers a microphone and video/audio file recognition test. It uses
the same model and substring matching as bookmark detection. For example,
`개버러지가` matches `개버러지`. Each result shows the recognized sentence and flashes
every matching keyword in the list, including repeated detections. No bookmarks
or library entries are created during tests. The microphone uses a twelve-second
memory buffer and is released when stopped or when Settings closes. Files are
read in overlapping twelve-second windows, with progress and explicit completion.
An AutoRecord file's separate microphone track is preferred over its preview mix.
Microphone tests start after two seconds and count inference time towards that
interval, rather than waiting another three seconds after every result. Only one
recognition request runs at a time; stopping still ignores pending results.

The 31.7-second comparison and local regression instructions are in
`analysis/20261018-keywords-31s/`. Small + VAD was selected over turbo because
turbo took 16–19 seconds per six-second window on this machine even with CUDA.
Small takes several seconds per window; capture remains on a separate worker.
Slow inference with many simultaneous audio sources can still miss speech older
than the twelve-second catch-up limit. This is not a guaranteed keyword detector.

Sources and MIT licenses:
- https://github.com/ggml-org/whisper.cpp/tree/v1.8.3
- https://huggingface.co/ggerganov/whisper.cpp
- https://github.com/openai/whisper/blob/main/LICENSE

Checks:
```
cargo test --manifest-path native/backend/Cargo.toml
cargo test --manifest-path native/backend/Cargo.toml speech::tests::local_whisper -- --ignored
```
