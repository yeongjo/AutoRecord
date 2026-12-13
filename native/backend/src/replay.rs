use crate::{
    media::{self, HashNames, Tools},
    project,
    recording::Shared,
};
use anyhow::{ensure, Context, Result};
use autorecord_yamnet::Yamnet;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

const AUDIO_RATE: u64 = 48000 * 8;
const CHUNK_BYTES: u64 = AUDIO_RATE * 10;
const MAX_BACKLOG_SECONDS: f64 = 10.0;

pub fn request(shared: &Shared, reason: &str) -> Result<Value> {
    request_in_session(shared, reason, None)
}
pub(crate) fn request_in_session(shared: &Shared, reason: &str, folder: Option<&Path>) -> Result<Value> {
    let mut record = shared.lock().unwrap();
    if folder.is_some_and(|folder| record.folder.as_deref() != Some(folder)) { return Ok(json!({"ok":false})); }
    ensure!(
        record.status["recording"] == true
            && record.status["replay"] == true
            && record.status["busy"] != true,
        "간편 녹화가 켜져 있지 않습니다."
    );
    let at = record.started.unwrap().elapsed().as_secs_f64();
    ensure!(at >= 1.0, "버퍼를 준비하고 있습니다. 잠시 후 저장하세요.");
    let sample = record.status["live_samples"]
        .as_array()
        .and_then(|samples| samples.last());
    let mark = json!({"seconds":at,"source":if reason == "manual" { json!("manual") } else { sample.map(|sample| sample["source"].clone()).unwrap_or(json!("audio_1")) },"trigger":reason,"laughter_score":if reason == "manual" { Value::Null } else { sample.map(|sample| sample["laughter_score"].clone()).unwrap_or(Value::Null) }});
    record.replay_marks.push(mark);
    if let Err(error) = persist(&record) {
        record.status["save_error"] = json!(true);
        return Err(error);
    }
    record.status["bookmarks"] = json!(record.replay_marks.len());
    if !record.replay_pending {
        if let Err(error) = capture_pending(&mut record) {
            record.status["save_error"] = json!(true);
            return Err(error);
        }
    }
    Ok(json!({"ok":true}))
}

fn persist(record: &crate::recording::Recording) -> Result<()> {
    project::save(
        &record
            .folder
            .as_ref()
            .context("Replay folder missing")?
            .join("session.json"),
        &json!({"parts":record.replay_parts,"bookmarks":record.replay_marks}),
    )
}

fn capture_pending(record: &mut crate::recording::Recording) -> Result<()> {
    let process = record.process.as_mut().context("Recorder missing")?;
    ensure!(process.0.try_wait()?.is_none(), "Replay recorder stopped");
    let input = process.0.stdin.as_mut().context("Recorder input missing")?;
    input.write_all(b"save\n")?;
    input.flush()?;
    record.replay_pending = true;
    record.replay_saves += 1;
    record.status["saving"] = json!(true);
    record.status["message"] = json!("북마크 구간을 모으고 있습니다. 간편 녹화는 계속됩니다…");
    Ok(())
}

pub fn captured(shared: &Shared, event: &Value) {
    let mut record = shared.lock().unwrap();
    record.replay_pending = false;
    let result = (|| -> Result<()> {
        let end = project::number(&event["end"])?;
        // Bookmarks can arrive after this snapshot's boundary, including while stop is draining it.
        if record.replay_marks.iter().any(|mark| mark["seconds"].as_f64().is_some_and(|at| at > end)) {
            capture_pending(&mut record)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        record.status["save_error"] = json!(true);
        record.status["auto_laughter"] = json!(false);
        record.status["message"] = json!(format!("마지막 북마크 구간 확보 실패: {error:#}. 클립과 버퍼를 보존합니다."));
    }
}

#[derive(Default)]
struct Gate {
    hits: HashMap<String, (u64, u32)>,
    threshold: f32,
    required: u32,
}
impl Gate {
    fn update(
        &mut self,
        source: &str,
        second: u64,
        score: f32,
        threshold: f32,
        required: u32,
    ) -> bool {
        if self.threshold != threshold || self.required != required {
            self.hits.clear();
            self.threshold = threshold;
            self.required = required;
        }
        let (previous, hits) = self.hits.entry(source.to_owned()).or_default();
        if second <= *previous {
            return false;
        }
        *hits = if score >= threshold {
            if second == *previous + 1 {
                *hits + 1
            } else {
                1
            }
        } else {
            0
        };
        *previous = second;
        *hits == required
    }
}
pub struct Detector {
    model: Yamnet,
    classes: Vec<usize>,
    gate: Gate,
    samples: VecDeque<Value>,
    ends: HashMap<String, f64>,
    rate: u32,
}
impl Detector {
    pub fn load(root: &Path) -> Result<Self> {
        let directory = root.join("native/yamnet/models");
        Ok(Self {
            model: Yamnet::load(&directory)?,
            classes: HashNames::load(&directory.join("yamnet_class_map.csv"))?.laughter,
            gate: Gate::default(),
            samples: VecDeque::new(),
            ends: HashMap::new(),
            rate: 2,
        })
    }
    pub fn detect(
        &mut self,
        tools: &Tools,
        folder: &Path,
        source: &str,
        tick: u64,
        replay: bool,
        threshold: f32,
        hits: u32,
        rate: u32,
    ) -> Result<Vec<(Value, bool)>> {
        ensure!(
            media::valid_audio_source(source) && tick >= 2,
            "Invalid replay audio event"
        );
        ensure!([1, 2, 3, 4, 6, 8, 12, 24].contains(&rate), "Invalid check rate");
        if self.rate != rate {
            self.gate = Gate::default();
            self.rate = rate;
        }
        let end = tick as f64 / 2.0;
        // A slow PC must not fall behind: old audio chunks are deleted and everything queued waits.
        let indices = check_indices(self.ends.get(source).copied().unwrap_or(0.0).max(end - MAX_BACKLOG_SECONDS), end, rate);
        if indices.is_empty() { return Ok(Vec::new()); }
        let first = (indices[0] as f64 / rate as f64 * 16000.0).round() as usize;
        let last = (*indices.last().unwrap() as f64 / rate as f64 * 16000.0).round() as usize;
        let start = first as f64 / 16000.0 - 1.0;
        let length = last - first + 16000;
        let finish = start + length as f64 / 16000.0;
        let temporary = if replay {
            Some(tempfile::NamedTempFile::new_in(folder)?)
        } else {
            None
        };
        let input = if let Some(temporary) = &temporary {
            audio_slice(folder, source, start, finish, temporary.path())?;
            temporary.path().to_path_buf()
        } else {
            folder.join(format!("{source}.f32le"))
        };
        let output = media::command(tools.path("ffmpeg")?)
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "f32le",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-ss",
                &(if replay { 0.0 } else { start }).to_string(),
                "-i",
            ])
            .arg(input)
            .args([
                "-t", &(length as f64 / 16000.0).to_string(), "-ar", "16000", "-ac", "1", "-f", "f32le", "pipe:1",
            ])
            .output()?;
        ensure!(
            output.status.success() && output.stdout.len() / 4 == length,
            "웃음 감지용 오디오를 읽지 못했습니다."
        );
        let audio: Vec<_> = output
            .stdout
            .chunks_exact(4)
            .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
            .collect();
        let mut results = Vec::new();
        let source_number = media::recorded_tracks(folder)?.iter().position(|(track, _)| track == source).context("Unknown audio track")? + 1;
        for index in indices {
            let at = (index as f64 / rate as f64 * 16000.0).round() as usize;
            let window = &audio[at - first..at - first + 16000];
            let rows = self.model.scores(window)?;
            let score = rows.iter()
                .flat_map(|row| self.classes.iter().map(move |index| row[*index]))
                .fold(0.0, f32::max);
            let rms = (window.iter().map(|v| v * v).sum::<f32>() / 16000.0).sqrt();
            let sample = json!({"check_rate":rate,"rms_dbfs":20.0*rms.max(1e-6).log10(),"seconds":at as f64 / 16000.0 - 1.0,"source":format!("audio_{source_number}"),"laughter_score":score});
            self.samples.push_back(sample.clone());
            results.push((sample, self.gate.update(source, index, score, threshold, hits)));
        }
        self.ends.insert(source.to_owned(), end);
        self.samples.retain(|sample| sample["seconds"].as_f64().unwrap() >= end - 311.0);
        Ok(results)
    }
    pub fn samples(&self) -> Vec<Value> {
        self.samples.iter().cloned().collect()
    }
}

