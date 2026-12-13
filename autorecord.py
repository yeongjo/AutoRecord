"""Local microphone + Discord output laughter bookmarks for OBS."""
import argparse
import csv
from datetime import datetime
import getpass
import json
import math
import os
from pathlib import Path
import queue
import socket
import threading
import time

from detector import Gate, laughter_score, load_yamnet, timecode, volume_meter
from editor import Library, open_recording
from credentials import read_password, write_password
from hotkey import F4Hotkey


def connect_obs(obs, port):
    from obsws_python.error import OBSSDKError

    target = f"AutoRecord/OBS/127.0.0.1:{port}"
    password = os.environ.get("OBS_WEBSOCKET_PASSWORD")
    from_environment = password is not None
    saved = None
    if not from_environment:
        try:
            saved = read_password(target)
        except (OSError, UnicodeError):
            print("OBS 비밀번호 저장소를 읽지 못했습니다. 직접 입력으로 계속합니다.", flush=True)
        password = saved
    while True:
        if password is None:
            password = getpass.getpass("OBS WebSocket password (인증 성공 후 Windows에 저장): ")
        try:
            client = obs.ReqClient(host="127.0.0.1", port=port, password=password, timeout=5)
        except OBSSDKError as exc:
            # This SDK reports authentication rejection as failed identification.
            if from_environment or not str(exc).startswith(("authentication enabled but no password", "failed to identify client")):
                raise
            print("OBS 비밀번호 인증에 실패했습니다. 다시 입력하세요. (Ctrl+C로 종료)", flush=True)
            password = None
            continue
        try:
            client.get_record_status()
        except Exception:
            client.disconnect()
            raise
        if not from_environment and password != saved:
            try:
                write_password(target, password)
                print("OBS 비밀번호를 저장했습니다. 다음 실행부터 자동 인증합니다.", flush=True)
            except OSError:
                print("OBS 연결은 성공했지만 비밀번호를 저장하지 못했습니다. 다음 실행에는 다시 입력해야 합니다.", flush=True)
        return client, password


