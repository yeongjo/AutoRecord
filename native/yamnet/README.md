# Native YAMNet inference

The Rust executable runs YAMNet classification with CPU ONNX Runtime 1.22,
statically linked through `ort` 2.0.0-rc.10. RustFFT handles preprocessing.
There is no TensorFlow or Python dependency inside the executable.

The desktop application now uses the Rust application backend in `native/backend`,
which links this inference library directly. Python remains for model export and
reference verification only. `requirements-runtime.txt` describes the legacy
Python reference environment and is not required by the desktop application.

## Prepare on a development machine

From the repository root, using Python 3.11:

```powershell
.venv\Scripts\python.exe -m pip install -r native\yamnet\requirements-export.txt
.venv\Scripts\python.exe native\yamnet\prepare.py
powershell.exe -NoProfile -ExecutionPolicy Bypass -File native\yamnet\build.ps1
```

`prepare.py` uses the cached/downloaded YAMNet reference, checks the separated
classifier, exports ONNX, and preserves TensorFlow's exact Hann and mel constants.
The intermediate TFLite file stays under `.setup-temp/yamnet/`.
`build.ps1` copies the release executable into `bin/`, respecting Cargo's configured
target directory. Model weights and binaries are generated artifacts.

## Application selection

When `bin/autorecord-yamnet.exe` exists, `detector.load_yamnet()` uses it by default.
The existing live detector and file analyzer receive the same 2 × 521 score array
for each 1-second, 16 kHz mono audio window. The bridge serializes concurrent
requests, times out failures and cleans up its worker.

If the binary is absent the original TensorFlow engine is used. Set
`AUTORECORD_INFERENCE=tensorflow` to compare with that engine or `native` to
require Rust explicitly. A broken native installation reports an error instead
of silently switching engines. Embeddings and spectrogram outputs are not exposed
by this worker because the application only consumes class scores.

## Verification

```powershell
.venv\Scripts\python.exe native\yamnet\verify.py --video C:\path\to\laughter-recording.mp4
.venv\Scripts\python.exe -m unittest test_native_detector test_detector test_file_analysis
```

`verify.py` compares all 521 scores and threshold 0.12 decisions on silence,
seeded noise and the first 15 seconds of every audio track in a local video.
It requires at least one laughter-positive real window; a pass is a runtime
agreement check, not a measurement of laughter accuracy. See `verification.json`.

`verify_runtime.py` also completed real video analysis, 78 scoring windows,
bookmark creation and edited-video export with `python -S` and only a separately
installed NumPy package available. TensorFlow and tensorflow-hub were not
importable. To reproduce, install NumPy into `.setup-temp/native-runtime/` and run
`python -S native/yamnet/verify_runtime.py --video C:\path\to\recording.mp4`.

The initial TFLite importer changed classifier scores materially, so the shipped
path uses ONNX Runtime. The Rust preprocessing matches the original periodic
400-sample Hann window, 160-sample hop, 512-point magnitude FFT, 64 mel bands
(125–7500 Hz), log offset 0.001, and overlapping 96-frame patches.

## Distribution payload

Include `bin/autorecord-yamnet.exe` and the four files in `models/`:
`classifier.onnx`, `mel.f32le`, `hann.f32le`, `yamnet_class_map.csv`.
The measured payload is about 35.1 MB uncompressed, excluding Python, NumPy,
FFmpeg, Tauri and UI assets. Preserve the folder layout for the current bridge.
Installer integration and clean-machine validation are still required.

Model/reference: https://github.com/tensorflow/models/tree/master/research/audioset/yamnet
(Apache-2.0). Runtime: https://github.com/microsoft/onnxruntime (MIT), Rust binding:
https://github.com/pykeio/ort (MIT/Apache-2.0), FFT:
https://github.com/ejmahler/RustFFT (MIT/Apache-2.0). Include the applicable license
texts and ONNX Runtime third-party notices in the eventual public package.
