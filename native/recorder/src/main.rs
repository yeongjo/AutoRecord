use anyhow::{anyhow, ensure, Context, Result};
mod audio_encoder;
mod audio_devices;
mod volume;
mod sources;
mod replay;
use audio_encoder::{write_audio, AudioEncoder};
use std::{
    collections::VecDeque,
    fs::OpenOptions,
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
use windows_capture::{
    capture::{Context as CaptureContext, GraphicsCaptureApiHandler},
    encoder::{
        AudioSettingsBuilder, ContainerSettingsBuilder, ContainerSettingsSubType, VideoEncoder,
        VideoSettingsBuilder, VideoSettingsSubType,
    },
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    monitor::Monitor,
    window::Window,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
};

type CaptureError = Box<dyn std::error::Error + Send + Sync>;
static PREVIEW_INTERVAL_MS: AtomicU64 = AtomicU64::new(2000);

type Clock = Arc<OnceLock<Instant>>;

struct Capture {
    encoder: Option<VideoEncoder>,
    last_preview: Option<Instant>,
    clock: Clock,
    ready: Option<mpsc::Sender<()>>,
    replay: Option<ReplayVideo>,
}

impl GraphicsCaptureApiHandler for Capture {
    type Flags = (PathBuf, u32, u32, u32, Clock, mpsc::Sender<()>, Option<replay::Shared>);
    type Error = CaptureError;
    fn new(ctx: CaptureContext<Self::Flags>) -> std::result::Result<Self, Self::Error> {
        let (path, width, height, fps, clock, ready, replay) = ctx.flags;
        let path = replay.as_ref().map(|state| state.lock().unwrap().folder.join("video-0.mp4")).unwrap_or(path);
        let encoder = video_encoder(path, width, height, fps)?;
        Ok(Self {
            encoder: Some(encoder),
            last_preview: None,
            clock,
            ready: Some(ready),
            replay: replay.map(|buffer| ReplayVideo::new(buffer, width, height, fps)),
        })
    }
    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _: InternalCaptureControl,
    ) -> std::result::Result<(), Self::Error> {
        self.clock.get_or_init(Instant::now);
        if let Some(replay) = &mut self.replay {
            let timestamp = frame.timestamp()?.Duration;
            let seconds = (timestamp - *replay.origin.get_or_insert(timestamp)) as f64 / 10_000_000.0;
            let requested = replay.requested.load(Ordering::Relaxed);
            if seconds > replay.start && (seconds - replay.start >= replay::CHUNK_SECONDS as f64 || requested) {
                match replay.prepared.try_recv() {
                    Ok(next) => {
                        let requested = replay.requested.swap(false, Ordering::Relaxed);
                        // The boundary frame gives the encoder the duration of a static-screen tail.
                        self.encoder.as_mut().unwrap().send_frame(frame)?;
                        let encoder = self.encoder.replace(next).unwrap();
                        replay.finishing.as_ref().unwrap().send((encoder, replay.index, replay.start, seconds, requested))
                            .map_err(|_| "Replay encoder worker stopped")?;
                        replay.index += 1;
                        replay.start = seconds;
                    }
                    // Keep recording until the next encoder is ready; never wait in the capture callback.
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => return Err("Replay encoder worker stopped".into()),
                }
            }
        }
        self.encoder
            .as_mut()
            .ok_or("Encoder is closed")?
            .send_frame(frame)?;
        if self.last_preview.is_none_or(|last| last.elapsed() >= Duration::from_millis(PREVIEW_INTERVAL_MS.load(Ordering::Relaxed))) {
            self.last_preview = Some(Instant::now());
            // Preview failure must not interrupt video encoding.
            if let Ok(image) = sources::frame_preview(frame) {
                println!("{}", serde_json::json!({"preview": image, "preview_seconds": self.clock.get().unwrap().elapsed().as_secs_f64()}));
            }
        }
        if let Some(ready) = self.ready.take() {
            let _ = ready.send(());
        }
        Ok(())
    }
}

