AutoRecord 0.1.9 — Windows x64

- Keyword detection now also matches a near-pronunciation of a Korean keyword: the same-length text may differ from the keyword by exactly one jamo in the same position, from a fixed list of similar sounds (e.g. ㄱ/ㄲ/ㅋ onsets, ㅐ/ㅔ vowels, neutralized codas). Added, missing or shifted letters still do not match. Exact matches and the fixed aliases work as before; the speech model (Whisper Small) and voice detection (Silero) are unchanged.
- Known limit: some ordinary phrases that sound one letter away from a keyword can also match.

AutoRecord 0.1.8 — Windows x64

- The clips tab now comes first and is selected when a recording opens. In it, arrow and Z/X skips count clip time only, so they no longer stop in cut-out gaps.
- Exporting shows a progress bar with the current step, and a recording being saved after you stop it shows its percentage, progress bar and step in the recording list.
- Exported videos now save into `Videos\AutoRecord` using the project title and date/time, separate from internal project data.
- Added direct Discord webhook upload (with automatic FFmpeg compression to fit 10/25/50 MB limits) and YouTube Data API v3 upload (OAuth login, unlisted by default, resumable upload with progress).
- Added editor-wide Undo and Redo (`Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z`) covering clip edits, trims, and joined-recording changes.

AutoRecord 0.1.7 — Windows x64

- A joined timeline now lists its recordings above the timeline. × takes one out with its clips, bookmarks and sound, and everything after it moves up.
- With one recording left it is an ordinary project again. Original files are not changed.

AutoRecord 0.1.6 — Windows x64

- Joined timelines no longer flash black at the boundary between recordings. The next recording is loaded ahead, and the last picture stays until it is ready. Speed and volume are kept.
- Fixed freezes caused by the preview running out of media connections.
- New recordings are saved with a seek index, so jumping into a long recording is fast. Recordings made by earlier versions can still take several seconds on a far jump.

AutoRecord 0.1.5 — Windows x64

- Drag recordings from the sidebar onto the timeline (or click `+`) to combine multiple recordings into one timeline. Source files and source projects are kept read-only and protected from deletion while referenced.
- Joined exports unify output resolution, frame rate (up to 60 fps), and 48 kHz stereo audio.

AutoRecord 0.1.4 — Windows x64

- Automatically selects the clip at the playhead so Delete works without clicking first; Shift+click multi-selection stays intact while scrubbing and deletes all selected clips.
- Delete now works when focus is on buttons, checkboxes, or sliders, and clicking the timeline clears numeric input focus.
- Updated shortcut handling to use `e.code` (with Jamo fallback) for Korean IME input.

AutoRecord 0.1.3 — Windows x64

- Fixed quick-record save failures when laugh detection lagged by decoupling event handling, clamping out-of-range bookmarks, and saving available segments.
- Switched AAC encoding to `-aac_coder fast` to prevent FFmpeg stalls on certain audio and added D3D11 downscaling to fix 1080p top-left cropping.
- Added background saving so a new recording can start immediately, 2.5s edit auto-save, and export path display with open-folder action.
- Added editor shortcuts (`←/→`, `Z/X`, `A/S`, `Q/W`, `Shift+click`, `?`) and fixed initial Space playback focus.

Install the x64 setup executable, or update from an earlier AutoRecord release. Windows 11 is recommended. The installer includes the offline speech model. Clean-PC installation and the complete upgrade/restart flow have not yet been validated; Windows may show a SmartScreen warning because the installer has no Authenticode certificate.

Bundled FFmpeg notices and build information are in runtime/desktop/src-tauri/resources/media. FFmpeg build source: https://github.com/BtbN/FFmpeg-Builds ; FFmpeg revision: 5cb9fcd211. YAMNet is from https://github.com/tensorflow/models/tree/master/research/audioset/yamnet (Apache-2.0).

Speech runtime and model license files are included in runtime/native/speech/runtime/. Sources: https://github.com/ggml-org/whisper.cpp/tree/v1.8.3 and https://huggingface.co/ggerganov/whisper.cpp .