// Recorder events arrive twice a second; convert once, then score every requested window.
fn check_indices(previous: f64, end: f64, rate: u32) -> Vec<u64> {
    let first = ((previous * rate as f64 + 1e-8).floor() as u64 + 1).max(rate as u64);
    let last = (end * rate as f64 + 1e-8).floor() as u64;
    (first..=last).collect()
}

fn clip_samples(samples: &[Value], start: f64, end: f64) -> Vec<Value> {
    let mut clipped: Vec<_> = samples
        .iter()
        .filter(|sample| {
            sample["seconds"]
                .as_f64()
                .is_some_and(|at| at >= start && at < end)
        })
        .cloned()
        .map(|mut sample| {
            sample["seconds"] = json!(sample["seconds"].as_f64().unwrap() - start);
            sample
        })
        .collect();
    clipped.sort_by(|a, b| {
        a["seconds"]
            .as_f64()
            .unwrap()
            .total_cmp(&b["seconds"].as_f64().unwrap())
    });
    clipped
}

pub(crate) fn audio_slice(folder: &Path, source: &str, start: f64, end: f64, output: &Path) -> Result<()> {
    let mut cursor = (start * 48000.0).round() as u64 * 8;
    let finish = (end * 48000.0).round() as u64 * 8;
    let mut file = File::create(output)?;
    let mut block = vec![0u8; 1024 * 1024];
    while cursor < finish {
        let index = cursor / CHUNK_BYTES;
        let offset = cursor % CHUNK_BYTES;
        let path = folder.join(format!("{source}-{index}.f32le"));
        let mut input = match File::open(&path) {
            Ok(input) => input,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && finish - cursor <= AUDIO_RATE / 4 =>
            {
                file.write_all(&vec![0; (finish - cursor) as usize])?;
                return Ok(());
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("녹음 조각을 찾을 수 없습니다: {}", path.display()))
            }
        };
        input.seek(SeekFrom::Start(offset))?;
        let count = (CHUNK_BYTES - offset).min(finish - cursor);
        let mut remaining = count;
        while remaining > 0 {
            let size = remaining.min(block.len() as u64) as usize;
            let read = input.read(&mut block[..size])?;
            if read == 0 {
                ensure!(
                    finish - cursor <= AUDIO_RATE / 4,
                    "녹음 데이터가 누락됐습니다."
                );
                file.write_all(&vec![0; (finish - cursor) as usize])?;
                return Ok(());
            }
            file.write_all(&block[..read])?;
            cursor += read as u64;
            remaining -= read as u64;
        }
    }
    Ok(())
}

