use crate::project;
use anyhow::{ensure, Context, Result};
use autorecord_yamnet::Yamnet;
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn command(path: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}
pub struct Process(pub Child);
impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}
pub fn wait(child: &mut Child, seconds: u64) -> Result<std::process::ExitStatus> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        ensure!(
            Instant::now() < deadline,
            "프로그램 응답 시간이 초과됐습니다."
        );
        thread::sleep(Duration::from_millis(20));
    }
}
/// Output seconds FFmpeg has written so far, from one `-progress` line.
fn save_export(source: &Path, directory: &Path, title: &str, date: &str, extension: &str) -> Result<PathBuf> {
    let title: String = title.chars().take(80).map(|ch| {
        if ch.is_control() || r#"<>:"/\|?*"#.contains(ch) { '_' } else { ch }
    }).collect();
    let title = title.trim_matches(|ch: char| ch == '.' || ch.is_whitespace());
    let title = if title.is_empty() { "AutoRecord" } else { title };
    // The Videos known folder can be on a different drive from the recording library.
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    std::io::copy(&mut fs::File::open(source)?, staged.as_file_mut())?;
    let base = format!("{title}_{date}");
    for copy in 1.. {
        let suffix = if copy == 1 { String::new() } else { format!("_{copy}") };
        let output = directory.join(format!("{base}{suffix}.{extension}"));
        match staged.persist_noclobber(&output) {
            Ok(_) => return Ok(output),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => staged = error.file,
            Err(error) => return Err(error.error.into()),
        }
    }
    unreachable!()
}

pub fn progress_seconds(line: &str) -> Option<f64> {
    line.strip_prefix("out_time_us=")?.trim().parse::<i64>().ok().map(|us| us.max(0) as f64 / 1e6)
}
/// Percent between `from` and `to` at `fraction` of one step.
pub fn percent(from: u32, to: u32, fraction: f64) -> u32 {
    from + (f64::from(to - from) * if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 }) as u32
}
#[derive(Clone)]
pub struct Tools {
    pub root: PathBuf,
}

pub fn valid_audio_source(source: &str) -> bool {
    matches!(source, "desktop" | "microphone") || source.strip_prefix("output_").is_some_and(|n| n.parse::<usize>().is_ok_and(|i| (1..16).contains(&i)))
}

pub fn recorded_tracks(folder: &Path) -> Result<Vec<(String, String)>> {
    let manifest = folder.join("audio-tracks.json");
    if manifest.is_file() {
        let rows: Value = serde_json::from_slice(&fs::read(manifest)?)?;
        let rows = rows.as_array().context("Invalid audio track manifest")?;
        ensure!(!rows.is_empty() && rows.len() <= 17, "Invalid audio track count");
        let mut tracks = Vec::new();
        for row in rows {
            let track = project::text(&row["track"])?;
            ensure!(valid_audio_source(track) && !tracks.iter().any(|(name, _)| name == track), "Invalid audio track");
            tracks.push((track.to_owned(), project::text(&row["name"])?.to_owned()));
        }
        return Ok(tracks);
    }
    let mut tracks = vec![("desktop".into(), "컴퓨터 소리".into())];
    if fs::read_dir(folder)?.filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().starts_with("microphone")) {
        tracks.push(("microphone".into(), "마이크".into()));
    }
    Ok(tracks)
}

pub fn audio_mix(count: usize, offset: usize) -> String {
    let inputs: String = (offset..offset + count).map(|i| format!("[{i}:a]")).collect();
    format!("{inputs}amix=inputs={count}:duration=longest:normalize=0,alimiter=limit=0.98:level=false[mix]")
}

/// Audio stream numbers of a part whose track name passes `wanted`.
fn part_streams(part: &Value, wanted: impl Fn(&str) -> bool) -> Result<Vec<u64>> {
    part["audio"].as_array().into_iter().flatten()
        .filter(|track| track["name"].as_str().is_some_and(&wanted))
        .map(|track| track["index"].as_u64().filter(|i| *i < 128).context("Invalid audio stream"))
        .collect()
}
/// Filter giving exactly `length` seconds of 48 kHz stereo from input `input`, silent without a stream.
fn audio_chain(input: usize, streams: &[u64], length: f64, label: &str) -> String {
    let source = match streams {
        [] => "anullsrc=r=48000:cl=stereo".into(),
        [one] => format!("[{input}:a:{one}]anull"),
        many => format!("{}amix=inputs={}:duration=longest:normalize=0,alimiter=limit=0.98:level=false", many.iter().map(|i| format!("[{input}:a:{i}]")).collect::<String>(), many.len()),
    };
    format!("{source},aresample=48000,aformat=sample_rates=48000:channel_layouts=stereo,apad,atrim=duration={length},asetpts=PTS-STARTPTS[{label}];")
}