struct ReplayVideo {
    requested: Arc<AtomicBool>,
    prepared: mpsc::Receiver<VideoEncoder>,
    finishing: Option<mpsc::Sender<(VideoEncoder, u64, f64, f64, bool)>>,
    worker: Option<thread::JoinHandle<Result<()>>>,
    index: u64,
    start: f64,
    origin: Option<i64>,
}
impl ReplayVideo {
    fn new(buffer: replay::Shared, width: u32, height: u32, fps: u32) -> Self {
        let requested = buffer.lock().unwrap().requested.clone();
        let (ready, prepared) = mpsc::channel();
        let (finishing, jobs) = mpsc::channel::<(VideoEncoder, u64, f64, f64, bool)>();
        let shared = buffer.clone();
        let worker = thread::spawn(move || -> Result<()> {
            wasapi::initialize_mta().ok()?;
            let folder = shared.lock().unwrap().folder.clone();
            let mut index = 1;
            loop {
                let next = video_encoder(folder.join(format!("video-{index}.mp4")), width, height, fps)?;
                if ready.send(next).is_err() { break; }
                let Ok((encoder, completed, start, end, requested)) = jobs.recv() else { break; };
                encoder.finish()?;
                let event = {
                    let mut buffer = shared.lock().unwrap();
                    buffer.complete(completed, start, end)?;
                    if requested { Some(buffer.snapshot()?) } else { None }
                };
                if let Some(event) = event {
                    println!("{event}");
                    io::stdout().flush()?;
                }
                index += 1;
            }
            Ok(())
        });
        Self { requested, prepared, finishing: Some(finishing), worker: Some(worker), index: 0, start: 0.0, origin: None }
    }
    fn finish(&mut self) -> Result<()> {
        self.finishing.take();
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| anyhow!("Replay encoder worker panicked"))??;
        }
        Ok(())
    }
}
impl Drop for ReplayVideo {
    fn drop(&mut self) {
        if let Err(error) = self.finish() { eprintln!("Replay encoder: {error:#}"); }
    }
}
fn window_resolution(source_width: u32, source_height: u32) -> (u32, u32) {
    (source_width / 2 * 2, source_height / 2 * 2)
}

#[cfg(test)]
mod resolution_tests {
    // Regression: 1080p recording of a larger screen must shrink all of it, not crop the top-left.
    #[test]
    fn scaling_keeps_the_whole_screen() {
        use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::*};
        use windows_capture::{d3d11::create_d3d_device, scale::{fit, Scaler}};
        let (device, context) = create_d3d_device().unwrap();
        for ((sw, sh), (tw, th)) in [((2560u32, 1440u32), (1920u32, 1080u32)), ((2560, 1600), (1920, 1080)), ((1280, 720), (1920, 1080))] {
            // Blue screen with a red bottom-right quarter.
            let pixels: Vec<u8> = (0..sw * sh).flat_map(|i| if i % sw >= sw / 2 && i / sw >= sh / 2 { [0, 0, 255, 255] } else { [255, 0, 0, 255] }).collect();
            let mut desc = D3D11_TEXTURE2D_DESC { Width: sw, Height: sh, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32, CPUAccessFlags: 0, MiscFlags: 0 };
            let data = D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: sw * 4, SysMemSlicePitch: 0 };
            let (mut source, mut target, mut staging) = (None, None, None);
            unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut source)).unwrap(); }
            (desc.Width, desc.Height) = (tw, th);
            unsafe { device.CreateTexture2D(&desc, None, Some(&mut target)).unwrap(); }
            (desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging)).unwrap(); }
            let (source, target, staging) = (source.unwrap(), target.unwrap(), staging.unwrap());
            Scaler::new(&device, &context, (sw, sh), (tw, th)).unwrap().blit(&source, &target).unwrap();
            let area = fit((sw, sh), (tw, th));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe { context.CopyResource(&staging, &target); context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap(); }
            let pixel = |x: i32, y: i32| unsafe { *mapped.pData.cast::<u8>().add(y as usize * mapped.RowPitch as usize + x as usize * 4).cast::<[u8; 4]>() };
            let corner = pixel(area.right - 8, area.bottom - 8);
            let origin = pixel(area.left + 8, area.top + 8);
            assert!(corner[2] > 200 && corner[0] < 60, "bottom-right of the screen was lost: {corner:?}");
            assert!(origin[0] > 200 && origin[2] < 60, "{origin:?}");
            if area.left > 0 { let bar = pixel(2, th as i32 / 2); assert!(bar[..3].iter().all(|c| *c < 20), "{bar:?}"); }
            unsafe { context.Unmap(&staging, 0); }
        }
    }

    #[test]
    fn window_resolution_preserves_portrait_and_source_size() {
        assert_eq!(super::window_resolution(600, 1200), (600, 1200));
        assert_eq!(super::window_resolution(1200, 2400), (1200, 2400));
        assert_eq!(super::window_resolution(601, 1201), (600, 1200));
    }
}