fn save(
    tools: &Tools,
    buffer: &Path,
    event: &Value,
    previous_end: f64,
    samples: Option<Vec<Value>>,
    progress: &dyn Fn(f64),
) -> Result<Value> {
    let snapshot = dunce::canonicalize(project::text(&event["replay_snapshot"])?)?;
    ensure!(
        snapshot.parent() == Some(dunce::canonicalize(buffer)?.as_path())
            && snapshot
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("save-"),
        "Invalid replay snapshot path"
    );
    let end = project::number(&event["end"])?;
    let first = project::number(&event["start"])?;
    let seconds = crate::recording::replay_seconds(event)?;
    let start = (end - seconds as f64).max(first).max(previous_end);
    ensure!(start >= 0.0 && end > start, "Invalid replay interval");
    let audio_only = event["audio_only"] == true;
    let segments = event["segments"]
        .as_array()
        .context("Missing replay segments")?;
    let mut list = String::new();
    let mut video_start = None;
    for segment in segments {
        let name = project::text(&segment["file"])?;
        ensure!(
            name.starts_with("video-")
                && name.ends_with(".mp4")
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.')),
            "Invalid replay segment"
        );
        let begin = project::number(&segment["start"])?;
        let finish = project::number(&segment["end"])?;
        let duration = finish - begin;
        ensure!(duration > 0.0, "Invalid replay segment duration");
        if finish <= start {
            continue;
        }
        video_start.get_or_insert(begin);
        list.push_str(&format!("file '{name}'\nduration {duration:.7}\n"));
    }
    ensure!(audio_only || !list.is_empty(), "Empty replay snapshot");
    fs::write(snapshot.join("video.txt"), list)?;
    let track_info = media::recorded_tracks(&snapshot)?;
    let tracks: Vec<_> = track_info.iter().map(|(track, _)| track.as_str()).collect();
    for track in &tracks {
        audio_slice(
            &snapshot,
            track,
            start,
            end,
            &snapshot.join(format!("{track}.pcm")),
        )?;
    }
    let temporary = snapshot.join(if audio_only { "output.m4a" } else { "output.mp4" });
    if audio_only {
        let sources: Vec<_> = tracks.iter().map(|track| snapshot.join(format!("{track}.pcm"))).collect();
        tools.save_audio(&sources, &temporary, end - start, progress)?;
    } else {
    let mut args = media::strings(&[
        "-n",
        "-f",
        "concat",
        "-safe",
        "1",
        "-i",
        snapshot.join("video.txt").to_str().unwrap(),
    ]);
    for track in &tracks {
        args.extend(media::strings(&[
            "-f",
            "f32le",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-i",
            snapshot.join(format!("{track}.pcm")).to_str().unwrap(),
        ]));
    }
    if tracks.len() > 1 {
        args.extend(media::strings(&["-filter_complex", &media::audio_mix(tracks.len(), 1)]));
    }
    args.extend(media::strings(&["-map", "0:v:0"]));
    if tracks.len() > 1 {
        args.extend(media::strings(&[
            "-map",
            "[mix]",
            "-metadata:s:a:0",
            "handler_name=AutoRecord Preview Mix",
        ]));
    }
    for index in 0..tracks.len() {
        args.extend(media::strings(&["-map", &format!("{}:a:0", index + 1)]));
    }

    args.extend(media::strings(&[
        "-vf",
        &format!(
            "trim=start={:.7},setpts=PTS-STARTPTS",
            start - video_start.context("Missing replay video")?
        ),
        "-c:v",
        "libx264",
        "-threads",
        "2",
        "-preset",
        "fast",
        "-crf",
        "20",
        "-c:a",
        "aac",
        "-b:a",
        "192k",
        "-t",
        &format!("{:.7}", end - start),
        "-movflags",
        "+faststart",
        temporary.to_str().unwrap(),
    ]));
    media::track_metadata(&mut args, &track_info);
    tools.ffmpeg_progress(&args, end - start, progress)?;
    }

    let info = tools.probe(&temporary)?;
    let duration: f64 = project::text(&info["format"]["duration"])?.parse()?;
    let streams = info["streams"]
        .as_array()
        .context("Missing saved streams")?;
    ensure!(
        duration.is_finite()
            && duration > 0.0
            && (duration - (end - start)).abs() < 0.5
            && (audio_only || streams.iter().any(|s| s["codec_type"] == "video"))
            && streams
                .iter()
                .filter(|s| s["codec_type"] == "audio")
                .count()
                == tracks.len() + usize::from(tracks.len() > 1),
        "저장한 리플레이 영상·오디오 검증에 실패했습니다."
    );
    let video = buffer.join(format!("part-{}.{}", crate::stamp(), if audio_only { "m4a" } else { "mp4" }));
    fs::rename(temporary, &video)?;
    let samples = clip_samples(&samples.unwrap_or_default(), start, end);
    let part = json!({"video":video,"start":start,"end":end,"duration":duration,"samples":samples});
    fs::remove_dir_all(snapshot)?;
    Ok(part)
}

pub fn saved(
    tools: &Tools,
    buffer: &Path,
    shared: &Shared,
    event: Value,
    samples: Option<Vec<Value>>,
) {
    let previous_end = shared
        .lock()
        .unwrap()
        .replay_parts
        .last()
        .and_then(|part| part["end"].as_f64())
        .unwrap_or(0.0);
    // Only a stop shows progress: the share of the clips that were still waiting then.
    let encoding = |fraction: f64| {
        let (stopping, total, left) = {
            let record = shared.lock().unwrap();
            (record.status["busy"] == true, record.status["save_total"].as_u64().unwrap_or(0).max(record.replay_saves as u64), record.replay_saves as u64)
        };
        if stopping && total > 0 {
            let done = (total - left) as f64;
            crate::recording::report(shared, media::percent(5, 70, (done + fraction) / total as f64), &format!("클립 저장 중 {}/{total}", total - left + 1));
        }
    };
    let result = save(tools, buffer, &event, previous_end, samples, &encoding);
    let mut record = shared.lock().unwrap();
    record.replay_saves = record.replay_saves.saturating_sub(1);
    record.status["saving"] = json!(record.replay_saves > 0);
    let result = result.and_then(|part| {
        record.replay_parts.push(part);
        persist(&record)?;
        Ok(())
    });
    match result {
        Ok(()) => {
            record.status["message"] =
                json!("북마크 구간을 모았습니다. 중지하면 하나의 영상으로 합칩니다.")
        }
        Err(error) => {
            record.status["save_error"] = json!(true);
            record.status["auto_laughter"] = json!(false);
            record.status["message"] = json!(format!(
                "클립 저장 실패: {error:#}. 클립과 버퍼를 보존했습니다: {}",
                buffer.display()
            ));
        }
    }
}

// A bookmark the clips do not cover (or one just ahead of the last frame) moves to the closest
// clip edge. It must never fail the save: that once stranded a whole session outside the library.
fn nearest_part(parts: &[Value], at: f64) -> usize {
    let distance = |part: &Value| (part["start"].as_f64().unwrap_or(0.0) - at).max(at - part["end"].as_f64().unwrap_or(0.0)).max(0.0);
    (0..parts.len()).min_by(|a, b| distance(&parts[*a]).total_cmp(&distance(&parts[*b]))).unwrap_or(0)
}