pub fn track_metadata(args: &mut Vec<String>, tracks: &[(String, String)]) {
    for (index, (_, name)) in tracks.iter().enumerate() {
        let index = index + usize::from(tracks.len() > 1);
        args.extend(strings(&[&format!("-metadata:s:a:{index}"), &format!("handler_name={name}")]));
    }
}

pub fn audio_tracks(info: &Value) -> Vec<Value> {
    info["streams"].as_array().into_iter().flatten().filter(|s| s["codec_type"] == "audio").enumerate()
        .filter(|(_, s)| s["tags"]["handler_name"] != "AutoRecord Preview Mix" && s["tags"]["title"] != "AutoRecord Preview Mix")
        .map(|(index, s)| json!({"index":index,"name":s["tags"]["handler_name"].as_str().filter(|s| *s != "SoundHandler").map(str::to_owned).unwrap_or_else(|| format!("오디오 {}", index + 1)),"enabled":true})).collect()
}

impl Tools {
    pub fn save_audio(&self, sources: &[PathBuf], output: &Path, seconds: f64, progress: &dyn Fn(f64)) -> Result<()> {
        ensure!(!sources.is_empty() && sources.len() <= 17, "Invalid audio tracks");
        let mut args = strings(&["-n"]);
        for source in sources {
            args.extend(strings(&["-f", "f32le", "-ar", "48000", "-ac", "2", "-i", source.to_str().context("Invalid audio path")?]));
        }
        if sources.len() > 1 {
            args.extend(strings(&["-filter_complex", &audio_mix(sources.len(), 0), "-map", "[mix]", "-metadata:s:a:0", "handler_name=AutoRecord Preview Mix"]));
        }
        for index in 0..sources.len() { args.extend(strings(&["-map", &format!("{index}:a:0")])); }
        let tracks: Vec<_> = sources.iter().map(|p| (String::new(), p.file_stem().unwrap().to_string_lossy().to_string())).collect();
        let named = sources.first().and_then(|p| p.parent()).map(recorded_tracks).transpose()?.filter(|t| t.len() == sources.len()).unwrap_or(tracks);
        track_metadata(&mut args, &named);
        args.extend(strings(&["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", output.to_str().context("Invalid audio path")?]));
        self.ffmpeg_progress(&args, seconds, progress)
    }

    /// One audio file covering the whole timeline of a joined project. `track` picks one
    /// named track (silence where a recording lacks it); `None` mixes everything.
    /// ponytail: one FFmpeg input per part, so the Windows command line caps this near 100 parts.
    /// Pass the inputs through a concat script if anyone joins that many.
    pub fn timeline_audio(&self, project: &Value, track: Option<&str>, output: &Path) -> Result<()> {
        let parts = project::parts(project);
        let mut args = strings(&["-n"]);
        let mut graph = String::new();
        let mut labels = String::new();
        for (number, part) in parts.iter().enumerate() {
            let from = project::number(&part["in"])?;
            let length = project::number(&part["out"])? - from;
            args.extend(strings(&["-ss", &from.to_string(), "-t", &length.to_string(), "-i", project::text(&part["video"])?]));
            let streams = part_streams(part, |name| track.is_none_or(|wanted| wanted == name))?;
            graph.push_str(&audio_chain(number, &streams, length, &format!("p{number}")));
            labels.push_str(&format!("[p{number}]"));
        }
        graph.push_str(&format!("{labels}concat=n={}:v=0:a=1[timeline]", parts.len()));
        args.extend(strings(&["-filter_complex", &graph, "-map", "[timeline]", "-c:a", "aac", "-b:a", "192k", output.to_str().context("Invalid audio path")?]));
        self.ffmpeg(&args)
    }