def capture(device, name, chunks, errors, stop):
    import numpy as np

    try:
        # WASAPI mono capture can corrupt audio; capture all channels, then downmix.
        with device.recorder(samplerate=16000, blocksize=16000) as recorder:
            previous = None
            while not stop.is_set():
                audio = recorder.record(numframes=8000)
                ended_at = time.monotonic()
                audio = np.asarray(audio.mean(axis=1), dtype=np.float32)
                if previous is None:
                    previous = audio
                    continue
                item = (ended_at, np.concatenate((previous, audio)))
                previous = audio
                try:
                    chunks.put_nowait(item)
                except queue.Full:
                    errors.put(f"{name}: inference cannot keep up; lower CPU load and restart.")
                    return
    except Exception as exc:
        errors.put(f"{name}: {exc}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--devices", action="store_true", help="List audio devices and exit")
    parser.add_argument("--library", action="store_true", help="Open saved recordings without OBS or audio capture")
    parser.add_argument("--mic", help="Exact microphone device ID")
    parser.add_argument("--output", help="Exact speaker ID used by Discord")
    parser.add_argument("--port", type=int, default=4455)
    parser.add_argument("--threshold", type=float, default=0.12)
    parser.add_argument("--hits", type=int, default=1, help="Persistence: 1 = one window, 2 = three overlapping windows")
    parser.add_argument("--cooldown", type=float, default=10)
    parser.add_argument("--debug-scores", action="store_true", help="Show legacy laughter mean and top 3 sound classes")
    args = parser.parse_args()
    if not 1 <= args.port <= 65535:
        parser.error("port: 1..65535")
    if not 0 < args.threshold <= 1 or args.hits < 1 or not 0 <= args.cooldown < float("inf"):
        parser.error("threshold: (0, 1], hits: >=1, cooldown: finite and >=0")

    if args.library:
        library = Library(Path(__file__).parent / "bookmarks")
        print("Recordings: " + library.start(auto_export=False), flush=True)
        try:
            threading.Event().wait()
        finally:
            library.close()
        return

    if not args.devices:
        try:
            with socket.create_connection(("127.0.0.1", args.port), timeout=3):
                pass
        except OSError as exc:
            raise RuntimeError(
                f"OBS 서버에 연결할 수 없습니다 (127.0.0.1:{args.port}).\n"
                "OBS를 실행하고 도구 → WebSocket 서버 설정에서 서버 활성화를 체크한 뒤 적용하세요.\n"
                f"OBS 서버 포트가 다르면 start.cmd --port 해당포트 로 실행하세요.\n"
                "서버 연결 전 단계이므로 비밀번호 인증 문제는 아닙니다."
                f"\nWindows 연결 오류: {exc}"
            ) from exc

    import soundcard as sc

    microphones = sc.all_microphones()
    speakers = sc.all_speakers()
    if args.devices:
        for label, devices in (("MIC", microphones), ("OUTPUT", speakers)):
            for device in devices:
                print(f"{label}: {device.name}\n  {device.id}")
        return

    def select(devices, device_id, default):
        if device_id is None:
            if default is None:
                raise RuntimeError("No default audio device. Run with --devices.")
            return default
        for device in devices:
            if device.id == device_id:
                return device
        raise ValueError("Audio device ID not found. Run with --devices.")

    mic = select(microphones, args.mic, sc.default_microphone())
    speaker = select(speakers, args.output, sc.default_speaker())
    loopback = sc.get_microphone(id=speaker.id, include_loopback=True)
    print(f"Microphone: {mic.name}\nDiscord output: {speaker.name}")
    print("Output capture includes ALL sounds on this device, including game audio.")

    import obsws_python as obs

    client, password = connect_obs(obs, args.port)
    print("Loading YAMNet (first run downloads the model)...", flush=True)
    import numpy as np
    model, class_names, laughter = load_yamnet()
    laughter_parent = next(index for index, name in class_names.items() if name == "Laughter")
    model(np.zeros(16000, dtype=np.float32))

    recording_events = queue.Queue()

    def on_record_state_changed(event):
        if event.output_state == "OBS_WEBSOCKET_OUTPUT_STOPPED":
            recording_events.put(getattr(event, "output_path", ""))

    event_client = obs.EventClient(host="127.0.0.1", port=args.port, password=password, timeout=5)
    event_client.callback.register(on_record_state_changed)

    stop = threading.Event()
    errors = queue.Queue()
    streams = {name: queue.Queue(maxsize=4) for name in ("mic", "discord")}
    workers = []
    for name, device in (("mic", mic), ("discord", loopback)):
        worker = threading.Thread(target=capture, args=(device, name, streams[name], errors, stop), daemon=True)
        worker.start()
        workers.append(worker)
    gates = {}
    handle = None
    bookmarks = []
    samples = []
    pending_recordings = queue.Queue()
    previous_duration = None
    previous_sampled_at = None
    previous_paused = False
    manual_events = queue.Queue()
    hotkey = F4Hotkey(lambda: manual_events.put(time.monotonic()))
    recording_since = time.monotonic()
    last_mark = -float("inf")
    directory = Path(__file__).parent / "bookmarks"
    directory.mkdir(exist_ok=True)
    library = Library(directory)
    library.model_data = model, class_names, laughter
    required_windows = 2 * args.hits - 1
    print(f"Detection: 1s window / 0.5s hop, laughter family max, threshold={args.threshold}, "
          f"hits={args.hits} ({required_windows} consecutive windows), cooldown={args.cooldown}s")
    print("Ready. Start recording manually in OBS. Ctrl+C exits AutoRecord only.", flush=True)
    hotkey_recording = None
    try:
        print("Recordings: " + library.start(auto_export=False), flush=True)
        while True:
            if not errors.empty():
                raise RuntimeError(errors.get())
            status = client.get_record_status()
            sampled_at = time.monotonic()
            duration = status.output_duration / 1000
            active = status.output_active
            if active != hotkey_recording:
                hotkey_recording = active
                if active:
                    try:
                        hotkey.start()
                        print("F4: OBS 녹화 중 수동 북마크", flush=True)
                    except OSError:
                        print("F4 단축키 등록 실패. 다른 프로그램의 F4 등록 여부를 확인하세요.", flush=True)
                else:
                    hotkey.close()
            while not manual_events.empty():
                pressed_at = manual_events.get_nowait()
                if (handle is None or previous_duration is None or previous_paused or status.output_paused
                        or pressed_at < recording_since):
                    continue
                if active and duration >= previous_duration:
                    seconds = duration - (sampled_at - pressed_at)
                else:
                    seconds = previous_duration + (pressed_at - previous_sampled_at)
                seconds = max(0, seconds)
                mark = dict(seconds=round(seconds, 3), source="manual", laughter_score=None,
                            suitability_score=None, top_sounds=[])
                bookmarks.append(mark)
                writer.writerow([timecode(seconds), f"{seconds:.3f}", "manual", "", "", "", "", "[]"])
                handle.flush()
                os.fsync(handle.fileno())
                print(f"  >>> MANUAL BOOKMARK {timecode(seconds)}", flush=True)
            # Pair stopped events with completed CSVs even if OBS starts again immediately.
            stopped_paths = []
            while not recording_events.empty():
                stopped_paths.append(recording_events.get_nowait())
            for video_path in stopped_paths:
                if pending_recordings.empty() and handle:
                    handle.close()
                    handle = None
                    pending_recordings.put((path, previous_duration or duration, bookmarks, samples))
                    gates.clear()
                    previous_duration = None
                if pending_recordings.empty():
                    continue
                csv_path, recorded_duration, marks, recorded_samples = pending_recordings.get_nowait()
                if not video_path:
                    print(f"Editor: OBS did not supply a recording path. Bookmarks preserved: {csv_path}", flush=True)
                    continue
                try:
                    editor = open_recording(csv_path, video_path, recorded_duration, marks,
                                            samples=recorded_samples,
                                            detection=dict(threshold=args.threshold, hits=args.hits,
                                                           cooldown=args.cooldown))
                    editor.state["library_url"] = library.url
                    with library.lock:
                        library.editors[editor.path.name] = editor
                except Exception as exc:
                    print(f"Editor failed; recording and CSV preserved: {exc}", flush=True)
            if not active or (previous_duration is not None and duration < previous_duration):
                if handle:
                    handle.close()
                    handle = None
                    pending_recordings.put((path, previous_duration or duration, bookmarks, samples))
                gates.clear()
                previous_duration = None
            if active and handle is None:
                path = directory / (datetime.now().strftime("%Y%m%d-%H%M%S-%f") + ".csv")
                handle = path.open("x", newline="", encoding="utf-8-sig")
                writer = csv.writer(handle)
                writer.writerow(["timecode", "seconds", "source", "laughter_score", "suitability_score",
                                 "rms_dbfs", "peak_dbfs", "top_sounds"])
                bookmarks = []
                samples = []
                handle.flush()
                # Preserve the evidence span: overlapping windows are not independent hits.
                gates = {name: Gate(args.threshold, required_windows, args.cooldown) for name in streams}
                last_mark = -float("inf")
                recording_since = sampled_at
                print(f"Bookmarks: {path}", flush=True)
            if active:
                previous_duration = duration
                previous_sampled_at = sampled_at
                previous_paused = status.output_paused
            for name, chunks in streams.items():
                try:
                    ended_at, audio = chunks.get_nowait()
                except queue.Empty:
                    continue
                if not active or status.output_paused:
                    if name in gates:
                        gates[name].hits = 0
                    recording_since = sampled_at
                    continue
                # Drop windows crossing recording/pause boundaries or stale capture.
                if ended_at - 1 < recording_since or sampled_at - ended_at > 2:
                    gates[name].hits = 0
                    continue
                scores, _, _ = model(audio)
                scores = np.asarray(scores)
                score = laughter_score(scores, laughter)
                seconds = max(0, duration - (sampled_at - ended_at) - 1)
                rms, peak = float(np.sqrt(np.mean(audio ** 2))), float(np.max(np.abs(audio)))
                level = volume_meter(rms, peak)
                print(f"{timecode(seconds)} {name}: laugh={score:.3f} {level}", flush=True)
                peaks = scores.max(axis=0)
                top = np.argsort(peaks)[-3:][::-1]
                top_sounds = [dict(label=class_names[index], score=float(peaks[index])) for index in top]
                mark = dict(seconds=round(seconds, 3), source=name, laughter_score=score,
                            suitability_score=round(score * 100, 1),
                            rms_dbfs=20 * math.log10(max(rms, 1e-6)),
                            peak_dbfs=20 * math.log10(max(peak, 1e-6)), top_sounds=top_sounds)
                if all(math.isfinite(value) for value in (score, rms, peak, *peaks[top])):
                    samples.append(mark)
                if args.debug_scores:
                    labels = " | ".join(f"{class_names[index]}={peaks[index]:.3f}" for index in top)
                    print(f"  laugh_mean={scores[:, laughter_parent].mean():.3f} top: {labels}", flush=True)
                if gates[name].update(score, seconds) and seconds - last_mark >= args.cooldown:
                    bookmarks.append(mark)
                    writer.writerow([timecode(seconds), f"{seconds:.3f}", name, f"{score:.4f}",
                                     mark["suitability_score"], f"{mark['rms_dbfs']:.1f}",
                                     f"{mark['peak_dbfs']:.1f}", json.dumps(top_sounds, ensure_ascii=False)])
                    handle.flush()
                    os.fsync(handle.fileno())
                    last_mark = seconds
                    print("  >>> LAUGHTER BOOKMARK", flush=True)
            time.sleep(0.1)
    finally:
        stop.set()
        hotkey.close()
        if handle:
            handle.close()
        client.disconnect()
        event_client.disconnect()
        library.close()
        for worker in workers:
            worker.join(timeout=2)


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        print("AutoRecord stopped. OBS recording is unchanged.")
    except Exception as exc:
        raise SystemExit(f"AutoRecord stopped: {exc}") from exc
