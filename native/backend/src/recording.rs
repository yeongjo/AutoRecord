use crate::{
    media::{self, Process, Tools},
    platform::Hotkey,
    project,
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

pub struct Recording {
    pub status: Value,
    pub(crate) process: Option<Process>,
    pub(crate) reader: Option<thread::JoinHandle<()>>,
    pub(crate) started: Option<Instant>,
    pub(crate) folder: Option<PathBuf>,
    marks: Vec<f64>,
    pub(crate) hotkey: Option<Hotkey>,
    pub(crate) replay_marks: Vec<Value>,
    pub(crate) replay_parts: Vec<Value>,
    pub(crate) replay_pending: bool,
    pub(crate) replay_saves: usize,
}
impl Default for Recording {
    fn default() -> Self {
        Self {
            status: json!({"recording":false,"busy":false,"seconds":0,"bookmarks":0,"message":"","video":null}),
            process: None,
            reader: None,
            started: None,
            folder: None,
            marks: Vec::new(),
            hotkey: None,
            replay_marks: Vec::new(),
            replay_parts: Vec::new(),
            replay_pending: false,
            replay_saves: 0,
        }
    }
}
pub type Shared = Arc<Mutex<Recording>>;
pub fn snapshot(shared: &Shared) -> Value {
    let mut record = shared.lock().unwrap();
    let mut status = record.status.clone();
    if status["recording"] == true {
        status["seconds"] = json!(record.started.unwrap().elapsed().as_secs_f64());
        if record
            .process
            .as_mut()
            .is_some_and(|p| p.0.try_wait().ok().flatten().is_some())
        {
            status["interrupted"] = json!(true);
            status["message"] = json!("녹화가 중단됐습니다. 녹화 복구를 눌러 파일을 확인하세요.");
        }
    }
    status
}
/// Progress of a stopped recording's save, shown on its sidebar entry. It never moves backwards.
pub(crate) fn report(shared: &Shared, percent: u32, stage: &str) {
    let mut record = shared.lock().unwrap();
    let percent = percent.min(99).max(record.status["progress"].as_u64().unwrap_or(0) as u32);
    record.status["progress"] = json!(percent);
    record.status["stage"] = json!(stage);
}
pub fn bookmark(shared: &Shared) -> Result<Value> {
    bookmark_in_session(shared, None)
}
pub(crate) fn bookmark_in_session(shared: &Shared, folder: Option<&Path>) -> Result<Value> {
    if shared.lock().unwrap().status["replay"] == true { return crate::replay::request_in_session(shared, "manual", folder); }
    let mut record = shared.lock().unwrap();
    if folder.is_some_and(|folder| record.folder.as_deref() != Some(folder)) { return Ok(json!({"ok":false})); }
    if record.status["recording"] != true
        || record.status["busy"] == true
        || record
            .process
            .as_mut()
            .is_none_or(|p| p.0.try_wait().ok().flatten().is_some())
    {
        return Ok(json!({"ok":false}));
    }
    let at = record.started.unwrap().elapsed().as_secs_f64();
    let mut marks = record.marks.clone();
    marks.push(at);
    project::save(
        &record
            .folder
            .as_ref()
            .unwrap()
            .join("manual-bookmarks.json"),
        &json!(marks),
    )?;
    record.marks = marks;
    record.status["bookmarks"] = json!(record.marks.len());
    Ok(json!({"ok":true,"bookmarks":record.marks.len()}))
}
pub fn threshold(data: &Value) -> Result<f64> {
    let value = project::number(&data["threshold"])?;
    ensure!(value > 0.0 && value <= 1.0, "웃음 기준은 0보다 크고 1 이하여야 합니다.");
    Ok(value)
}
pub fn hits(data: &Value) -> Result<u32> {
    let value = data["hits"].as_u64().context("Invalid consecutive hit count")?;
    ensure!((1..=10).contains(&value), "Consecutive hits must be between 1 and 10");
    Ok(value as u32)
}
pub fn checks_per_second(data: &Value) -> Result<u32> {
    let value = data.get("checks_per_second").map(|v| v.as_u64().context("Invalid check rate")).transpose()?.unwrap_or(24);
    ensure!([1, 2, 3, 4, 6, 8, 12, 24].contains(&value), "Invalid check rate");
    Ok(value as u32)
}
pub fn replay_seconds(data: &Value) -> Result<u64> {
    let seconds = data.get("replay_seconds").map(|v| v.as_u64().context("Invalid replay duration")).transpose()?.unwrap_or(120);
    ensure!([30, 60, 120, 180, 240, 300].contains(&seconds), "Invalid replay duration");
    Ok(seconds)
}
pub fn start(root: &Path, directory: &Path, shared: &Shared, data: &Value) -> Result<Value> {
    let hotkey_name = data.get("bookmark_hotkey").map(|v| v.as_str().context("Invalid bookmark hotkey")).transpose()?.unwrap_or("F4").to_owned();
    crate::platform::parse_hotkey(&hotkey_name)?;
    let keywords = crate::speech::keywords(data)?;
    let auto_keywords = data.get("auto_keywords").map(|v| v.as_bool().context("Invalid keyword option")).transpose()?.unwrap_or(false) && !keywords.is_empty();
    let audio_only = data.get("audio_only").map(|v| v.as_bool().context("Invalid audio only option")).transpose()?.unwrap_or(false);
    let target = if audio_only { "audio".to_owned() } else if let Some(window) = data.get("window") {
        let id = window.as_str().and_then(|id| id.parse::<usize>().ok()).filter(|id| *id > 0).context("녹화할 창을 선택하세요.")?;
        format!("window:{id}")
    } else {
        data["monitor"].as_u64().filter(|m| *m >= 1).context("녹화 화면을 선택하세요.")?.to_string()
    };
    let microphone = data["microphone"]
        .as_bool()
        .context("마이크 설정을 확인하세요.")?;
    let audio_capture_mode = data.get("audio_capture_mode").map(|v| v.as_str().context("Invalid audio capture mode")).transpose()?.unwrap_or("system");
    ensure!(matches!(audio_capture_mode, "system" | "device" | "device_compensated"), "Invalid audio capture mode");
    let mut audio_options = json!({"audio_capture_mode":audio_capture_mode, "microphone_mono":data.get("microphone_mono").map(|v| v.as_bool().context("Invalid mono option")).transpose()?.unwrap_or(true)});
    if let Some(outputs) = data.get("audio_outputs").filter(|_| audio_capture_mode != "system") {
        let ids = outputs.as_array().context("Invalid audio outputs")?;
        ensure!(!ids.is_empty() && ids.len() <= 16 && ids.iter().all(|v| v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 2048)), "Invalid audio outputs");
        audio_options["audio_outputs"] = outputs.clone();
    }
    let fps = data
        .get("fps")
        .map(|value| value.as_u64().context("FPS는 30 또는 60이어야 합니다."))
        .transpose()?
        .unwrap_or(60);
    ensure!(fps == 30 || fps == 60, "FPS는 30 또는 60이어야 합니다.");
    let replay_seconds = replay_seconds(data)?;
    let replay = data.get("replay").map(|v| v.as_bool().context("Invalid replay option")).transpose()?.unwrap_or(false);
    let auto_laughter = data.get("auto_laughter").map(|v| v.as_bool().context("Invalid laughter option")).transpose()?.unwrap_or(true);
    let resolution = data.get("resolution").and_then(Value::as_str).unwrap_or("source");
    ensure!(matches!(resolution, "source" | "1920x1080" | "1280x720"), "Invalid resolution");
    let threshold = if data.get("threshold").is_some() { threshold(data)? } else { 0.12 };
    let hits = if data.get("hits").is_some() { hits(data)? } else { 1 };
    let checks_per_second = checks_per_second(data)?;
    let loaded = crate::replay::Detector::load(root);
    let detector_error = loaded.as_ref().err().map(|e| format!("실시간 웃음 분석을 시작하지 못했습니다: {e:#}"));
    let mut detector = loaded.ok();
    {
        let mut record = shared.lock().unwrap();
        ensure!(
            record.status["recording"] != true && record.status["busy"] != true,
            "이미 녹화 또는 저장 중입니다."
        );
        record.status["busy"] = json!(true);
        record.status["video"] = Value::Null;
        record.status["message"] = json!("녹화를 준비하고 있습니다…");
    }
    let result = (|| -> Result<()> {
        let folder = directory.join(format!("{}-capture", crate::stamp()));
        fs::create_dir(&folder)?;
        let log = folder.join("recorder.log");
        let mut process = Process(
            media::command(root.join("native/recorder/bin/autorecord-recorder.exe"))
                .arg(&folder)
                .arg(target)
                .arg(if microphone { "1" } else { "0" })
                .arg(fps.to_string())
                .arg(resolution)
                .arg(
                    Tools {
                        root: root.to_path_buf(),
                    }
                    .path("ffmpeg")?,
                )
                .args(if replay { vec!["--replay".to_owned(), replay_seconds.to_string()] } else { vec![] })
                .args(["--audio-options", &audio_options.to_string()])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::from(File::create(&log)?))
                .spawn()?,
        );
        let stdout = process.0.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let weak = Arc::downgrade(shared);
        let tools = Tools { root: root.to_path_buf() };
        let buffer = folder.clone();
        let reader = thread::spawn(move || {
            // Drain the recorder pipe independently of inference so stdout cannot stall capture.
            let (events, lines) = mpsc::channel();
            let pipe_shared = weak.clone();
            let pipe_folder = buffer.clone();
            let pipe_reader = thread::spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break; };
                    let Ok(event) = serde_json::from_str::<Value>(&line) else { continue; };
                    // Release the next snapshot request now. Waiting behind laughter detection let the
                    // recorder's rolling buffer move past pending bookmarks, which broke the save.
                    if event.get("replay_snapshot").is_some() {
                        if let Some(shared) = pipe_shared.upgrade() {
                            if shared.lock().unwrap().folder.as_ref() == Some(&pipe_folder) {
                                crate::replay::captured(&shared, &event);
                            }
                        }
                    }
                    if events.send((line, event)).is_err() { break; }
                }
            });
            let mut response = Some(tx);
            let mut speech = None;
            let (saves, snapshots) = mpsc::channel();
            let save_tools = tools.clone();
            let save_buffer = buffer.clone();
            let save_shared = weak.clone();
            let saving_worker = thread::spawn(move || {
                for (event, samples) in snapshots {
                    let Some(shared) = save_shared.upgrade() else { break; };
                    crate::replay::saved(&save_tools, &save_buffer, &shared, event, samples);
                }
            });
            let mut queued = std::collections::VecDeque::new();
            loop {
                if queued.is_empty() {
                    let Ok(next) = lines.recv() else { break; };
                    queued.push_back(next);
                }
                queued.extend(lines.try_iter());
                let Some((line, event)) = queued.pop_front() else { continue; };
                if event["ready"] == true { if let Some(response) = response.take() { let _ = response.send(line); } continue; }
                if response.is_some() { continue; }
                let Some(shared) = weak.upgrade() else { break; };
                if shared.lock().unwrap().folder.as_ref() != Some(&buffer) { continue; }
                if auto_keywords && speech.is_none() {
                    speech = Some(crate::speech::start(tools.clone(), &buffer, &shared, replay, keywords.clone()));
                }
                if let (Some(sender), Some(source), Some(tick)) = (&speech, event["replay_audio"].as_str(), event["tick"].as_u64()) {
                    sender.submit(source, tick);
                }
                if event["preview"].is_string() {
                    let mut record = shared.lock().unwrap();
                    record.status["preview"] = event["preview"].clone();
                    record.status["preview_seconds"] = event["preview_seconds"].clone();
                } else if event.get("replay_snapshot").is_some() {
                    let samples = detector.as_ref().map(|detector| detector.samples());
                    if saves.send((event, samples)).is_err() { break; }
                } else if let (Some(source), Some(tick), Some(detector)) = (event["replay_audio"].as_str(), event["tick"].as_u64(), detector.as_mut()) {
                    // When behind, one pass up to the newest tick covers the older ones.
                    if queued.iter().any(|(_, later): &(String, Value)| later["replay_audio"] == source) { continue; }
                    let (threshold, hits, checks_per_second) = { let record = shared.lock().unwrap(); if record.status["recording"] != true { continue; } (record.status["threshold"].as_f64().unwrap_or(0.12) as f32, record.status["hits"].as_u64().unwrap_or(1) as u32, record.status["checks_per_second"].as_u64().unwrap_or(24) as u32) };
                    let detected = detector.detect(&tools, &buffer, source, tick, replay, threshold, hits, checks_per_second).and_then(|results| {
                        for (sample, trigger) in results {
                            let mut file = fs::OpenOptions::new().create(true).append(true).open(buffer.join("live-scores.jsonl"))?;
                            writeln!(file, "{sample}")?;
                            file.flush()?;
                            let mut record = shared.lock().unwrap();
                            let samples = record.status["live_samples"].as_array_mut().unwrap();
                            samples.push(sample.clone());
                            samples.retain(|sample| sample["seconds"].as_f64().unwrap_or(0.0) >= tick as f64 / 2.0 - 60.0);
                            drop(record);
                            if trigger && replay && shared.lock().unwrap().status["auto_laughter"] == true { crate::replay::request(&shared, "laughter")?; }
                        }
                        Ok(())
                    });
                    if let Err(error) = detected {
                        let mut record = shared.lock().unwrap();
                        record.status["auto_laughter"] = json!(false);
                        record.status["live_error"] = json!(format!("실시간 분석 실패: {error:#}"));
                        record.status["message"] = json!(format!("웃음 감지 자동 저장을 중단했습니다: {error:#}. 북마크 단축키와 버튼으로 수동 저장할 수 있습니다."));
                    }
                }
            }
            drop(saves);
            let _ = saving_worker.join();
            let _ = pipe_reader.join();
            if let Some(response) = response { let _ = response.send(String::new()); }
            else if replay {
                if let Some(shared) = weak.upgrade() {
                    let mut record = shared.lock().unwrap();
                    if record.status["recording"] == true && record.folder.as_ref() == Some(&buffer) {
                        record.status["saving"] = json!(false);
                        record.status["save_error"] = json!(true);
                        record.status["auto_laughter"] = json!(false);
                        record.status["message"] = json!(format!("간편 녹화가 중단됐습니다. 버퍼를 보존했습니다: {}. 중지 후 다시 시작하세요.", buffer.display()));
                    }
                }
            }
        });
        let line = rx
            .recv_timeout(Duration::from_secs(35))
            .context("녹화 시작 시간이 초과됐습니다.")?;
        let response: Value = serde_json::from_str(&line).with_context(|| {
            fs::read_to_string(&log).unwrap_or_else(|_| "녹화 시작 실패".into())
        })?;
        ensure!(
            response["ready"] == true,
            "녹화 시작 응답이 올바르지 않습니다."
        );
        let elapsed = project::number(&response["elapsed"])?;
        ensure!((0.0..=60.0).contains(&elapsed), "Invalid recorder clock");
        let started = Instant::now()
            .checked_sub(Duration::from_secs_f64(elapsed))
            .context("Invalid recorder clock")?;
        let marks = shared.clone();
        let error_hotkey = hotkey_name.clone();
        let hotkey = Hotkey::start(&hotkey_name, move || {
            if let Err(error) = bookmark(&marks) {
                marks.lock().unwrap().status["message"] =
                    json!(format!("{error_hotkey} 북마크 저장 실패: {error}"));
            }
        });
        let message = match &hotkey {
            Ok(_) if replay => format!("간편 녹화 중 · {hotkey_name}로 최근 구간을 저장하세요."),
            Ok(_) => format!("녹화 중 · {hotkey_name}로 순간을 표시하세요."),
            Err(error) => {
                format!("녹화 중 · {hotkey_name} 등록 실패: {error}. 앱의 북마크 버튼을 사용하세요.")
            }
        };
        let mut record = shared.lock().unwrap();
        record.process = Some(process);
        record.reader = Some(reader);
        record.started = Some(started);
        record.folder = Some(folder);
        record.marks.clear();
        record.replay_marks.clear();
        record.replay_parts.clear();
        record.replay_pending = false;
        record.replay_saves = 0;
        record.hotkey = hotkey.ok();
        record.status = json!({"recording":true,"busy":false,"seconds":0,"bookmarks":0,"message":message,"video":null,"replay":replay,"audio_only":audio_only,"replay_seconds":replay_seconds,"auto_laughter":replay && auto_laughter && detector_error.is_none(),"saving":false,"threshold":threshold,"hits":hits,"checks_per_second":checks_per_second,"live_samples":[],"live_error":detector_error});
        record.status["bookmark_hotkey"] = json!(hotkey_name);
        record.status["keyword_status"] = json!(if auto_keywords { "키워드 감지 준비 중" } else { "키워드 감지 꺼짐" });
        Ok(())
    })();
    if let Err(error) = result {
        let mut record = shared.lock().unwrap();
        record.status["busy"] = json!(false);
        record.status["recording"] = json!(false);
        record.status["message"] = json!(format!("녹화 시작 실패: {error:#}"));
        return Err(error);
    }
    Ok(snapshot(shared))
}
pub fn finish(tools: &Tools, shared: &Shared) -> Result<(PathBuf, Vec<f64>)> {
    let saving_started = Instant::now();
    let (mut process, hotkey, reader, folder, marks) = {
        let mut record = shared.lock().unwrap();
        ensure!(
            record.status["recording"] == true,
            "진행 중인 녹화가 없습니다."
        );
        record.status["recording"] = json!(false);
        record.status["busy"] = json!(true);
        record.status["seconds"] = json!(record.started.unwrap().elapsed().as_secs_f64());
        record.status["message"] = json!("녹화를 저장하고 있습니다…");
        (
            record.process.take().context("Recorder missing")?,
            record.hotkey.take(),
            record.reader.take(),
            record.folder.clone().unwrap(),
            record.marks.clone(),
        )
    };
    drop(hotkey);
    let result = (|| -> Result<_> {
        report(shared, 0, "녹화 종료 중");
        if process.0.try_wait()?.is_none() {
            if let Some(input) = process.0.stdin.as_mut() {
                let _ = input.write_all(b"stop\n");
                let _ = input.flush();
            }
        }
        let status = media::wait(&mut process.0, 45)?;
        if let Some(reader) = reader { reader.join().map_err(|_| anyhow::anyhow!("Recorder reader failed"))?; }
        let audio_only = shared.lock().unwrap().status["audio_only"] == true;
        let video = folder.join(if audio_only { "recording.m4a" } else { "recording.mp4" });
        let raw = folder.join("video.mp4");
        let track_info = media::recorded_tracks(&folder)?;
        let sources: Vec<_> = track_info.iter().map(|(track, _)| folder.join(format!("{track}.f32le"))).filter(|p| p.is_file()).collect();
        ensure!(!sources.is_empty(), "녹음 파일이 없습니다.");
        let compressed = sources.iter().all(|source| {
            source.with_extension("m4a").is_file() && source.with_extension("m4a.ready").is_file()
        });
        let seconds = shared.lock().unwrap().status["seconds"].as_f64().unwrap_or(0.0);
        let stage = if audio_only { "음성 저장 중" } else { "영상 합치는 중" };
        report(shared, 5, stage);
        let merged = |f: f64| report(shared, media::percent(5, 49, f), stage);
        if audio_only {
            tools.save_audio(&sources, &video, seconds, &merged)?;
        } else {
        let mut args = media::strings(&["-n", "-i", raw.to_str().unwrap()]);
        for source in &sources {
            if compressed {
                args.extend(media::strings(&[
                    "-i",
                    source.with_extension("m4a").to_str().unwrap(),
                ]));
            } else {
                args.extend(media::strings(&[
                    "-f",
                    "f32le",
                    "-ar",
                    "48000",
                    "-ac",
                    "2",
                    "-i",
                    source.to_str().unwrap(),
                ]));
            }
        }
        if sources.len() > 1 {
            // Mix from PCM so the preview does not add a second lossy generation.
            if compressed {
                for source in &sources {
                    args.extend(media::strings(&[
                        "-f",
                        "f32le",
                        "-ar",
                        "48000",
                        "-ac",
                        "2",
                        "-i",
                        source.to_str().unwrap(),
                    ]));
                }
            }
            let filter = media::audio_mix(sources.len(), if compressed { sources.len() + 1 } else { 1 });
            args.extend(media::strings(&["-filter_complex", &filter]));
        }
        args.extend(media::strings(&["-map", "0:v:0"]));
        if sources.len() > 1 {
            args.extend(media::strings(&[
                "-map",
                "[mix]",
                "-metadata:s:a:0",
                "handler_name=AutoRecord Preview Mix",
            ]));
        }
        for index in 0..sources.len() {
            args.extend(media::strings(&["-map", &format!("{}:a:0", index + 1)]));
        }
        args.extend(media::strings(&[
            "-c:v",
            "copy",
            "-c:a",
            if compressed { "copy" } else { "aac" },
        ]));
        if !compressed {
            args.extend(media::strings(&["-b:a", "192k"]));
        } else if sources.len() > 1 {
            args.extend(media::strings(&["-c:a:0", "aac", "-b:a:0", "192k"]));
        }
        media::track_metadata(&mut args, &track_info);
        args.extend(media::strings(&[
            "-movflags",
            // A seek index up front: the raw capture stays until this file is verified, so fragments buy nothing.
            "+faststart",
            "-shortest",
            video.to_str().unwrap(),
        ]));
        tools.ffmpeg_progress(&args, seconds, &merged)?;
        }
        report(shared, 50, "저장한 파일 확인 중");
        let info = tools.probe(&video)?;
        let duration = info["format"]["duration"]
            .as_str()
            .context("Missing duration")?
            .parse::<f64>()?;
        let streams = info["streams"].as_array().context("Missing streams")?;
        ensure!(
            duration.is_finite()
                && duration > 0.0
                && (audio_only || streams.iter().any(|s| s["codec_type"] == "video"))
                && streams
                    .iter()
                    .filter(|s| s["codec_type"] == "audio")
                    .count()
                    >= sources.len() + usize::from(sources.len() > 1),
            "저장한 영상과 오디오 트랙 검증에 실패했습니다."
        );
        for source in sources.iter().chain(std::iter::once(&raw)) {
            let _ = fs::remove_file(source);
        }
        for source in &sources {
            for ext in ["m4a", "m4a.ready", "m4a.log"] {
                let _ = fs::remove_file(source.with_extension(ext));
            }
        }
        let mut record = shared.lock().unwrap();
        record.status["video"] = json!(video);
        record.status["audio_preencoded"] = json!(compressed);
        record.status["save_seconds"] = json!(saving_started.elapsed().as_secs_f64());
        record.status["message"] = json!(if status.success() {
            "녹화를 저장했습니다."
        } else {
            "중단되기 전까지의 녹화를 복구했습니다. 마지막 구간을 확인하세요."
        });
        Ok((
            video,
            marks.into_iter().map(|at| at.min(duration)).collect(),
        ))
    })();
    if let Err(error) = &result {
        let mut record = shared.lock().unwrap();
        record.status["message"] = json!(format!(
            "녹화 저장 실패: {error:#}. 원시 파일 위치: {}",
            folder.display()
        ));
        record.status["busy"] = json!(false);
    }
    result
}