    /// Arguments that render one source range of a joined project in the shared export format.
    /// `picture` is the common (width, height, fps); `None` means an audio-only export.
    pub fn piece_args(part: &Value, start: f64, length: f64, picture: Option<(u64, u64, f64)>, enabled: &[&str], output: &str) -> Result<Vec<String>> {
        let mut args = strings(&["-n", "-ss", &start.to_string(), "-t", &length.to_string(), "-i", project::text(&part["video"])?]);
        let mut graph = String::new();
        if let Some((width, height, fps)) = picture {
            if part["audio_only"] == true {
                graph.push_str(&format!("color=c=black:s={width}x{height}:r={fps},format=yuv420p,trim=duration={length}[v];"));
            } else {
                graph.push_str(&format!("[0:v:0]scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps},format=yuv420p,tpad=stop_mode=clone:stop_duration={length},trim=duration={length},setpts=PTS-STARTPTS[v];"));
            }
        }
        // Every piece needs the same streams or the pieces cannot be joined.
        let sound = !enabled.is_empty() || picture.is_none();
        if sound {
            graph.push_str(&audio_chain(0, &part_streams(part, |name| enabled.contains(&name))?, length, "a"));
        }
        args.extend(strings(&["-filter_complex", graph.trim_end_matches(';')]));
        if picture.is_some() {
            args.extend(strings(&["-map", "[v]", "-c:v", "libx264", "-threads", "2", "-preset", "fast", "-crf", "20", "-video_track_timescale", "90000"]));
        }
        if sound {
            args.extend(strings(&["-map", "[a]", "-c:a", "aac", "-b:a", "192k"]));
        }
        args.extend(strings(&["-t", &length.to_string(), output]));
        Ok(args)
    }