fn assembled_project(
    parts: &[Value],
    marks: &[Value],
    video: &Path,
    threshold: Value,
    hits: Value,
) -> Result<Value> {
    ensure!(!parts.is_empty(), "No collected replay clips");
    let mut offset = 0.0;
    let mut previous_end = None;
    let mut samples = Vec::new();
    let mut bookmarks = Vec::new();
    for part in parts {
        let start = project::number(&part["start"])?;
        let end = project::number(&part["end"])?;
        let duration = project::number(&part["duration"])?;
        ensure!(
            start >= 0.0
                && end > start
                && duration > 0.0
                && previous_end.is_none_or(|previous| start >= previous),
            "Invalid collected replay interval"
        );
        for mut sample in part["samples"]
            .as_array()
            .context("Missing replay scores")?
            .clone()
        {
            sample["seconds"] = json!(offset + project::number(&sample["seconds"])?);
            samples.push(sample);
        }
        previous_end = Some(end);
        offset += duration;
    }
    for mark in marks {
        let at = project::number(&mark["seconds"])?;
        let nearest = nearest_part(parts, at);
        let mut offset = 0.0;
        for part in &parts[..nearest] {
            offset += project::number(&part["duration"])?;
        }
        let part = &parts[nearest];
        let mut mark = mark.clone();
        mark["seconds"] = json!(offset + (at - project::number(&part["start"])?).clamp(0.0, project::number(&part["duration"])?));
        bookmarks.push(mark);
    }
    let clips = project::make_clips(&bookmarks, offset, 8.0, 3.0)?;
    let maximum = samples
        .iter()
        .filter_map(|sample| sample["laughter_score"].as_f64())
        .fold(0.0, f64::max);
    Ok(
        json!({"version":1,"video":video,"audio_only":video.extension().is_some_and(|ext| ext == "m4a"),"duration":offset,"clips":clips,"bookmarks":bookmarks,
        "sample_count":samples.len(),"max_laughter_score":maximum,"samples":samples,
        "padding":{"before":8,"after":3},"detection":{"threshold":threshold,"hits":hits,"hits_are_samples":true,"cooldown":0}}),
    )
}

fn assemble(
    tools: &Tools,
    directory: &Path,
    name: &str,
    folder: &Path,
    parts: &[Value],
    marks: &[Value],
    threshold: Value,
    hits: Value,
    before: f64,
    after: f64,
    progress: &dyn Fn(f64),
) -> Result<std::path::PathBuf> {
    let temporary = tempfile::tempdir_in(folder)?;
    let mut list = String::new();
    for (index, part) in parts.iter().enumerate() {
        let video = dunce::canonicalize(project::text(&part["video"])?)?;
        ensure!(
            video.parent() == Some(dunce::canonicalize(folder)?.as_path()),
            "Invalid replay part path"
        );
        fs::hard_link(video, temporary.path().join(format!("{index}.mp4")))?;
        list.push_str(&format!("file '{index}.mp4'\n"));
    }
    fs::write(temporary.path().join("clips.txt"), list)?;
    let name = crate::available_recording_name(directory, name);
    let video = directory.join(format!("{name}.{}", if parts[0]["video"].as_str().is_some_and(|path| path.ends_with(".m4a")) { "m4a" } else { "mp4" }));
    let project = assembled_project(parts, marks, &video, threshold.clone(), hits)?;
    let project = project::reselect(&project, &json!({"threshold":threshold,"before":before,"after":after}))?;
    project::validate_clips(&project["clips"], project::duration(&project)?)?;
    let output = temporary.path().join("joined.mp4");
    tools.ffmpeg_progress(&media::strings(&[
        "-n",
        "-f",
        "concat",
        "-safe",
        "1",
        "-i",
        temporary.path().join("clips.txt").to_str().unwrap(),
        "-map",
        "0",
        "-c",
        "copy",
        "-movflags",
        "+faststart",
        output.to_str().unwrap(),
    ]), project::duration(&project)?, progress)?;
    let info = tools.probe(&output)?;
    let duration: f64 = project::text(&info["format"]["duration"])?.parse()?;
    let first = tools.probe(Path::new(project::text(&parts[0]["video"])?))?;
    ensure!(
        duration.is_finite()
            && (duration - project::duration(&project)?).abs() < 0.5 + parts.len() as f64 * 0.1
            && info["streams"]
                .as_array()
                .context("Missing assembled streams")?
                .len()
                == first["streams"]
                    .as_array()
                    .context("Missing replay streams")?
                    .len(),
        "Joined replay verification failed; session preserved"
    );
    fs::rename(output, &video)?;
    project::save(&directory.join(format!("{name}.json")), &project)?;
    Ok(video)
}

fn save_separately(directory: &Path, folder: &Path, parts: &[Value], marks: &[Value], threshold: Value, hits: Value, before: f64, after: f64, progress: &dyn Fn(f64)) -> Result<std::path::PathBuf> {
    assembled_project(parts, marks, Path::new("validation.mp4"), threshold.clone(), hits.clone())?;
    let mut last = None;
    for (index, part) in parts.iter().enumerate() {
        let source = dunce::canonicalize(project::text(&part["video"])?)?;
        ensure!(source.parent() == Some(dunce::canonicalize(folder)?.as_path()), "Invalid replay part path");
        let marks: Vec<_> = marks.iter().filter(|mark| nearest_part(parts, mark["seconds"].as_f64().unwrap_or(0.0)) == index).cloned().collect();
        let extension = source.extension().and_then(|ext| ext.to_str()).context("Missing clip extension")?;
        let video = directory.join(format!("{}.{extension}", crate::recording_name(directory)));
        let project = assembled_project(std::slice::from_ref(part), &marks, &video, threshold.clone(), hits.clone())?;
        let project = project::reselect(&project, &json!({"threshold":threshold,"before":before,"after":after}))?;
        // Keep the session's originals until every library project is safely saved.
        fs::hard_link(source, &video)?;
        project::save(&video.with_extension("json"), &project)?;
        last = Some(video);
        progress((index + 1) as f64 / parts.len() as f64);
    }
    last.context("No collected replay clips")
}