fn video_encoder(path: PathBuf, width: u32, height: u32, fps: u32) -> Result<VideoEncoder> {
    Ok(VideoEncoder::new(
        VideoSettingsBuilder::new(width, height).sub_type(VideoSettingsSubType::H264).frame_rate(fps).bitrate(if fps == 60 { 20_000_000 } else { 12_000_000 }),
        AudioSettingsBuilder::default().disabled(true),
        ContainerSettingsBuilder::default().sub_type(ContainerSettingsSubType::FragmentedMPEG4), path,
    )?)
}
fn write_samples(file: &mut Option<std::fs::File>, encoder: &mut Option<AudioEncoder>, replay: &mut Option<replay::Audio>, bytes: &[u8]) -> Result<()> {
    if let Some(replay) = replay { replay.write(bytes) } else { write_audio(file.as_mut().unwrap(), encoder, bytes) }
}

fn audio(
    path: PathBuf,
    ffmpeg: Option<PathBuf>,
    microphone: bool,
    device_id: String,
    track: String,
    mono: bool,
    compensate: bool,
    stop: Arc<AtomicBool>,
    clock: Clock,
    ready: mpsc::Sender<std::result::Result<(), String>>,
    replay: Option<replay::Shared>,
) -> Result<()> {
    let mut replay_audio = replay.map(|buffer| replay::Audio::named(buffer, track.clone()));
    let mut initialize = || -> Result<_> {
        wasapi::initialize_mta().ok()?;
        let compensation = if compensate && !microphone && !device_id.is_empty() {
            Some(volume::Compensation::new(&device_id)?)
        } else { None };
        let mut client = if microphone {
            wasapi::DeviceEnumerator::new()?
                .get_default_device(&wasapi::Direction::Capture)?
                .get_iaudioclient()?
        } else if device_id.is_empty() {
            // Process loopback captures before endpoint volume; exclude this recorder's process tree.
            wasapi::AudioClient::new_application_loopback_client(std::process::id(), false)
                .context("전체 시스템 소리 녹음을 시작할 수 없습니다. Windows 11 이상에서 사용하거나 설정에서 출력 장치별 녹음을 선택하세요.")?
        } else {
            wasapi::DeviceEnumerator::new()?.get_device(&device_id)?.get_iaudioclient()?
        };
        let format = wasapi::WaveFormat::new(32, 32, &wasapi::SampleType::Float, 48000, 2, None);
        client.initialize_client(
            &format,
            &wasapi::Direction::Capture,
            &wasapi::StreamMode::EventsShared {
                autoconvert: true,
                buffer_duration_hns: 0,
            },
        )?;
        let event = client.set_get_eventhandle()?;
        let reader = client.get_audiocaptureclient()?;
        let mut file = if replay_audio.is_none() { Some(OpenOptions::new().create_new(true).write(true).open(&path)?) } else { None };
        let mut encoder = ffmpeg.as_ref().filter(|_| replay_audio.is_none()).and_then(|ffmpeg| {
            match AudioEncoder::start(ffmpeg, &path.with_extension("m4a")) {
                Ok(encoder) => Some(encoder),
                Err(error) => {
                    eprintln!(
                        "실시간 오디오 압축을 준비하지 못했습니다. 원시 녹음 유지: {error:#}"
                    );
                    None
                }
            }
        });
        client.start_stream()?;
        let offset = (clock
            .get()
            .context("Video clock missing")?
            .elapsed()
            .as_secs_f64()
            * 48000.0) as usize;
        write_samples(&mut file, &mut encoder, &mut replay_audio, &vec![0; offset * 8])?;
        Ok((client, event, reader, file, offset, encoder, compensation))
    };
    let (client, event, reader, mut file, mut written, mut encoder, compensation) = match initialize() {
        Ok(state) => {
            let _ = ready.send(Ok(()));
            state
        }
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
            return Err(error);
        }
    };
    let mut pending = VecDeque::new();
    // Process loopback can deliver packets late when endpoint volume/mute changes.
    let packet_margin = if !microphone && device_id.is_empty() { 0.3 } else { 0.04 };
    loop {
        while reader.get_next_packet_size()?.unwrap_or(0) > 0 {
            let previous = pending.len();
            reader.read_from_device_to_deque(&mut pending)?;
            if let Some(compensation) = &compensation {
                // Correct each incoming packet once, before queued samples outlive the volume setting.
                compensation.apply(&mut pending.make_contiguous()[previous..])?;
            }
        }
        let ending = stop.load(Ordering::Relaxed);
        let elapsed = clock.get().unwrap().elapsed().as_secs_f64();
        let target = ((elapsed - if ending { 0.0 } else { packet_margin }).max(0.0) * 48000.0) as usize;
        while written < target {
            let frames = (target - written).min(24000);
            let mut block = vec![0u8; frames * 8];
            for byte in &mut block {
                if let Some(value) = pending.pop_front() {
                    *byte = value;
                } else {
                    break;
                }
            }
            if mono { audio_devices::mono(&mut block); }
            write_samples(&mut file, &mut encoder, &mut replay_audio, &block)?;
            let previous = written / 24000;
            written += frames;
            if replay_audio.is_none() && written / 24000 >= 2 && written / 24000 > previous {
                file.as_mut().unwrap().flush()?;
                println!("{}", serde_json::json!({"replay_audio":track,"tick":written / 24000}));
                io::stdout().flush()?;
            }
        }
        ensure!(pending.len() < 48000 * 8, "Audio capture is falling behind");
        if ending {
            break;
        }
        let _ = event.wait_for_event(10);
    }
    client.stop_stream()?;
    if let Some(file) = &mut file { file.flush()?; }
    if let Some(encoder) = encoder {
        if let Err(error) = encoder.finish(&path.with_extension("m4a")) {
            eprintln!("오디오 압축 완료 실패, 원시 녹음 유지: {error:#}");
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().collect();
    let options = if let Some(index) = args.iter().position(|arg| arg == "--audio-options") {
        let value: serde_json::Value = serde_json::from_str(args.get(index + 1).context("Missing audio options")?)?;
        args.drain(index..index + 2);
        value
    } else { serde_json::json!({}) };
    if args.get(1).map(String::as_str) == Some("--audio-devices") {
        println!("{}", audio_devices::list()?);
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("--preview") {
        let kind = args.get(2).context("Missing source type")?;
        let id = args.get(3).context("Missing source ID")?;
        println!("{}", serde_json::json!({"preview":sources::preview(kind, id)?}));
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("--sources") {
        println!("{}", serde_json::to_string(&sources::list(args.get(2).map(String::as_str).unwrap_or("monitor"))?)?);
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("--monitors") {
        let monitors = Monitor::enumerate()?.iter().enumerate().map(|(index, m)| -> Result<_> { Ok(serde_json::json!({"index":index + 1, "name":m.name()?, "width":m.width()?, "height":m.height()?})) }).collect::<Result<Vec<_>>>()?;
        println!("{}", serde_json::to_string(&monitors)?);
        return Ok(());
    }
    ensure!(
        (4..=9).contains(&args.len()),
        "Usage: autorecord-recorder DIRECTORY MONITOR_INDEX MICROPHONE(0|1) [30|60 FPS] [WIDTHxHEIGHT] [FFMPEG] [--replay]"
    );
    ensure!(args.get(7).is_none_or(|arg| arg == "--replay"), "Invalid recorder mode");
    let folder = PathBuf::from(&args[1]);
    ensure!(folder.is_dir(), "Recording directory missing");
    ensure!(
        args[3] == "0" || args[3] == "1",
        "Invalid microphone option"
    );
    let ffmpeg = args.get(6).or_else(|| args.get(5).filter(|arg| !arg.contains('x'))).map(PathBuf::from);
    let replay_seconds: u64 = args.get(8).map(String::as_str).unwrap_or("120").parse()?;
    ensure!([30, 60, 120, 180, 240, 300].contains(&replay_seconds), "Invalid replay duration");
    let replay = if args.get(7).map(String::as_str) == Some("--replay") { Some(Arc::new(std::sync::Mutex::new(replay::Buffer::new(folder.clone())))) } else { None };
    if let Some(buffer) = &replay { buffer.lock().unwrap().seconds = replay_seconds; }
    let outputs = audio_devices::selected(&options)?;
    let compensate = options["audio_capture_mode"] == "device_compensated";
    let mono = options.get("microphone_mono").map(|v| v.as_bool().context("Invalid mono option")).transpose()?.unwrap_or(true);
    let mut tracks: Vec<(String, String, String, bool)> = outputs.iter().enumerate().map(|(i, d)| (
        if i == 0 { "desktop".to_owned() } else { format!("output_{i}") },
        d["id"].as_str().unwrap().to_owned(), d["name"].as_str().unwrap().to_owned(), false,
    )).collect();
    if args[3] == "1" { tracks.push(("microphone".into(), String::new(), "마이크".into(), true)); }
    std::fs::write(folder.join("audio-tracks.json"), serde_json::to_vec(&tracks.iter().map(|(track, _, name, _)| serde_json::json!({"track":track,"name":name})).collect::<Vec<_>>())?)?;
    let replay_request = replay.as_ref().map(|buffer| buffer.lock().unwrap().requested.clone());
    let clock = Arc::new(OnceLock::new());
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let audio_only = args[2] == "audio";
    if audio_only {
        clock.get_or_init(Instant::now);
        if let Some(buffer) = &replay {
            let mut buffer = buffer.lock().unwrap();
            buffer.audio_only = true;
            for (track, _, _, _) in &tracks { buffer.audio_ends.insert(track.clone(), 0.0); }
        }
    }
    let capture = if audio_only { None } else {
    let (target, source_width, source_height): (sources::Target, u32, u32) = if let Some(id) = args[2].strip_prefix("window:") {
        let id: usize = id.parse()?;
        let window = Window::enumerate()?.into_iter().find(|w| w.as_raw_hwnd() as usize == id).context("선택한 창이 닫혔습니다. 다시 선택하세요.")?;
        (sources::Target::Window(window), window.width()?.try_into()?, window.height()?.try_into()?)
    } else {
        let monitor = Monitor::from_index(args[2].parse()?)?;
        (sources::Target::Monitor(monitor), monitor.width()?, monitor.height()?)
    };
    let fps: u32 = args.get(4).map(String::as_str).unwrap_or("60").parse()?;
    ensure!(fps == 30 || fps == 60, "FPS must be 30 or 60");
    let (mut width, mut height) = if let Some(size) = args.get(5).filter(|arg| arg.contains('x')) {
        let (width, height) = size.split_once('x').context("Invalid resolution")?;
        (width.parse::<u32>()?, height.parse::<u32>()?)
    } else {
        (source_width / 2 * 2, source_height / 2 * 2)
    };
    if matches!(&target, sources::Target::Window(_)) {
        (width, height) = window_resolution(source_width, source_height);
    }
    ensure!(width >= 2 && height >= 2 && width % 2 == 0 && height % 2 == 0, "Invalid resolution");
    let settings = Settings::new(
        target,
        CursorCaptureSettings::WithCursor,
        DrawBorderSettings::WithBorder,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Custom(Duration::from_nanos(1_000_000_000 / fps as u64)),
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        (
            folder.join("video.mp4"),
            width,
            height,
            fps,
            clock.clone(),
            tx,
            replay.clone(),
        ),
    );
    ensure!(
        !folder.join("video.mp4").exists(),
        "Recording file already exists"
    );
    Some(Capture::start_free_threaded(settings).map_err(|e| anyhow!(e.to_string()))?)
    };
    let mut workers = Vec::new();
    let outcome = (|| -> Result<()> {
        if !audio_only { rx.recv_timeout(Duration::from_secs(15)).context("No video frames received")?; }
        for (track, device_id, _, microphone) in tracks {
            let (tx, rx) = mpsc::channel();
            let path = folder.join(format!("{track}.f32le"));
            let stopping = stop.clone();
            let timing = clock.clone();
            let ffmpeg = ffmpeg.clone();
            let replay = replay.clone();
            workers.push(thread::spawn(move || {
                audio(path, ffmpeg, microphone, device_id, track, microphone && mono, compensate, stopping, timing, tx, replay)
            }));
            rx.recv_timeout(Duration::from_secs(10))?
                .map_err(|e| anyhow!(e))?;
        }
        println!(
            "{}",
            serde_json::json!({"ready":true,"elapsed":clock.get().unwrap().elapsed().as_secs_f64()})
        );
        io::stdout().flush()?;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in io::stdin().lock().lines() {
                let Ok(line) = line else { break; };
                if tx.send(line).is_err() { return; }
            }
        });
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(command) if command == "preview-active" => PREVIEW_INTERVAL_MS.store(2000, Ordering::Relaxed),
                Ok(command) if command == "preview-idle" => PREVIEW_INTERVAL_MS.store(10000, Ordering::Relaxed),
                Ok(command) if command == "save" && replay_request.is_some() => replay_request.as_ref().unwrap().store(true, Ordering::Relaxed),
                Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {},
            }
            if audio_only && replay_request.as_ref().is_some_and(|requested| requested.load(Ordering::Relaxed)) {
                let mut buffer = replay.as_ref().unwrap().lock().unwrap();
                if buffer.audio_snapshot_ready() {
                    let event = buffer.audio_snapshot()?;
                    println!("{event}");
                    io::stdout().flush()?;
                }
            }
            ensure!(
                !capture.as_ref().is_some_and(|capture| capture.is_finished()),
                "Screen capture stopped unexpectedly"
            );
            ensure!(
                !workers.iter().any(|worker| worker.is_finished()),
                "Audio capture stopped unexpectedly"
            );
        }
        Ok(())
    })();
    stop.store(true, Ordering::Relaxed);
    let callback = capture.as_ref().map(|capture| capture.callback());
    let stopped = capture.map(|capture| capture.stop().map_err(|e| anyhow!(e.to_string()))).transpose();
    let mut audio_error = None;
    for worker in workers {
        if let Err(error) = worker
            .join()
            .map_err(|_| anyhow!("Audio thread panicked"))?
        {
            audio_error = Some(error);
        }
    }
    if let Some(callback) = &callback {
    if let Some(encoder) = callback.lock().encoder.take() {
        encoder.finish()?;
    }
    if let Some(replay) = &mut callback.lock().replay {
        replay.finish()?;
    }
    }
    outcome?;
    stopped?;
    if let Some(error) = audio_error {
        return Err(error);
    }
    println!("{{\"finished\":true}}");
    Ok(())
}