    /// Largest picture and highest frame rate among the joined recordings.
    fn picture(&self, parts: &[Value]) -> Result<(u64, u64, f64)> {
        let (mut size, mut fps) = ((0, 0), 0.0f64);
        for part in parts.iter().filter(|part| part["audio_only"] != true) {
            let info = self.probe(Path::new(project::text(&part["video"])?))?;
            let Some(video) = info["streams"].as_array().into_iter().flatten().find(|s| s["codec_type"] == "video") else { continue };
            let (width, height) = (video["width"].as_u64().unwrap_or(0), video["height"].as_u64().unwrap_or(0));
            if width * height > size.0 * size.1 {
                size = (width, height);
            }
            // r_frame_rate is the nominal rate; a screen capture's average drops when nothing moves.
            let rate = video["r_frame_rate"].as_str().and_then(|r| r.split_once('/'))
                .and_then(|(n, d)| Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?));
            fps = fps.max(rate.filter(|r| r.is_finite()).unwrap_or(0.0));
        }
        ensure!(size.0 >= 2 && size.1 >= 2, "영상 크기를 읽지 못했습니다.");
        Ok((size.0 / 2 * 2, size.1 / 2 * 2, if fps >= 1.0 { fps.round().min(60.0) } else { 30.0 }))
    }

    pub fn waveform(&self, project: &Value) -> Result<Value> {
        let duration = project::duration(project)?;
        let folder = tempfile::tempdir()?;
        let mixed = folder.path().join("timeline.m4a");
        let mut project = project.clone();
        if project["parts"].is_array() {
            self.timeline_audio(&project, None, &mixed)?;
            project["video"] = json!(mixed);
        }
        let pcm = folder.path().join("waveform.pcm");
        self.ffmpeg(&strings(&["-n", "-i", project::text(&project["video"])?, "-map", "0:a:0", "-ac", "1", "-ar", "8000", "-f", "f32le", pcm.to_str().unwrap()]))?;
        let count = fs::metadata(&pcm)?.len() / 4;
        let bucket = count.div_ceil(20000).max(1) as usize;
        let mut input = std::io::BufReader::new(File::open(pcm)?);
        let mut peaks = Vec::new();
        let mut bytes = vec![0; bucket * 4];
        let mut remaining = count as usize;
        while remaining > 0 {
            let take = remaining.min(bucket);
            input.read_exact(&mut bytes[..take * 4])?;
            peaks.push(bytes[..take * 4].chunks_exact(4).map(|sample| f32::from_le_bytes(sample.try_into().unwrap()).abs()).filter(|value| value.is_finite()).fold(0.0, f32::max).min(1.0));
            remaining -= take;
        }
        Ok(json!({"duration":duration,"step":bucket as f64 / 8000.0,"peaks":peaks}))
    }
    pub fn path(&self, name: &str) -> Result<PathBuf> {
        let file = self
            .root
            .join("desktop/src-tauri/resources/media")
            .join(format!("{name}.exe"));
        if file.is_file() {
            return Ok(file);
        }
        anyhow::bail!("미디어 도구가 없습니다: {}", file.display())
    }
    pub fn ffmpeg(&self, args: &[String]) -> Result<()> {
        self.ffmpeg_progress(args, 0.0, &|_| {})
    }
    /// Runs FFmpeg and reports how much of an output `seconds` long is written, from 0 to 1.
    pub fn ffmpeg_progress(&self, args: &[String], seconds: f64, progress: &dyn Fn(f64)) -> Result<()> {
        let mut args = args.to_vec();
        // The bundled FFmpeg's default AAC coder (nmr) can spin for hours on some audio at 192k,
        // which left saves, previews and exports hanging. The option goes right after each codec.
        for at in (0..args.len()).rev() {
            if args[at] == "aac" {
                args.splice(at + 1..at + 1, strings(&["-aac_coder", "fast"]));
            }
        }
        // Errors go to a file so a full pipe cannot stall FFmpeg while its progress is read.
        let mut errors = tempfile::tempfile()?;
        let mut child = Process(
            command(self.path("ffmpeg")?)
                .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-nostats", "-progress", "pipe:1"])
                .args(&args)
                .stdout(Stdio::piped())
                .stderr(Stdio::from(errors.try_clone()?))
                .spawn()?,
        );
        for line in BufReader::new(child.0.stdout.take().context("FFmpeg output missing")?).lines() {
            if let Some(done) = progress_seconds(&line?) {
                if seconds > 0.0 {
                    progress((done / seconds).min(1.0));
                }
            }
        }
        let status = child.0.wait()?;
        errors.rewind()?;
        let mut stderr = Vec::new();
        errors.read_to_end(&mut stderr)?;
        ensure!(
            status.success(),
            "FFmpeg: {}",
            String::from_utf8_lossy(&stderr)
                .chars()
                .rev()
                .take(3000)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        );
        Ok(())
    }
    pub fn probe(&self, video: &Path) -> Result<Value> {
        let mut child = Process(
            command(self.path("ffprobe")?)
                .args([
                    "-v",
                    "error",
                    "-show_format",
                    "-show_streams",
                    "-of",
                    "json",
                ])
                .arg(video)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?,
        );
        // Drain pipes while waiting so unusually detailed metadata cannot fill the pipe.
        let mut stdout = child.0.stdout.take().unwrap();
        let mut stderr = child.0.stderr.take().unwrap();
        let out = thread::spawn(move || {
            let mut data = Vec::new();
            stdout.read_to_end(&mut data).map(|_| data)
        });
        let err = thread::spawn(move || {
            let mut data = Vec::new();
            stderr.read_to_end(&mut data).map(|_| data)
        });
        let status = wait(&mut child.0, 30)?;
        let data = out
            .join()
            .map_err(|_| anyhow::anyhow!("Probe reader failed"))??;
        let errors = err
            .join()
            .map_err(|_| anyhow::anyhow!("Probe reader failed"))??;
        ensure!(
            status.success(),
            "영상 정보를 읽지 못했습니다: {}",
            String::from_utf8_lossy(&errors)
        );
        Ok(serde_json::from_slice(&data)?)
    }
    pub fn export(&self, project: &Value, path: &Path, directory: &Path, progress: &dyn Fn(u32, String)) -> Result<PathBuf> {
        project::validate_clips(&project["clips"], project::duration(project)?)?;
        let selected: Vec<_> = project["clips"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["selected"] == true)
            .collect();
        ensure!(
            !selected.is_empty(),
            "선택된 클립이 없습니다. 원본은 보존됩니다."
        );
        let audio_only = project["audio_only"] == true;
        let mut total = 0.0;
        for clip in &selected {
            total += project::number(&clip["end"])? - project::number(&clip["start"])?;
        }
        let audio_args = crate::audio::export_args(project)?;
        let extension = if audio_only { "m4a" } else { "mp4" };
        let temporary = tempfile::tempdir_in(path.parent().unwrap())?;
        let mut count = selected.len();
        if project["parts"].is_array() {
            let parts = project::parts(project);
            let picture = if audio_only { None } else { Some(self.picture(&parts)?) };
            let enabled: Vec<_> = project["audio_tracks"].as_array().into_iter().flatten()
                .filter(|track| track["enabled"] != false).filter_map(|track| track["name"].as_str()).collect();
            let mut pieces = Vec::new();
            for clip in &selected {
                // A clip that crosses two recordings becomes one piece from each.
                pieces.extend(project::pieces(&parts, project::number(&clip["start"])?, project::number(&clip["end"])?)?);
            }
            count = pieces.len();
            let mut done = 0.0;
            for (index, (part, start, length)) in pieces.into_iter().enumerate() {
                let piece = temporary.path().join(format!("{index}.{extension}"));
                let args = Self::piece_args(&parts[part], start, length, picture, &enabled, piece.to_str().context("Invalid path")?)?;
                self.ffmpeg_progress(&args, length, &|f| progress(percent(0, 97, (done + f * length) / total), format!("구간 {}/{count} 만드는 중", index + 1)))?;
                done += length;
            }
        } else {
        let mut done = 0.0;
        for (index, clip) in selected.iter().enumerate() {
            let length = project::number(&clip["end"])? - project::number(&clip["start"])?;
            let report = |f: f64| progress(percent(0, 97, (done + f * length) / total), format!("클립 {}/{count} 만드는 중", index + 1));
            if audio_only {
                let mut args = strings(&["-n", "-ss", &project::number(&clip["start"])?.to_string(), "-i", project::text(&project["video"])?, "-t", &(project::number(&clip["end"])?-project::number(&clip["start"])?).to_string(), "-vn"]);
                if audio_args == strings(&["-an"]) {
                    args = strings(&["-n", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", &(project::number(&clip["end"])?-project::number(&clip["start"])?).to_string()]);
                } else { args.extend(audio_args.clone()); }
                args.extend(strings(&["-c:a", "aac", "-b:a", "192k", temporary.path().join(format!("{index}.m4a")).to_str().context("Invalid path")?]));
                self.ffmpeg_progress(&args, length, &report)?;
            } else {
            let mut args = strings(&[
                "-n",
                "-ss",
                &project::number(&clip["start"])?.to_string(),
                "-i",
                project::text(&project["video"])?,
                "-t",
                &(project::number(&clip["end"])? - project::number(&clip["start"])?).to_string(),
                "-map",
                "0:v:0",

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
                "-avoid_negative_ts",
                "make_zero",
                temporary
                    .path()
                    .join(format!("{index}.mp4"))
                    .to_str()
                    .context("Invalid path")?,
            ]);
            let output = args.pop().unwrap();
            args.extend(audio_args.clone());
            args.push(output);
            self.ffmpeg_progress(&args, length, &report)?;
            }
            done += length;
        }
        }
        let list = (0..count)
            .map(|i| format!("file '{i}.{extension}'\n"))
            .collect::<String>();
        let list_path = temporary.path().join("clips.txt");
        fs::write(&list_path, list)?;
        let assembled = temporary.path().join(format!("edited.{extension}"));
        progress(97, "클립 합치는 중".into());
        self.ffmpeg_progress(&strings(&[
            "-n",
            "-f",
            "concat",
            "-safe",
            "1",
            "-i",
            list_path.to_str().unwrap(),
            "-map",
            "0",
            "-c",
            "copy",
            "-movflags",
            "+faststart",
            assembled.to_str().unwrap(),
        ]), total, &|f| progress(percent(97, 99, f), "클립 합치는 중".into()))?;
        progress(99, "내보낸 파일 저장 중".into());
        let title = project["title"].as_str().or_else(|| path.file_stem()?.to_str()).unwrap_or("");
        let date = chrono::Local::now().format("%Y%m%d-%H%M").to_string();
        let output = save_export(&assembled, directory, title, &date, extension)?;
        progress(100, "저장 완료".into());
        Ok(output)
    }
    /// Browser-playable media for each part, in timeline order.
    pub fn previews(&self, project: &Value, path: &Path) -> Result<Vec<PathBuf>> {
        if !project["parts"].is_array() {
            return Ok(vec![self.preview(project, path)?]);
        }
        project::parts(project).iter().map(|part| {
            use std::hash::{Hash, Hasher};
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            project::text(&part["video"])?.hash(&mut hash);
            // `preview` replaces the last extension, leaving one cache file per source.
            self.preview(part, &path.with_extension(format!("{:x}.source", hash.finish())))
        }).collect()
    }
    pub fn preview(&self, project: &Value, path: &Path) -> Result<PathBuf> {
        let video = PathBuf::from(project::text(&project["video"])?);
        if project["audio_only"] == true {
            if video.extension().is_some_and(|ext| ext == "m4a") { return Ok(video); }
            let preview = path.with_extension("preview.m4a");
            if !preview.is_file() {
                let folder = tempfile::tempdir_in(path.parent().unwrap())?;
                let output = folder.path().join("preview.m4a");
                self.ffmpeg(&strings(&["-n", "-i", video.to_str().context("Invalid path")?, "-vn", "-map", "0:a:0", "-c:a", "aac", "-b:a", "192k", output.to_str().unwrap()]))?;
                fs::rename(output, &preview)?;
            }
            return Ok(preview);
        }
        if [Some("mp4"), Some("webm")].contains(&video.extension().and_then(|v| v.to_str())) {
            return Ok(video);
        }
        let preview = path.with_extension("preview.mp4");
        if !preview.is_file() {
            let folder = tempfile::tempdir_in(path.parent().unwrap())?;
            let output = folder.path().join("preview.mp4");
            let info = self.probe(&video)?;
            let streams = info["streams"].as_array().context("Missing streams")?;
            let compatible_video = streams
                .iter()
                .find(|s| s["codec_type"] == "video")
                .is_some_and(|s| s["codec_name"] == "h264");
            let compatible_audio = streams
                .iter()
                .find(|s| s["codec_type"] == "audio")
                .is_none_or(|s| s["codec_name"] == "aac" || s["codec_name"] == "mp3");
            if compatible_video && compatible_audio {
                // H.264/AAC MKV previews only need a container change, not a full encode.
                self.ffmpeg(&strings(&[
                    "-n",
                    "-i",
                    video.to_str().unwrap(),
                    "-map",
                    "0:v:0",
                    "-map",
                    "0:a:0?",
                    "-c",
                    "copy",
                    "-movflags",
                    "+faststart",
                    output.to_str().unwrap(),
                ]))?;
            } else {
                self.ffmpeg(&strings(&[
                    "-n",
                    "-i",
                    video.to_str().unwrap(),
                    "-map",
                    "0:v:0",
                    "-map",
                    "0:a:0?",
                    "-c:v",
                    "libx264",
                    "-threads",
                    "2",
                    "-preset",
                    "ultrafast",
                    "-crf",
                    "25",
                    "-c:a",
                    "aac",
                    "-movflags",
                    "+faststart",
                    output.to_str().unwrap(),
                ]))?;
            }
            fs::rename(output, &preview)?;
        }
        Ok(preview)
    }
    pub fn analyze(
        &self,
        video: &Path,
        directory: &Path,
        manual: &[f64],
        name: Option<&str>,
        progress: impl Fn(u32, String),
    ) -> Result<(PathBuf, Value)> {
        ensure!(
            project::valid_video(video),
            "분석할 영상 파일을 확인하세요."
        );
        let info = self.probe(video)?;
        let duration = info["format"]["duration"]
            .as_str()
            .context("Missing duration")?
            .parse::<f64>()?;
        ensure!(
            duration.is_finite() && duration > 0.0,
            "Invalid recording duration"
        );
        ensure!(
            manual
                .iter()
                .all(|at| at.is_finite() && *at >= 0.0 && *at <= duration),
            "Invalid manual bookmark time"
        );
        let streams = info["streams"].as_array().context("Missing streams")?;
        let tracks: Vec<_> = streams
            .iter()
            .filter(|stream| {
                stream["codec_type"] == "audio"
                    && stream["tags"]["handler_name"] != "AutoRecord Preview Mix"
                    && stream["tags"]["title"] != "AutoRecord Preview Mix"
            })
            .collect();
        ensure!(
            !tracks.is_empty()
                && tracks.len() <= 64,
            "영상과 오디오 트랙이 모두 필요합니다."
        );
        progress(0, "웃음 분석 모델을 준비하는 중…".into());
        let model_dir = self.root.join("native/yamnet/models");
        let mut model = Yamnet::load(&model_dir)?;
        let names = HashNames::load(&model_dir.join("yamnet_class_map.csv"))?;
        let mut samples = Vec::new();
        for (number, track) in tracks.iter().enumerate() {
            let channels = track["channels"]
                .as_u64()
                .context("Missing channel count")? as usize;
            ensure!(
                (1..=64).contains(&channels),
                "Unsupported audio channel count"
            );
            let mut errors = tempfile::tempfile_in(directory)?;
            let mut decoder = Process(
                command(self.path("ffmpeg")?)
                    .args(["-v", "error", "-nostdin", "-copyts", "-start_at_zero", "-i"])
                    .arg(video)
                    .args([
                        "-map",
                        &format!("0:{}", track["index"]),
                        "-vn",
                        "-af",
                        "aresample=16000:async=1:first_pts=0",
                        "-ar",
                        "16000",
                        "-c:a",
                        "pcm_f32le",
                        "-f",
                        "f32le",
                        "pipe:1",
                    ])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::from(errors.try_clone()?))
                    .spawn()?,
            );
            let mut input = decoder.0.stdout.take().unwrap();
            let first = read_frames(&mut input, 16000, channels)?;
            ensure!(!first.is_empty(), "오디오 데이터가 없습니다.");
            let mut last = first.len() < 16000;
            let mut window = vec![0.0f32; 16000];
            window[..first.len()].copy_from_slice(&first);
            let mut at = 0.0;
            let mut bounded = false;
            loop {
                if at >= duration {
                    bounded = true;
                    break;
                }
                let rows = model.scores(&window)?;
                let peaks: Vec<f32> = (0..521)
                    .map(|i| rows.iter().map(|r| r[i]).fold(0.0, f32::max))
                    .collect();
                let score = names.laughter.iter().map(|i| peaks[*i]).fold(0.0, f32::max);
                let mut top: Vec<_> = (0..521).collect();
                top.sort_by(|a, b| peaks[*b].total_cmp(&peaks[*a]));
                let rms = (window.iter().map(|v| v * v).sum::<f32>() / 16000.0).sqrt();
                let peak = window.iter().map(|v| v.abs()).fold(0.0, f32::max);
                samples.push(json!({"seconds":at,"source":format!("audio_{}",number+1),"laughter_score":score,
                    "suitability_score":(score as f64*1000.0).round()/10.0,"rms_dbfs":20.0*rms.max(1e-6).log10(),"peak_dbfs":20.0*peak.max(1e-6).log10(),
                    "top_sounds":top[..3].iter().map(|i|json!({"label":names.names[*i],"score":peaks[*i]})).collect::<Vec<_>>()}));
                progress(
                    ((100.0 * (number as f64 + ((at + 1.0) / duration).min(1.0))
                        / tracks.len() as f64) as u32)
                        .min(99),
                    format!(
                        "오디오 {}/{} · {:.1}/{:.1}초 분석 중",
                        number + 1,
                        tracks.len(),
                        at,
                        duration
                    ),
                );
                if last {
                    break;
                }
                let next = read_frames(&mut input, 8000, channels)?;
                if next.is_empty() {
                    break;
                }
                window.copy_within(8000..16000, 0);
                window[8000..].fill(0.0);
                window[8000..8000 + next.len()].copy_from_slice(&next);
                last = next.len() < 8000;
                at += 0.5;
            }
            drop(input);
            if bounded {
                let _ = decoder.0.kill();
            }
            let status = wait(&mut decoder.0, 30)?;
            if !bounded && !status.success() {
                errors.rewind()?;
                let mut message = String::new();
                errors.read_to_string(&mut message)?;
                anyhow::bail!("오디오 분석 실패: {message}");
            }
        }
        samples.sort_by(|a, b| {
            a["seconds"]
                .as_f64()
                .unwrap()
                .total_cmp(&b["seconds"].as_f64().unwrap())
        });
        let detection = json!({"threshold":0.12,"hits":1,"cooldown":10});
        let (mut marks, mut windows) = project::select(&json!(samples), &detection)?;
        let manual: Vec<Value> = manual
            .iter()
            .map(|at| json!({"seconds":at,"source":"manual","laughter_score":null}))
            .collect();
        marks.extend(manual.clone());
        windows.extend(manual);
        marks.sort_by(|a, b| {
            a["seconds"]
                .as_f64()
                .unwrap()
                .total_cmp(&b["seconds"].as_f64().unwrap())
        });
        let name = match name {
            Some(name) => crate::available_recording_name(directory, name),
            None => crate::recording_name(directory),
        };
        let path = directory.join(format!("{name}.json"));
        let project = json!({"version":1,"video":video,"audio_only":!streams.iter().any(|stream| stream["codec_type"] == "video"),"duration":duration,"bookmarks":marks,"samples":samples,
            "score_basis":"laughter-family maximum; heuristic, not calibrated preference","padding":{"before":8,"after":3},"detection":detection,
            "clips":project::make_clips(&windows,duration,8.0,3.0)?,"sample_count":samples.len(),
            "max_laughter_score":samples.iter().filter_map(|s|s["laughter_score"].as_f64()).fold(0.0,f64::max)});
        let mut csv = File::options()
            .write(true)
            .create_new(true)
            .open(path.with_extension("csv"))?;
        csv.write_all(b"\xef\xbb\xbf")?;
        let mut csv = csv::Writer::from_writer(csv);
        csv.write_record([
            "timecode",
            "seconds",
            "source",
            "laughter_score",
            "suitability_score",
            "rms_dbfs",
            "peak_dbfs",
            "top_sounds",
        ])?;
        for mark in &marks {
            csv.write_record([
                crate::timecode(project::number(&mark["seconds"])?),
                mark["seconds"].to_string(),
                project::text(&mark["source"])?.to_owned(),
                field(mark, "laughter_score"),
                field(mark, "suitability_score"),
                field(mark, "rms_dbfs"),
                field(mark, "peak_dbfs"),
                mark.get("top_sounds").unwrap_or(&json!([])).to_string(),
            ])?;
        }
        csv.flush()?;
        project::save(&path, &project)?;
        Ok((path, project))
    }
}
fn field(value: &Value, key: &str) -> String {
    if value[key].is_null() {
        String::new()
    } else {
        value[key].to_string()
    }
}
pub fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| s.to_string()).collect()
}
pub fn read_frames(input: &mut impl Read, frames: usize, channels: usize) -> Result<Vec<f32>> {
    let mut bytes = Vec::new();
    input
        .take((frames * channels * 4) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() % (channels * 4) == 0,
        "Decoded audio ended inside a sample"
    );
    let mut audio = Vec::with_capacity(bytes.len() / channels / 4);
    for frame in bytes.chunks_exact(channels * 4) {
        let mut sum = 0.0f32;
        for sample in frame.chunks_exact(4) {
            let value = f32::from_le_bytes(sample.try_into().unwrap());
            ensure!(value.is_finite(), "Invalid decoded audio");
            sum += value;
        }
        audio.push(sum / channels as f32);
    }
    Ok(audio)
}
pub(crate) struct HashNames {
    names: Vec<String>,
    pub(crate) laughter: Vec<usize>,
}
impl HashNames {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let mut names = vec![String::new(); 521];
        for row in csv::Reader::from_path(path)?.records() {
            let row = row?;
            let index: usize = row[0].parse()?;
            ensure!(index < 521, "Invalid class index");
            names[index] = row[2].to_owned();
        }
        let laughter: Vec<_> = names
            .iter()
            .enumerate()
            .filter(|(_, name)| {
                [
                    "Laughter",
                    "Baby laughter",
                    "Giggle",
                    "Snicker",
                    "Belly laugh",
                    "Chuckle, chortle",
                ]
                .contains(&name.as_str())
            })
            .map(|(index, _)| index)
            .collect();
        ensure!(laughter.len() == 6, "YAMNet laughter classes missing");
        Ok(Self { names, laughter })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn progress_lines_and_percent_stay_in_range() {
        assert_eq!(progress_seconds("out_time_us=1500000"), Some(1.5));
        assert_eq!(progress_seconds("out_time_us=-23220"), Some(0.0));
        for line in ["out_time_us=N/A", "out_time=00:00:01.5", "progress=end"] {
            assert_eq!(progress_seconds(line), None);
        }
        assert_eq!([-1.0, 0.0, 0.5, 2.0, f64::NAN].map(|f| percent(50, 99, f)), [50, 50, 74, 99, 50]);
    }