pub fn stop(tools: &Tools, directory: &Path, shared: &Shared, name: &str, before: f64, after: f64, auto_export: bool) -> Result<()> {
    let (hotkey, folder) = {
        let mut record = shared.lock().unwrap();
        ensure!(
            record.status["recording"] == true && record.status["replay"] == true,
            "간편 녹화가 켜져 있지 않습니다."
        );
        record.status["busy"] = json!(true);
        record.status["recording"] = json!(false);
        record.status["message"] = json!("녹화를 중지하고 모은 구간을 정리하고 있습니다…");
        record.status["save_total"] = json!(record.replay_saves + usize::from(record.replay_pending));
        (
            record.hotkey.take(),
            record.folder.clone().unwrap(),
        )
    };
    drop(hotkey);
    crate::recording::report(shared, 0, "마지막 구간 확보 중");
    let captured = (|| -> Result<()> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let mut record = shared.lock().unwrap();
            if !record.replay_pending { break; }
            ensure!(
                record.process.as_mut().context("Recorder missing")?.0.try_wait()?.is_none() && std::time::Instant::now() < deadline,
                "마지막 북마크 구간을 확보하지 못했습니다. 버퍼를 보존했습니다: {}",
                folder.display()
            );
            drop(record);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Ok(())
    })();
    let (mut process, reader) = {
        let mut record = shared.lock().unwrap();
        (record.process.take().context("Recorder missing")?, record.reader.take())
    };
    let stopped = (|| -> Result<std::process::ExitStatus> {
        captured?;
        if process.0.try_wait()?.is_none() {
            let input = process.0.stdin.as_mut().context("Recorder input missing")?;
            input.write_all(b"stop\n")?;
            input.flush()?;
        }
        media::wait(&mut process.0, 45)
    })();
    if stopped.is_err() {
        let _ = process.0.kill();
        let _ = process.0.wait();
    }
    crate::recording::report(shared, 5, "남은 클립 저장 중");
    let drained = reader
        .map(|reader| {
            reader
                .join()
                .map_err(|_| anyhow::anyhow!("Replay reader failed"))
        })
        .transpose();
    let result = (|| -> Result<()> {
        let status = stopped?;
        drained?;
        ensure!(
            status.success(),
            "간편 녹화가 중단됐습니다. 버퍼 위치: {}",
            folder.display()
        );
        let (parts, marks, failed, threshold, hits) = {
            let record = shared.lock().unwrap();
            (
                record.replay_parts.clone(),
                record.replay_marks.clone(),
                record.status["save_error"] == true,
                record.status["threshold"].clone(),
                record.status["hits"].clone(),
            )
        };
        let preserved = format!("일부 구간을 저장하지 못했습니다. 원본을 보존했습니다: {}", folder.display());
        ensure!(!parts.is_empty() || (!failed && marks.is_empty()), "{preserved}");
        if !parts.is_empty() {
            let stage = if auto_export { "구간 합치는 중" } else { "라이브러리에 저장 중" };
            crate::recording::report(shared, 70, stage);
            let combined = |f: f64| crate::recording::report(shared, media::percent(70, 99, f), stage);
            shared.lock().unwrap().status["message"] =
                json!(if auto_export { "모아 둔 구간을 하나의 영상으로 합치고 있습니다…" } else { "모은 구간을 각각 라이브러리에 저장하고 있습니다…" });
            let video = if auto_export {
                assemble(tools, directory, name, &folder, &parts, &marks, threshold, hits, before, after, &combined)?
            } else {
                save_separately(directory, &folder, &parts, &marks, threshold, hits, before, after, &combined)?
            };
            shared.lock().unwrap().status["video"] = json!(video);
        }
        // Collected clips are saved above even when another one failed; keep the originals then.
        ensure!(!failed, "{preserved}");
        fs::remove_dir_all(&folder)?;
        Ok(())
    })();
    let mut record = shared.lock().unwrap();
    record.status["busy"] = json!(false);
    record.status["message"] = json!(match &result {
        Ok(_) if record.replay_parts.is_empty() =>
            "간편 녹화를 중지했습니다. 저장할 북마크 구간이 없습니다.".to_owned(),
        Ok(_) if !auto_export => "간편 녹화를 중지했습니다. 모은 구간을 각각 라이브러리에 저장했습니다.".to_owned(),
        Ok(_) =>
            "간편 녹화를 중지했습니다. 북마크 구간을 하나의 영상으로 합쳐 저장했습니다.".to_owned(),
        Err(error) => format!("간편 녹화 중지 오류: {error:#}"),
    });
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn snapshot_queues_late_bookmarks_even_while_stopping() {
        let process = media::command("cmd.exe").args(["/d", "/c", "more"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        let mut record = crate::recording::Recording::default();
        record.process = Some(media::Process(process));
        record.status = json!({"recording":false,"replay":true,"busy":true,"saving":true});
        record.replay_marks = vec![json!({"seconds":53.5388348}), json!({"seconds":56.0090089})];
        record.replay_pending = true;
        record.replay_saves = 1;
        let shared = std::sync::Arc::new(std::sync::Mutex::new(record));
        captured(&shared, &json!({"end":54.4776802}));
        {
            let record = shared.lock().unwrap();
            assert!(record.replay_pending);
            assert_eq!(record.replay_saves, 2);
            assert_ne!(record.status["save_error"], true);
        }
        captured(&shared, &json!({"end":56.1}));
        let record = shared.lock().unwrap();
        assert!(!record.replay_pending);
        assert_eq!(record.replay_saves, 2);
        assert_ne!(record.status["save_error"], true);
    }

    use super::*;
    #[test]
    fn audio_only_replay_saves_joins_exports_and_produces_real_waveform() {
        let tools = Tools { root: Path::new(env!("CARGO_MANIFEST_DIR")).join("../..") };
        let folder = tempfile::tempdir().unwrap();
        let snapshot = folder.path().join("save-0");
        fs::create_dir(&snapshot).unwrap();
        let audio: Vec<u8> = (0..48000 * 2).flat_map(|index| {
            let value = if index < 48000 { 0.0f32 } else { 0.5f32 };
            [value.to_le_bytes(), value.to_le_bytes()].concat()
        }).collect();
        for track in ["desktop", "microphone"] { fs::write(snapshot.join(format!("{track}-0.f32le")), &audio).unwrap(); }
        let event = json!({"replay_snapshot":snapshot,"start":0,"end":2,"segments":[],"replay_seconds":30,"audio_only":true});
        let part = save(&tools, folder.path(), &event, 0.0, Some(vec![]), &|_| {}).unwrap();
        let info = tools.probe(Path::new(part["video"].as_str().unwrap())).unwrap();
        assert_eq!(info["streams"].as_array().unwrap().len(), 3);
        assert!(info["streams"].as_array().unwrap().iter().all(|stream| stream["codec_type"] == "audio"));
        let video = assemble(&tools, folder.path(), "replay", folder.path(), &[part], &[json!({"seconds":1.5,"source":"manual"})], json!(0.12), json!(1), 0.5, 0.2, &|_| {}).unwrap();
        assert_eq!(video.extension().unwrap(), "m4a");
        let project = project::load(&video.with_extension("json")).unwrap();
        assert_eq!(project["audio_only"], true);
        let waveform = tools.waveform(&project).unwrap();
        let peaks = waveform["peaks"].as_array().unwrap();
        assert!(peaks.len() <= 20000);
        assert!(peaks.iter().take(4000).all(|value| value.as_f64().unwrap() < 0.01));
        assert!(peaks.iter().any(|value| value.as_f64().unwrap() > 0.4));
        assert_eq!(tools.preview(&project, &video.with_extension("json")).unwrap(), video);
        let output = tools.export(&project, &video.with_extension("json"), folder.path(), &|_, _| {}).unwrap();
        assert_eq!(output.extension().unwrap(), "m4a");
        let info = tools.probe(&output).unwrap();
        assert_eq!(info["streams"].as_array().unwrap().len(), 1);
        assert_eq!(info["streams"][0]["codec_type"], "audio");
        let length: f64 = info["format"]["duration"].as_str().unwrap().parse().unwrap();
        assert!((length - 0.7).abs() < 0.15);
        assert!(video.is_file());
        let (_, analyzed) = tools.analyze(&video, folder.path(), &[1.5], None, |_, _| {}).unwrap();
        assert_eq!(analyzed["audio_only"], true);
        assert!(analyzed["duration"].as_f64().unwrap() > 1.9);
        let core = crate::Core::new(tools.root.clone(), folder.path().to_path_buf()).unwrap();
        let id = video.with_extension("json").file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(core.dispatch("project_waveform", &json!({"id":id})).unwrap()["busy"], true);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let result = core.dispatch("project_waveform", &json!({"id":id})).unwrap();
            if result["busy"] != true {
                assert_eq!(result, waveform);
                assert_eq!(core.dispatch("project_waveform", &json!({"id":id})).unwrap(), result);
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    #[test]
    fn disabled_auto_export_saves_individual_projects_without_joining() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("session");
        fs::create_dir(&source).unwrap();
        let mut parts = Vec::new();
        for start in [100, 300] {
            let video = source.join(format!("{start}.mp4"));
            fs::write(&video, b"saved clip").unwrap();
            parts.push(json!({"video":video,"start":start,"end":start+30,"duration":30,"samples":[]}));
        }
        let marks = vec![json!({"seconds":125,"source":"manual"}), json!({"seconds":329,"source":"manual"})];
        let last = save_separately(folder.path(), &source, &parts, &marks, json!(0.12), json!(1), 4.0, 2.0, &|_| {}).unwrap();
        let projects: Vec<_> = fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|ext| ext == "json")).collect();
        assert_eq!(projects.len(), 2);
        for path in projects {
            let project = project::load(&path).unwrap();
            assert_eq!(project["duration"], 30.0);
            assert_eq!(project["bookmarks"].as_array().unwrap().len(), 1);
            assert_eq!(project["padding"], json!({"before":4.0,"after":2.0}));
            assert_eq!(fs::read(project["video"].as_str().unwrap()).unwrap(), b"saved clip");
        }
        assert!(last.is_file());
        assert!(parts.iter().all(|part| Path::new(part["video"].as_str().unwrap()).is_file()));
    }

    #[test]
    fn collected_video_preserves_duration_and_uses_custom_padding_for_laughs() {
        let parts = vec![json!({"start":100,"end":220,"duration":120,"samples":[
            {"seconds":30,"source":"audio_1","laughter_score":0.9},
            {"seconds":60,"source":"audio_1","laughter_score":0.8}
        ]})];
        let project = assembled_project(&parts, &[], Path::new("joined.mp4"), json!(0.12), json!(1)).unwrap();
        let edited = project::reselect(&project, &json!({"threshold":0.12,"before":8,"after":5})).unwrap();
        assert_eq!(edited["duration"], 120.0);
        assert_eq!(edited["padding"], json!({"before":8.0,"after":5.0}));
        let selected: Vec<_> = edited["clips"].as_array().unwrap().iter().filter(|clip| clip["selected"] == true).collect();
        assert_eq!(selected.len(), 2);
        assert_eq!(selected[0]["start"], 22.0);
        assert_eq!(selected[0]["end"], 36.0);
        assert_eq!(selected[1]["start"], 52.0);
        project::validate_clips(&edited["clips"], 120.0).unwrap();
    }

    #[test]
    fn cadence_covers_each_grid_once_and_keeps_hits_independent() {
        for rate in [1, 2, 3, 4, 6, 8, 12, 24] {
            let mut indices = Vec::new();
            let mut previous = 0.0;
            for tick in 2..=8 {
                let end = tick as f64 / 2.0;
                indices.extend(check_indices(previous, end, rate));
                previous = end;
            }
            assert_eq!(indices, (rate as u64..=4 * rate as u64).collect::<Vec<_>>());
            let mut gate = Gate::default();
            assert!(!gate.update("desktop", rate as u64, 0.5, 0.12, 2));
            assert!(gate.update("desktop", rate as u64 + 1, 0.5, 0.12, 2));
        }
        assert_eq!(check_indices(1.5, 2.0, 24), (37..=48).collect::<Vec<_>>());
        assert!(check_indices(2.0, 1.5, 24).is_empty());
    }

    #[test]
    fn batched_detector_reads_both_recording_layouts_and_switches_rate() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let tools = Tools { root: root.clone() };
        let folder = tempfile::tempdir().unwrap();
        let audio = vec![0u8; AUDIO_RATE as usize * 3];
        fs::write(folder.path().join("desktop.f32le"), &audio).unwrap();
        fs::write(folder.path().join("microphone-0.f32le"), &audio).unwrap();
        let mut detector = Detector::load(&root).unwrap();
        for (source, replay) in [("desktop", false), ("microphone", true)] {
            assert_eq!(detector.detect(&tools, folder.path(), source, 2, replay, 0.12, 1, 24).unwrap().len(), 1);
            let rows = detector.detect(&tools, folder.path(), source, 3, replay, 0.12, 1, 24).unwrap();
            assert_eq!(rows.len(), 12);
            assert!((rows[8].0["seconds"].as_f64().unwrap() - 0.375).abs() < 1e-8);
            assert!(rows.iter().all(|(_, triggered)| !triggered));
            assert_eq!(detector.detect(&tools, folder.path(), source, 4, replay, 0.12, 2, 3).unwrap().len(), 2);
            assert!(detector.detect(&tools, folder.path(), source, 4, replay, 0.12, 2, 3).unwrap().is_empty());
        }
    }
    #[test]
    fn four_hour_session_keeps_only_collected_intervals_and_rebases_every_bookmark() {
        let parts = vec![
            json!({"start":300,"end":600,"duration":300,"samples":[{"seconds":299,"source":"audio_1","laughter_score":0.8}]}),
            json!({"start":600,"end":660,"duration":60,"samples":[]}),
            json!({"start":1500,"end":1800,"duration":300,"samples":[{"seconds":299,"source":"audio_2","laughter_score":0.7}]}),
            json!({"start":14000,"end":14300,"duration":300,"samples":[]}),
        ];
        let marks: Vec<_> = [598, 620, 640, 659, 1799, 14299]
            .iter()
            .map(|at| json!({"seconds":at,"source":"audio_1"}))
            .collect();
        let project = assembled_project(
            &parts,
            &marks,
            Path::new("joined.mp4"),
            json!(0.12),
            json!(1),
        )
        .unwrap();
        assert_eq!(project["duration"], 960.0);
        let selected: Vec<_> = project["clips"].as_array().unwrap().iter().filter(|clip| clip["selected"] == true).collect();
        assert_eq!(selected.len(), 6);
        assert_eq!(selected[0]["start"], 290.0);
        assert_eq!(selected[0]["end"], 302.0);
        assert_eq!(project["clips"][0]["selected"], false);
        assert_eq!(project["bookmarks"][4]["seconds"], 659.0);
        assert_eq!(project["bookmarks"][5]["seconds"], 959.0);
        assert_eq!(project["samples"][1]["seconds"], 659.0);
        project::validate_clips(&project["clips"], project::duration(&project).unwrap()).unwrap();
        // Real failure: saves fell behind, so bookmarks landed between two collected clips.
        // They move to the nearest clip edge instead of failing the whole session.
        let gap = assembled_project(
            &parts,
            &[json!({"seconds":900}), json!({"seconds":1400})],
            Path::new("joined.mp4"),
            json!(0.12),
            json!(1),
        )
        .unwrap();
        assert_eq!(gap["bookmarks"][0]["seconds"], 360.0);
        assert_eq!(gap["bookmarks"][1]["seconds"], 360.0);
    }

    #[test]
    fn bookmarks_during_a_save_are_persisted_and_queued_instead_of_dropped() {
        let folder = tempfile::tempdir().unwrap();
        let mut record = crate::recording::Recording::default();
        record.folder = Some(folder.path().to_path_buf());
        record.started = Some(std::time::Instant::now() - std::time::Duration::from_secs(120));
        record.replay_pending = true;
        record.replay_saves = 1;
        record.status = json!({"recording":true,"replay":true,"busy":false,"saving":true,"live_samples":[{"source":"audio_2","laughter_score":0.8}]});
        let shared = std::sync::Arc::new(std::sync::Mutex::new(record));
        for reason in ["laughter", "manual", "laughter", "laughter"] {
            request(&shared, reason).unwrap();
        }
        let record = shared.lock().unwrap();
        assert_eq!(record.status["bookmarks"], 4);
        assert!(record.replay_pending);
        let session: Value =
            serde_json::from_slice(&fs::read(folder.path().join("session.json")).unwrap()).unwrap();
        assert_eq!(session["bookmarks"].as_array().unwrap().len(), 4);
        assert_eq!(session["bookmarks"][0]["source"], "audio_2");
        assert_eq!(session["bookmarks"][1]["source"], "manual");
    }

    #[test]
    fn ffmpeg_crops_overlap_and_joins_video_audio_and_bookmarks() {
        let tools = Tools {
            root: Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
        };
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("source.mp4");
        tools
            .ffmpeg(&media::strings(&[
                "-n",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x64:rate=10",
                "-t",
                "3",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                source.to_str().unwrap(),
            ]))
            .unwrap();
        let mut parts = Vec::new();
        for (index, start, previous_end) in [(0, 0.0, 1.5), (1, 60.0, 3.0)] {
            let snapshot = folder.path().join(format!("save-{index}"));
            fs::create_dir(&snapshot).unwrap();
            fs::hard_link(&source, snapshot.join("video-0.mp4")).unwrap();
            fs::write(
                snapshot.join(format!("desktop-{}.f32le", start as u64 / 10)),
                vec![0; AUDIO_RATE as usize * 3],
            )
            .unwrap();
            fs::write(
                snapshot.join(format!("microphone-{}.f32le", start as u64 / 10)),
                vec![0; AUDIO_RATE as usize * 3],
            )
            .unwrap();
            let event = json!({"replay_snapshot":snapshot,"start":start,"end":start+3.0,"replay_seconds":30,"segments":[{"file":"video-0.mp4","start":start,"end":start+3.0}]});
            parts.push(
                save(
                    &tools,
                    folder.path(),
                    &event,
                    previous_end,
                    Some(vec![
                        json!({"seconds":start+2.0,"source":"audio_1","laughter_score":0.5}),
                    ]),
                    &|_| {},
                )
                .unwrap(),
            );
        }
        assert_eq!(parts[0]["start"], 1.5);
        assert!((parts[0]["duration"].as_f64().unwrap() - 1.5).abs() < 0.2);
        let marks = vec![
            json!({"seconds":2.5,"source":"audio_1"}),
            json!({"seconds":62,"source":"manual"}),
        ];
        let video = assemble(
            &tools,
            folder.path(),
            "joined",
            folder.path(),
            &parts,
            &marks,
            json!(0.12),
            json!(1),
            8.0,
            5.0,
            &|_| {},
        )
        .unwrap();
        let info = tools.probe(&video).unwrap();
        assert_eq!(info["streams"].as_array().unwrap().len(), 4);
        let project = project::load(&video.with_extension("json")).unwrap();
        assert_eq!(project["clips"].as_array().unwrap().len(), 1);
        assert_eq!(project["bookmarks"].as_array().unwrap().len(), 3);
        assert_eq!(project["padding"], json!({"before":8.0,"after":5.0}));
        assert!((project["duration"].as_f64().unwrap() - 4.5).abs() < 0.3);
        assert!(parts
            .iter()
            .all(|part| Path::new(part["video"].as_str().unwrap()).is_file()));

        let buffer = folder.path().join("active-session");
        fs::create_dir(&buffer).unwrap();
        for (index, part) in parts.iter_mut().enumerate() {
            let video = buffer.join(format!("part-{index}.mp4"));
            fs::hard_link(part["video"].as_str().unwrap(), &video).unwrap();
            part["video"] = json!(video);
        }
        let mut child = media::command("powershell.exe")
            .args([
                "-NoProfile",
                "-Command",
                "$null = [Console]::ReadLine(); [Console]::WriteLine('finished')",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut record = crate::recording::Recording::default();
        record.folder = Some(buffer.clone());
        record.process = Some(media::Process(child));
        record.replay_parts = vec![parts[0].clone()];
        record.replay_marks = marks;
        record.replay_saves = 1;
        record.status =
            json!({"recording":true,"replay":true,"saving":true,"threshold":0.12,"hits":1});
        let shared = std::sync::Arc::new(std::sync::Mutex::new(record));
        let worker_shared = shared.clone();
        shared.lock().unwrap().reader = Some(std::thread::spawn(move || {
            let mut line = String::new();
            std::io::BufRead::read_line(&mut std::io::BufReader::new(stdout), &mut line).unwrap();
            assert_eq!(line.trim(), "finished");
            let mut record = worker_shared.lock().unwrap();
            record.replay_parts.push(parts[1].clone());
            record.status["saving"] = json!(false);
        }));
        stop(&tools, folder.path(), &shared, "stopped", 8.0, 5.0, true).unwrap();
        assert!(!buffer.exists());
        let record = shared.lock().unwrap();
        assert_eq!(record.status["busy"], false);
        let project = project::load(
            &Path::new(record.status["video"].as_str().unwrap()).with_extension("json"),
        )
        .unwrap();
        assert_eq!(project["bookmarks"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn one_hit_triggers_and_changing_hit_count_resets_streak() {
        let mut gate = Gate::default();
        assert!(gate.update("desktop", 2, 0.5, 0.12, 1));
        assert!(!gate.update("desktop", 3, 0.5, 0.12, 1));
        assert!(!gate.update("desktop", 4, 0.5, 0.12, 3));
        assert!(!gate.update("desktop", 5, 0.5, 0.12, 2));
        assert!(gate.update("desktop", 6, 0.5, 0.12, 2));
    }
    #[test]
    fn changing_threshold_resets_consecutive_hits() {
        let mut gate = Gate::default();
        assert!(!gate.update("desktop", 1, 0.5, 0.8, 2));
        assert!(!gate.update("desktop", 2, 0.5, 0.2, 2));
        assert!(gate.update("desktop", 3, 0.5, 0.2, 2));
    }
    #[test]
    fn saved_scores_are_cropped_rebased_and_keep_both_audio_tracks() {
        let samples = vec![
            json!({"seconds":9.5,"source":"audio_1","laughter_score":0.9}),
            json!({"seconds":11,"source":"audio_2","laughter_score":0.8}),
            json!({"seconds":10.5,"source":"audio_1","laughter_score":0.2}),
            json!({"seconds":310.5,"source":"audio_1","laughter_score":0.9}),
        ];
        let clipped = clip_samples(&samples, 10.5, 310.5);
        assert_eq!(clipped.len(), 2);
        assert_eq!(clipped[0]["seconds"], 0.0);
        assert_eq!(clipped[1]["seconds"], 0.5);
        let graph = project::graph(&json!({"duration":300,"samples":clipped})).unwrap();
        assert_eq!(graph["series"].as_array().unwrap().len(), 2);
        assert_eq!(graph["series"][1]["points"][0], json!([0.5, 0.8]));
    }
    #[test]
    fn separate_laughs_are_bookmarked_without_a_thirty_second_cooldown() {
        let mut gate = Gate::default();
        assert!(!gate.update("microphone", 1, 0.5, 0.12, 2));
        assert!(gate.update("microphone", 2, 0.5, 0.12, 2));
        assert!(!gate.update("microphone", 3, 0.5, 0.12, 2));
        assert!(!gate.update("desktop", 1, 0.5, 0.12, 2));
        assert!(gate.update("desktop", 2, 0.5, 0.12, 2));
        assert!(!gate.update("microphone", 4, 0.0, 0.12, 2));
        assert!(!gate.update("microphone", 5, 0.5, 0.12, 2));
        assert!(gate.update("microphone", 6, 0.5, 0.12, 2));
        assert!(!gate.update("microphone", 6, 0.5, 0.12, 2));
    }
    #[test]
    fn audio_snapshot_crosses_chunk_boundary_at_exact_stereo_frame() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(
            folder.path().join("desktop-0.f32le"),
            vec![1; CHUNK_BYTES as usize],
        )
        .unwrap();
        fs::write(
            folder.path().join("desktop-1.f32le"),
            vec![2; AUDIO_RATE as usize],
        )
        .unwrap();
        let output = folder.path().join("audio.pcm");
        audio_slice(folder.path(), "desktop", 9.5, 10.5, &output).unwrap();
        let bytes = fs::read(output).unwrap();
        assert_eq!(bytes.len(), AUDIO_RATE as usize);
        assert!(bytes[..AUDIO_RATE as usize / 2].iter().all(|b| *b == 1));
        assert!(bytes[AUDIO_RATE as usize / 2..].iter().all(|b| *b == 2));
    }
}