    #[test]
    fn saving_progress_never_moves_backwards_or_reaches_done_early() {
        let shared = crate::recording::Shared::default();
        let read = || shared.lock().unwrap().status["progress"].clone();
        crate::recording::report(&shared, 40, "a");
        crate::recording::report(&shared, 10, "b");
        assert_eq!(read(), 40);
        assert_eq!(shared.lock().unwrap().status["stage"], "b");
        crate::recording::report(&shared, 250, "c");
        assert_eq!(read(), 99);
    }

    #[test]
    fn joined_export_progress_covers_the_whole_timeline_once() {
        let tools = Tools { root: Path::new(env!("CARGO_MANIFEST_DIR")).join("../..") };
        let folder = tempfile::tempdir().unwrap();
        let mut parts = Vec::new();
        for (index, seconds) in [4, 2].into_iter().enumerate() {
            let video = folder.path().join(format!("{index}.mp4"));
            tools.ffmpeg(&strings(&["-n", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=30", "-t", &seconds.to_string(), "-c:v", "libx264", "-pix_fmt", "yuv420p", video.to_str().unwrap()])).unwrap();
            parts.push(json!({"part_id":index.to_string(),"title":"t","video":video,"start":([0, 4][index]),"in":0,"out":seconds,"audio":[],"audio_only":false}));
        }
        let project = json!({"video":parts[0]["video"],"duration":6,"parts":parts,"audio_tracks":[],"clips":[{"start":0,"end":6,"selected":true}]});
        let seen = RefCell::new(Vec::new());
        tools.export(&project, &folder.path().join("joined.json"), folder.path(), &|percent, stage| seen.borrow_mut().push((percent, stage))).unwrap();
        let seen = seen.into_inner();
        assert!(seen.windows(2).all(|pair| pair[0].0 <= pair[1].0), "{seen:?}");
        assert_eq!(seen.last().unwrap().0, 100);
        // Two thirds of the timeline is the first recording, so its piece ends near 64%.
        let first = seen.iter().filter(|(_, stage)| stage.starts_with("구간 1/2")).map(|row| row.0).max().unwrap();
        assert!((55..=65).contains(&first), "{seen:?}");
    }
}
