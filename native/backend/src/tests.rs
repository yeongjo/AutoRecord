use super::*;
use std::io::{Read, Write};

#[test]
fn recording_rejects_invalid_audio_capture_modes_before_starting() {
    let folder = tempfile::tempdir().unwrap();
    let shared = Arc::new(Mutex::new(recording::Recording::default()));
    for mode in [json!("unknown"), json!(false), Value::Null] {
        let error = recording::start(folder.path(), folder.path(), &shared, &json!({"audio_only":true,"microphone":false,"audio_capture_mode":mode})).unwrap_err();
        assert!(error.to_string().contains("Invalid audio capture mode"), "{error:#}");
        assert_ne!(shared.lock().unwrap().status["busy"], true);
    }
    for mode in ["device", "device_compensated"] {
        let error = recording::start(folder.path(), folder.path(), &shared, &json!({"audio_only":true,"microphone":false,"audio_capture_mode":mode,"audio_outputs":[]})).unwrap_err();
        assert!(error.to_string().contains("Invalid audio outputs"), "{error:#}");
    }
}

#[test]
fn video_finalization_preserves_three_sources_with_and_without_live_compression() {
    let tools = Tools { root: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..") };
    for compressed in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        tools.ffmpeg(&media::strings(&["-f", "lavfi", "-i", "color=c=black:s=64x64:r=30:d=1", "-an", "-c:v", "libx264", folder.path().join("video.mp4").to_str().unwrap()])).unwrap();
        let manifest = json!([{"track":"desktop","name":"Game"},{"track":"output_1","name":"Chat"},{"track":"microphone","name":"Mic"}]);
        fs::write(folder.path().join("audio-tracks.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
        for track in ["desktop", "output_1", "microphone"] {
            let raw = folder.path().join(format!("{track}.f32le"));
            fs::write(&raw, vec![0; 48000 * 8]).unwrap();
            if compressed {
                tools.ffmpeg(&media::strings(&["-f", "f32le", "-ar", "48000", "-ac", "2", "-i", raw.to_str().unwrap(), "-c:a", "aac", raw.with_extension("m4a").to_str().unwrap()])).unwrap();
                fs::write(raw.with_extension("m4a.ready"), b"").unwrap();
            }
        }
        let mut record = recording::Recording::default();
        record.folder = Some(folder.path().to_path_buf());
        record.started = Some(std::time::Instant::now());
        record.status = json!({"recording":true,"busy":true});
        record.process = Some(media::Process(media::command("cmd.exe").args(["/c", "exit", "0"]).spawn().unwrap()));
        let shared = Arc::new(Mutex::new(record));
        let (video, _) = recording::finish(&tools, &shared).unwrap();
        let info = tools.probe(&video).unwrap();
        assert_eq!(info["streams"].as_array().unwrap().len(), 5);
        let tracks = media::audio_tracks(&info);
        assert_eq!(tracks.iter().map(|t| t["name"].as_str().unwrap()).collect::<Vec<_>>(), ["Game", "Chat", "Mic"]);
    }
}

#[test]
fn full_audio_recording_finishes_without_a_video_file() {
    let folder = tempfile::tempdir().unwrap();
    let tools = Tools { root: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..") };
    fs::write(folder.path().join("desktop.f32le"), vec![0; 48000 * 2 * 4 * 2]).unwrap();
    let mut record = recording::Recording::default();
    record.folder = Some(folder.path().to_path_buf());
    record.started = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
    record.status = json!({"recording":true,"audio_only":true,"busy":true});
    record.process = Some(media::Process(media::command("cmd.exe").args(["/c", "exit", "0"]).spawn().unwrap()));
    let shared = Arc::new(Mutex::new(record));
    let (audio, _) = recording::finish(&tools, &shared).unwrap();
    assert_eq!(audio.extension().unwrap(), "m4a");
    let info = tools.probe(&audio).unwrap();
    assert_eq!(info["streams"].as_array().unwrap().len(), 1);
    assert_eq!(info["streams"][0]["codec_type"], "audio");
    assert!(!folder.path().join("video.mp4").exists());
    assert!(!folder.path().join("desktop.f32le").exists());
}

#[test]
fn recording_names_are_compact_and_preserve_existing_files() {
    let folder = tempfile::tempdir().unwrap();
    let date = "20261018-143205";
    assert_eq!(available_recording_name(folder.path(), date), date);
    for (name, extension) in [(date, "json"), ("20261018-143205_2", "mp4"), ("20261018-143205_3", "csv")] {
        fs::write(folder.path().join(format!("{name}.{extension}")), b"keep").unwrap();
    }
    assert_eq!(available_recording_name(folder.path(), date), "20261018-143205_4");
    assert_eq!(fs::read(folder.path().join(format!("{date}.json"))).unwrap(), b"keep");
}

#[test]
fn check_rate_validation_is_separate_from_consecutive_hits() {
    assert_eq!(recording::checks_per_second(&json!({})).unwrap(), 24);
    for rate in [1, 2, 3, 4, 6, 8, 12, 24] {
        assert_eq!(recording::checks_per_second(&json!({"checks_per_second":rate,"hits":3})).unwrap(), rate);
    }
    for rate in [json!(0), json!(25), json!(-1), json!(2.5), json!("24")] {
        assert!(recording::checks_per_second(&json!({"checks_per_second":rate})).is_err());
    }
}

#[test]
fn saved_live_scores_reselect_using_sample_hits_at_any_rate() {
    for rate in [1, 3, 24] {
        let samples = json!([
            {"seconds":0.0,"source":"audio_1","laughter_score":0.5,"check_rate":rate},
            {"seconds":1.0 / rate as f64,"source":"audio_1","laughter_score":0.5,"check_rate":rate}
        ]);
        let detection = json!({"threshold":0.12,"hits":2,"hits_are_samples":true,"cooldown":0});
        let (marks, _) = project::select(&samples, &detection).unwrap();
        assert_eq!(marks.len(), 1);
    }
}

fn fixture() -> (tempfile::TempDir, Arc<Core>, Value) {
    let folder = tempfile::tempdir().unwrap();
    let video = folder.path().join("원본 영상.mp4");
    fs::write(&video, b"0123456789").unwrap();
    let project = json!({"version":1,"video":video,"audio_tracks":[],"duration":12,"clips":[{"start":0,"end":12,"selected":true}],"bookmarks":[],
        "samples":[{"seconds":3,"source":"mic","laughter_score":0.2}],"sample_count":1,"padding":{"before":8,"after":3},"detection":{"threshold":0.12,"hits":1,"cooldown":10}});
    project::save(&folder.path().join("session.json"), &project).unwrap();
    let core = Core::new(folder.path().to_path_buf(), folder.path().to_path_buf()).unwrap();
    (folder, core, project)
}
#[test]
fn editing_validates_before_writing_and_preserves_manual_marks() {
    let (folder, core, project) = fixture();
    let saved = fs::read(folder.path().join("session.json")).unwrap();
    let invalid = json!({"id":"session.json","action":"save","payload":{"clips":[{"start":5,"end":2,"selected":true}]}});
    assert!(core.dispatch("project_action", &invalid).is_err());
    assert_eq!(fs::read(folder.path().join("session.json")).unwrap(), saved);
    let mark = json!({"id":"session.json","action":"bookmark","payload":{"seconds":8,"before":1,"after":1,"clips":project["clips"]}});
    core.dispatch("project_action", &mark).unwrap();
    core.dispatch("project_action",&json!({"id":"session.json","action":"reselect","payload":{"threshold":0.9,"before":1,"after":1}})).unwrap();
    let result = core
        .dispatch("project", &json!({"id":"session.json"}))
        .unwrap();
    let selected: Vec<_> = result["project"]["clips"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["selected"] == true)
        .map(|c| (c["start"].as_f64().unwrap(), c["end"].as_f64().unwrap()))
        .collect();
    assert_eq!(selected, vec![(7.0, 9.0)]);
    assert!(result["project"].get("samples").is_none());
    assert_eq!(
        fs::read(folder.path().join("원본 영상.mp4")).unwrap(),
        b"0123456789"
    );
    for id in ["../session.json", "C:\\session.json", "missing.json"] {
        assert!(core.dispatch("project", &json!({"id":id})).is_err());
    }
}
#[test]
fn graph_preserves_peaks_with_bounded_payload() {
    let samples:Vec<_>=(0..30000).map(|i|json!({"seconds":i as f64/10.0,"source":"mic","laughter_score":if i==15013 {0.99}else{0.02}})).collect();
    let graph = project::graph(&json!({"duration":3000,"samples":samples})).unwrap();
    let points = graph["series"][0]["points"].as_array().unwrap();
    assert!(points.len() <= 2000);
    assert!(points.contains(&json!([1501.3, 0.99])));
}
#[test]
fn persistence_and_cooldown_retain_continuous_laughter_windows() {
    let samples: Vec<_> = (0..12)
        .map(|i| json!({"seconds":i as f64/2.0,"source":"mic","laughter_score":0.2}))
        .collect();
    let (marks, windows) = project::select(
        &json!(samples),
        &json!({"threshold":0.12,"hits":2,"cooldown":10}),
    )
    .unwrap();
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0]["seconds"], 1.0);
    assert_eq!(windows.len(), 12);
    let clips = project::make_clips(&windows, 20.0, 0.0, 0.0).unwrap();
    assert_eq!(clips[0]["end"], 6.5);
}
#[test]
fn audio_windows_downmix_without_applying_gain() {
    let mut raw = Vec::new();
    for _ in 0..1600 {
        raw.extend_from_slice(&0.2f32.to_le_bytes());
        raw.extend_from_slice(&0.6f32.to_le_bytes());
    }
    let audio = media::read_frames(&mut raw.as_slice(), 16000, 2).unwrap();
    assert_eq!(audio.len(), 1600);
    assert!((audio[0] - 0.4).abs() < 1e-6);
    assert!(media::read_frames(&mut b"bad".as_slice(), 16000, 2).is_err());
    assert!(media::read_frames(&mut f32::NAN.to_le_bytes().as_slice(), 16000, 1).is_err());
}
fn http(port: u16, route: &str, origin: &str) -> String {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    write!(stream,"GET {route} HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=2-5\r\nOrigin: {origin}\r\nConnection: close\r\n\r\n").unwrap();
    let mut result = String::new();
    stream.read_to_string(&mut result).unwrap();
    result
}
#[test]
fn media_ranges_and_thumbnail_origins_are_protected() {
    let (_folder, core, _) = fixture();
    let project = core
        .dispatch("project", &json!({"id":"session.json"}))
        .unwrap();
    let url = project["video_url"].as_str().unwrap();
    let route = url
        .strip_prefix(&format!("http://127.0.0.1:{}", core.port))
        .unwrap();
    let allowed = http(core.port, route, "http://127.0.0.1:1420");
    assert!(allowed.contains("206 Partial Content"));
    assert!(allowed
        .to_lowercase()
        .contains("access-control-allow-origin: http://127.0.0.1:1420"));
    assert!(allowed.ends_with("2345"));
    assert!(!http(core.port, route, "https://untrusted.example")
        .to_lowercase()
        .contains("access-control-allow-origin"));
    assert!(http(core.port, "/invalid/video", "http://127.0.0.1:1420").contains("404 Not Found"));
}
#[test]
fn failed_start_does_not_block_close_and_delete_preserves_original() {
    let (folder, core, _) = fixture();
    for (name, value) in [("replay", json!("yes")), ("auto_laughter", json!(1))] {
        let mut options = json!({"monitor":1,"microphone":false});
        options[name] = value;
        assert!(core.dispatch("record_start", &options).is_err());
        assert!(core.can_close());
    }
    for window in [json!(0), json!("0"), json!("not-a-window"), json!(null)] {
        assert!(core.dispatch("record_start", &json!({"window":window,"microphone":false})).is_err());
    }
    assert!(core.dispatch("capture_sources", &json!({"kind":"invalid"})).is_err());
    assert!(core
        .dispatch("record_start", &json!({"monitor":true,"microphone":false}))
        .is_err());
    assert!(core
        .dispatch(
            "record_start",
            &json!({"monitor":1,"microphone":false,"fps":45})
        )
        .is_err());
    assert!(core
        .dispatch("record_start", &json!({"monitor":1,"microphone":false}))
        .is_err());
    assert!(core.can_close());
    core.dispatch("delete", &json!({"id":"session.json","confirm":true}))
        .unwrap();
    assert!(folder.path().join("원본 영상.mp4").exists());
    assert!(!folder.path().join("session.json").exists());
}
#[test]
fn live_threshold_is_validated_before_changing_recording() {
    let shared = Arc::new(Mutex::new(recording::Recording::default()));
    for value in [json!(0), json!(-0.1), json!(1.1), json!("0.5"), Value::Null] {
        assert!(recording::threshold(&json!({"threshold":value})).is_err());
    }
    assert_eq!(recording::threshold(&json!({"threshold":0.4})).unwrap(), 0.4);
    assert_eq!(recording::hits(&json!({"hits":1})).unwrap(), 1);
    assert_eq!(recording::hits(&json!({"hits":10})).unwrap(), 10);
    for value in [json!(0), json!(11), json!(1.5), json!("2"), Value::Null] {
        assert!(recording::hits(&json!({"hits":value})).is_err());
    }
    assert_eq!(recording::snapshot(&shared)["recording"], false);
}

#[test]
fn replay_duration_accepts_only_the_six_supported_options() {
    assert_eq!(recording::replay_seconds(&json!({})).unwrap(), 120);
    for seconds in [30, 60, 120, 180, 240, 300] {
        assert_eq!(recording::replay_seconds(&json!({"replay_seconds":seconds})).unwrap(), seconds);
    }
    for value in [json!(0), json!(31), json!(301), json!(30.5), json!("30"), Value::Null] {
        assert!(recording::replay_seconds(&json!({"replay_seconds":value})).is_err());
    }
}

#[test]
fn live_detection_request_updates_active_recording_and_rejects_invalid_settings() {
    let (_folder, core, _) = fixture();
    let current = core.current();
    {
        let mut record = current.lock().unwrap();
        record.status["recording"] = json!(true);
        record.status["threshold"] = json!(0.12);
        record.status["hits"] = json!(1);
    }
    core.dispatch("record_threshold", &json!({"threshold":0.2,"hits":3})).unwrap();
    assert!(core.dispatch("record_threshold", &json!({"threshold":0.4,"hits":0})).is_err());
    let record = current.lock().unwrap();
    assert_eq!(record.status["threshold"], 0.2);
    assert_eq!(record.status["hits"], 3);
    assert_eq!(record.status["recording"], true);
}

// Regression: saving must not block the next recording, and overlapping saves must all land.
#[test]
fn stopped_recordings_save_in_the_background_while_new_ones_stop_too() {
    let folder = tempfile::tempdir().unwrap();
    let core = Core::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."), folder.path().to_path_buf()).unwrap();
    let begin = |name: &str| {
        let capture = folder.path().join(name);
        fs::create_dir(&capture).unwrap();
        fs::write(capture.join("desktop.f32le"), vec![0; 48000 * 2 * 4 * 2]).unwrap();
        let current = core.current();
        let mut record = current.lock().unwrap();
        record.folder = Some(capture);
        record.started = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
        record.status = json!({"recording":true,"audio_only":true,"busy":false});
        record.process = Some(media::Process(media::command("cmd.exe").args(["/c", "exit", "0"]).spawn().unwrap()));
    };
    // Hold the analysis turn so both jobs are still pending while we look at them.
    let turn = core.processing.lock().unwrap();
    for name in ["first-capture", "second-capture"] {
        begin(name);
        core.dispatch("record_stop", &json!({})).unwrap();
        let status = core.dispatch("recording", &json!({})).unwrap();
        assert_eq!((status["recording"].clone(), status["busy"].clone()), (json!(false), json!(false)));
    }
    let rows = core.dispatch("recordings", &json!({})).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 2);
    assert!(rows.as_array().unwrap().iter().all(|row| row["pending"] == true && row["failed"] == false));
    assert_ne!(rows[0]["name"], rows[1]["name"]);
    assert!(!core.can_close());
    drop(turn);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let done = core.dispatch("recordings", &json!({})).unwrap();
        let done = done.as_array().unwrap();
        assert!(done.iter().all(|row| row["failed"] != true), "{done:?}");
        if done.iter().all(|row| row["pending"] != true) {
            let names: Vec<_> = done.iter().map(|row| row["name"].clone()).collect();
            assert_eq!(names.len(), 2);
            assert!(rows.as_array().unwrap().iter().all(|row| names.contains(&row["name"])), "titles changed: {names:?}");
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(core.can_close());
    // A failed save stays listed with its reason until dismissed.
    begin("broken-capture");
    fs::remove_file(folder.path().join("broken-capture/desktop.f32le")).unwrap();
    core.dispatch("record_stop", &json!({})).unwrap();
    let failed = loop {
        let rows = core.dispatch("recordings", &json!({})).unwrap();
        if rows[0]["failed"] == true { break rows[0].clone(); }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(failed["message"].as_str().unwrap().contains("broken-capture"), "{failed}");
    assert!(core.can_close());
    core.dispatch("dismiss_job", &json!({"id":failed["id"]})).unwrap();
    assert_eq!(core.dispatch("recordings", &json!({})).unwrap().as_array().unwrap().len(), 2);
}

fn recording_fixture(duration: f64, video: &str, tracks: &[&str]) -> Value {
    json!({"version":1,"video":video,"duration":duration,"audio_only":false,
        "audio_tracks":tracks.iter().enumerate().map(|(i,name)| json!({"index":i,"name":name,"enabled":true})).collect::<Vec<_>>(),
        "bookmarks":[{"seconds":3.0,"source":"manual"}],
        "samples":[{"seconds":3.0,"source":"mic","laughter_score":0.5}],
        "clips":[{"start":2.0,"end":4.0,"selected":true,"bookmarks":[{"seconds":3.0,"source":"manual"}]},{"start":6.0,"end":8.0,"selected":true,"bookmarks":[]}]})
}
fn ranges(project: &Value) -> Vec<(f64, f64)> {
    project["clips"].as_array().unwrap().iter().map(|c| (c["start"].as_f64().unwrap(), c["end"].as_f64().unwrap())).collect()
}
fn sources(project: &Value) -> Vec<(String, f64, f64)> {
    project::parts(project).iter().map(|p| (p["video"].as_str().unwrap().to_owned(), p["in"].as_f64().unwrap(), p["out"].as_f64().unwrap())).collect()
}

#[test]
fn joining_places_the_other_recording_at_the_front_middle_and_end() {
    let base = recording_fixture(10.0, "a.mp4", &["게임", "마이크"]);
    let other = recording_fixture(20.0, "b.mp4", &["마이크", "채팅"]);
    let owned = |name: &str, from: f64, to: f64| (name.to_owned(), from, to);

    let front = project::insert(&base, &other, 0.0).unwrap();
    assert_eq!(ranges(&front), [(2.0, 4.0), (6.0, 8.0), (22.0, 24.0), (26.0, 28.0)]);
    assert_eq!(sources(&front), [owned("b.mp4", 0.0, 20.0), owned("a.mp4", 0.0, 10.0)]);
    assert_eq!(front["bookmarks"][0]["seconds"], 23.0);
    assert_eq!(front["clips"][2]["bookmarks"][0]["seconds"], 23.0);

    let middle = project::insert(&base, &other, 4.0).unwrap();
    assert_eq!(ranges(&middle), [(2.0, 4.0), (6.0, 8.0), (10.0, 12.0), (26.0, 28.0)]);
    assert_eq!(sources(&middle), [owned("a.mp4", 0.0, 4.0), owned("b.mp4", 0.0, 20.0), owned("a.mp4", 4.0, 10.0)]);

    let end = project::insert(&base, &other, 10.0).unwrap();
    assert_eq!(ranges(&end), [(2.0, 4.0), (6.0, 8.0), (12.0, 14.0), (16.0, 18.0)]);
    assert_eq!(sources(&end), [owned("a.mp4", 0.0, 10.0), owned("b.mp4", 0.0, 20.0)]);
    assert_eq!(end["duration"], 30.0);
    assert_eq!(end["sample_count"], 2);
    assert_eq!(end["samples"][1]["seconds"], 13.0);
    assert_eq!(end["audio_tracks"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect::<Vec<_>>(), ["게임", "마이크", "채팅"]);
    assert!(project::insert(&base, &other, 10.5).is_err());

    // A clip crossing the insert point is cut in two; a recording with no clips arrives whole.
    let mut empty = other.clone();
    empty["clips"] = json!([]);
    let crossed = project::insert(&base, &empty, 3.0).unwrap();
    assert_eq!(ranges(&crossed), [(2.0, 3.0), (3.0, 23.0), (23.0, 24.0), (26.0, 28.0)]);
    assert_eq!(crossed["clips"][0]["bookmarks"].as_array().unwrap().len(), 0);
    assert_eq!(crossed["clips"][2]["bookmarks"][0]["seconds"], 23.0);

    // Joining again keeps working, and a range spanning several sources splits at the boundaries.
    let twice = project::insert(&end, &base, 30.0).unwrap();
    assert_eq!(sources(&twice).len(), 3);
    assert_eq!(project::pieces(&project::parts(&twice), 8.0, 31.0).unwrap(), [(0, 8.0, 2.0), (1, 0.0, 20.0), (2, 0.0, 1.0)]);

    // Saved and reloaded, the joined timeline is unchanged.
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("joined.json");
    project::save(&path, &twice).unwrap();
    assert_eq!(project::load(&path).unwrap(), twice);
}

#[test]
fn joined_export_arguments_share_one_format_and_respect_muted_tracks() {
    let part = json!({"video":"a.mp4","audio_only":false,"audio":[{"index":0,"name":"게임"},{"index":2,"name":"마이크"}]});
    let args = |enabled: &[&str]| media::Tools::piece_args(&part, 1.0, 2.0, Some((640, 360, 30.0)), enabled, "o.mp4").unwrap();
    let filter = |args: Vec<String>| args[args.iter().position(|a| a == "-filter_complex").unwrap() + 1].clone();
    let both = filter(args(&["게임", "마이크"]));
    assert!(both.contains("scale=640:360:force_original_aspect_ratio=decrease,pad=640:360"));
    assert!(both.contains("fps=30") && both.contains("[0:a:0][0:a:2]amix=inputs=2"));
    assert!(filter(args(&["마이크"])).contains("[0:a:2]anull"));
    assert!(filter(args(&["채팅"])).contains("anullsrc"));
    assert!(!args(&[]).contains(&"[a]".to_string()));
}

#[test]
fn different_recordings_join_preview_and_export_without_touching_originals() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let tools = media::Tools { root: root.clone() };
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
    // 320x180 30 fps with two tracks, a 640x480 24 fps mkv with none, and an audio-only file.
    tools.ffmpeg(&media::strings(&["-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=3", "-f", "lavfi", "-i", "sine=d=3", "-f", "lavfi", "-i", "sine=f=800:d=3", "-map", "0", "-map", "1", "-map", "2", "-c:v", "libx264", "-c:a", "aac", &path("a.mp4")])).unwrap();
    tools.ffmpeg(&media::strings(&["-f", "lavfi", "-i", "testsrc=s=640x480:r=24:d=2", "-c:v", "libx264", &path("b.mkv")])).unwrap();
    tools.ffmpeg(&media::strings(&["-f", "lavfi", "-i", "sine=r=44100:d=2", "-ac", "1", "-c:a", "aac", &path("c.m4a")])).unwrap();
    for (id, video, duration, audio_only) in [("a.json", "a.mp4", 3.0, false), ("b.json", "b.mkv", 2.0, false), ("c.json", "c.m4a", 2.0, true)] {
        let project = json!({"version":1,"video":path(video),"duration":duration,"audio_only":audio_only,"bookmarks":[],"clips":[{"start":0.0,"end":duration,"selected":true}]});
        project::save(&folder.path().join(id), &project).unwrap();
    }
    let names = ["a.mp4", "b.mkv", "c.m4a", "b.json", "c.json"];
    let originals: Vec<_> = names.iter().map(|name| fs::read(path(name)).unwrap()).collect();
    let core = Core::new(dunce::canonicalize(&root).unwrap(), folder.path().to_path_buf()).unwrap();
    let wait = |ready: &dyn Fn(&Value) -> bool, route: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let result = core.dispatch(route, &json!({"id":"a.json"})).unwrap();
            if ready(&result) { return result; }
            assert!(std::time::Instant::now() < deadline, "{result}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    let idle = || wait(&|r| r["busy"] == false, "project");
    let act = |action: &str, mut payload: Value| {
        payload["clips"] = idle()["project"]["clips"].clone();
        core.dispatch("project_action", &json!({"id":"a.json","action":action,"payload":payload})).unwrap();
    };
    act("insert", json!({"recording":"b.json","at":3.0}));
    act("insert", json!({"recording":"c.json","at":0.0}));
    let joined = wait(&|r| r["busy"] == false && r["preview_ready"] == true, "project");
    assert_eq!(joined["project"]["duration"], 7.0);
    assert_eq!(joined["parts"].as_array().unwrap().len(), 3);
    assert_eq!(joined["parts"][1]["start"], 2.0);
    // Playback and thumbnails must not share a connection pool.
    assert_ne!(joined["parts"][1]["url"], joined["parts"][1]["thumbnail"]);
    // The mkv part is served as a generated mp4 preview.
    let route = joined["parts"][2]["url"].as_str().unwrap().strip_prefix(&format!("http://127.0.0.1:{}", core.port)).unwrap();
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", core.port)).unwrap();
    write!(stream, "GET {route} HTTP/1.1\r\nHost: x\r\nRange: bytes=0-15\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    assert!(String::from_utf8_lossy(&response).contains("206 Partial Content"));

    let audio = wait(&|r| r.is_array(), "project_audio");
    // Unnamed tracks of different files share a row by position: two from a.mp4, c.m4a on the first.
    assert_eq!(audio.as_array().unwrap().len(), 2);
    for row in audio.as_array().unwrap() {
        let length = row["waveform"]["duration"].as_f64().unwrap();
        let covered = row["waveform"]["peaks"].as_array().unwrap().len() as f64 * row["waveform"]["step"].as_f64().unwrap();
        assert!((length - 7.0).abs() < 0.1 && (covered - 7.0).abs() < 0.2, "{length} {covered}");
    }
    act("export", json!({}));
    let done = idle();
    let output = PathBuf::from(done["output"].as_str().unwrap_or_else(|| panic!("{done}")));
    let info = tools.probe(&output).unwrap();
    let streams = info["streams"].as_array().unwrap();
    assert_eq!(streams.len(), 2, "{info}");
    assert_eq!((streams[0]["width"].as_u64(), streams[0]["height"].as_u64()), (Some(640), Some(480)));
    let length: f64 = info["format"]["duration"].as_str().unwrap().parse().unwrap();
    assert!((length - 7.0).abs() < 0.25, "{length}");
    for (name, bytes) in names.iter().zip(&originals) {
        assert_eq!(&fs::read(path(name)).unwrap(), bytes, "{name} changed");
    }
    // An original used by a joined timeline cannot be deleted from its own project.
    let details = core.dispatch("details", &json!({"id":"b.json"})).unwrap();
    assert!(core.dispatch("delete", &json!({"id":"b.json","confirm":true,"original":true,"video_confirmation":details["video"]})).is_err());
    assert!(folder.path().join("b.mkv").is_file());

    // Removing added recordings saves at once, reopens and exports what is left.
    let ids: Vec<_> = idle()["parts"].as_array().unwrap().iter().map(|p| p["part_id"].clone()).collect();
    act("remove", json!({"part_id":ids[0]}));
    let two = wait(&|r| r["busy"] == false && r["preview_ready"] == true, "project");
    assert_eq!((two["project"]["duration"].as_f64(), two["parts"].as_array().unwrap().len()), (Some(5.0), 2));
    act("export", json!({}));
    let output = PathBuf::from(idle()["output"].as_str().unwrap());
    let length: f64 = tools.probe(&output).unwrap()["format"]["duration"].as_str().unwrap().parse().unwrap();
    assert!((length - 5.0).abs() < 0.25, "{length}");
    act("remove", json!({"part_id":ids[2]}));
    let one = wait(&|r| r["busy"] == false && r["preview_ready"] == true, "project");
    assert!(one["parts"].is_null() && one["project"]["parts"].is_null(), "{one}");
    assert_eq!(one["project"]["duration"], 3.0);
    assert_eq!(project::load(&folder.path().join("a.json")).unwrap()["video"], json!(path("a.mp4")));
    assert_eq!(wait(&|r| r.is_array(), "project_audio").as_array().unwrap().len(), 2);
    act("export", json!({}));
    let done = wait(&|r| r["busy"] == false && r["output"] != json!(output), "project");
    let second = PathBuf::from(done["output"].as_str().unwrap_or_else(|| panic!("{done}")));
    let length: f64 = tools.probe(&second).unwrap()["format"]["duration"].as_str().unwrap().parse().unwrap();
    assert!((length - 3.0).abs() < 0.25, "{length}");
    for (name, bytes) in names.iter().zip(&originals) {
        assert_eq!(&fs::read(path(name)).unwrap(), bytes, "{name} changed");
    }
}

fn ids(project: &Value) -> Vec<String> {
    let mut ids: Vec<String> = project::parts(project).iter().map(|p| p["part_id"].as_str().unwrap().to_owned()).collect();
    ids.dedup();
    ids
}
fn seconds(rows: &Value) -> Vec<f64> {
    rows.as_array().unwrap().iter().map(|row| row["seconds"].as_f64().unwrap()).collect()
}

#[test]
fn an_added_recording_arrives_as_edited_and_leaves_in_one_piece() {
    let base = recording_fixture(10.0, "a.mp4", &["게임"]);
    // The added recording was trimmed and had one clip deleted.
    let mut edited = recording_fixture(20.0, "b.mp4", &["게임", "채팅"]);
    edited["clips"][0] = json!({"start":1.0,"end":2.5,"selected":true,"bookmarks":[]});
    edited["clips"][1]["selected"] = json!(false);

    for at in [0.0, 4.0, 10.0] {
        let joined = project::insert(&base, &edited, at).unwrap();
        let mine: Vec<_> = joined["clips"].as_array().unwrap().iter()
            .filter(|c| c["start"].as_f64().unwrap() >= at && c["end"].as_f64().unwrap() <= at + 20.0)
            .map(|c| (c["start"].as_f64().unwrap() - at, c["end"].as_f64().unwrap() - at, c["selected"] == true)).collect();
        assert_eq!(mine, [(1.0, 2.5, true), (6.0, 8.0, false)], "at {at}");
        let added = project::parts(&joined).iter().find(|p| p["video"] == "b.mp4").unwrap()["part_id"].as_str().unwrap().to_owned();
        let removed = project::filter(&joined, &added, false).unwrap();
        assert!(removed["parts"].is_null(), "one recording is a plain project again");
        assert_eq!((removed["duration"].as_f64(), removed["video"].as_str()), (Some(10.0), Some("a.mp4")));
        assert_eq!(ranges(&removed), ranges(&base), "at {at}");
        assert_eq!(removed["bookmarks"], base["bookmarks"], "at {at}");
        assert_eq!(removed["samples"], base["samples"], "at {at}");
        assert_eq!(removed["clips"][1]["bookmarks"], base["clips"][1]["bookmarks"]);
        assert_eq!(removed["audio_tracks"], base["audio_tracks"]);
    }

    // The same recording twice: one copy goes, the other keeps its edits and moves up.
    let once = project::insert(&base, &edited, 10.0).unwrap();
    let twice = project::insert(&once, &edited, 4.0).unwrap();
    let blocks = ids(&twice);
    assert_eq!(blocks.len(), 4, "a, copy, a again, other copy");
    assert_ne!(blocks[1], blocks[3]);
    let one = project::filter(&twice, &blocks[1], false).unwrap();
    assert_eq!(sources(&one), [("a.mp4".to_owned(), 0.0, 10.0), ("b.mp4".to_owned(), 0.0, 20.0)]);
    assert_eq!(one["duration"], 30.0);
    assert_eq!(ranges(&one), ranges(&once));
    assert_eq!(seconds(&one["bookmarks"]), seconds(&once["bookmarks"]));
    assert_eq!(one["sample_count"], once["sample_count"]);
    let other = project::filter(&twice, &blocks[3], false).unwrap();
    assert_eq!(sources(&other), [("a.mp4".to_owned(), 0.0, 4.0), ("b.mp4".to_owned(), 0.0, 20.0), ("a.mp4".to_owned(), 4.0, 10.0)]);

    // A clip stretched across two recordings keeps only the part that stays.
    let mut crossing = once.clone();
    crossing["clips"] = json!([{"start":8.0,"end":12.0,"selected":true,"bookmarks":[{"seconds":9.0,"source":"manual"},{"seconds":11.0,"source":"manual"}]}]);
    let cut = project::filter(&crossing, &ids(&once)[0], false).unwrap();
    assert_eq!(ranges(&cut), [(0.0, 2.0)]);
    assert_eq!(seconds(&cut["clips"][0]["bookmarks"]), [1.0]);
    assert_eq!(cut["video"], "b.mp4");

    // Nothing to remove, or nothing left, is refused.
    assert!(project::filter(&once, "nope", false).is_err());
    assert!(project::filter(&base, "base", false).is_err());

    // Timelines saved by 0.1.6 have no ids; the halves of a split recording still go together.
    let mut legacy = project::insert(&base, &edited, 4.0).unwrap();
    for part in legacy["parts"].as_array_mut().unwrap() {
        part.as_object_mut().unwrap().retain(|key, _| key != "part_id" && key != "title");
    }
    assert_eq!(ids(&legacy), ["part-0", "part-1", "part-0"]);
    assert_eq!(project::filter(&legacy, "part-1", false).unwrap()["duration"], 10.0);
}

#[test]
fn removing_the_projects_own_recording_keeps_it_in_the_library() {
    let folder = tempfile::tempdir().unwrap();
    let base = recording_fixture(10.0, "a.mp4", &["게임"]);
    let added = recording_fixture(20.0, "b.mp4", &["게임"]);
    let joined = project::insert(&base, &added, 10.0).unwrap();
    let path = folder.path().join("a.json");
    project::save(&path, &joined).unwrap();
    let core = Core::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")), folder.path().to_path_buf()).unwrap();
    let left = core.remove_part(&joined, &path, "base").unwrap();
    assert_eq!((left["video"].as_str(), left["duration"].as_f64()), (Some("b.mp4"), Some(20.0)));
    let own = project::load(&folder.path().join("a_2.json")).unwrap();
    assert_eq!((own["video"].as_str(), own["duration"].as_f64()), (Some("a.mp4"), Some(10.0)));
    assert_eq!(ranges(&own), ranges(&base));
}

#[test]
fn undo_and_redo_cover_clip_edits_joining_removing_and_clear_redo_on_new_edit() {
    let folder = tempfile::tempdir().unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let a = folder.path().join("a.mp4");
    let b = folder.path().join("b.mp4");
    fs::write(&a, b"a").unwrap();
    fs::write(&b, b"b").unwrap();
    let base = recording_fixture(12.0, &a.to_string_lossy(), &["게임"]);
    let other = recording_fixture(8.0, &b.to_string_lossy(), &["게임"]);
    project::save(&folder.path().join("a.json"), &base).unwrap();
    project::save(&folder.path().join("b.json"), &other).unwrap();

    let core = Core::new(root, folder.path().to_path_buf()).unwrap();
    core.open("a.json").unwrap();
    let act = |action: &str, payload: Value| {
        core.dispatch("project_action", &json!({"id":"a.json","action":action,"payload":payload})).unwrap()
    };

    // 1. Clip delete -> Undo -> Redo.
    let original_clips = base["clips"].clone();
    let mut deleted_clips = original_clips.as_array().unwrap().clone();
    deleted_clips[0]["selected"] = json!(false);
    let saved = act("save", json!({"clips": deleted_clips}));
    assert_eq!(saved["can_undo"], true);
    assert_eq!(saved["can_redo"], false);

    let undone = act("undo", json!({}));
    assert_eq!(undone["project"]["clips"], original_clips);
    assert_eq!(undone["can_undo"], false);
    assert_eq!(undone["can_redo"], true);

    let redone = act("redo", json!({}));
    assert_eq!(redone["project"]["clips"][0]["selected"], false);
    assert_eq!(redone["can_undo"], true);
    assert_eq!(redone["can_redo"], false);

    // 2. Join another recording -> Undo -> Redo -> Remove part -> Undo.
    act("insert", json!({"recording":"b.json","at":12.0,"clips":deleted_clips}));
    let joined = project::load(&folder.path().join("a.json")).unwrap();
    assert_eq!(joined["parts"].as_array().unwrap().len(), 2);

    let undo_join = act("undo", json!({}));
    assert_eq!(undo_join["reshaped"], true);
    assert!(!project::load(&folder.path().join("a.json")).unwrap()["parts"].is_array());

    let redo_join = act("redo", json!({}));
    assert_eq!(redo_join["reshaped"], true);
    assert_eq!(project::load(&folder.path().join("a.json")).unwrap()["parts"].as_array().unwrap().len(), 2);

    // 3. New edit after undo clears the redo stack.
    act("undo", json!({}));
    let mut trimmed_clips = deleted_clips.clone();
    trimmed_clips[1]["end"] = json!(10.5);
    let after_trim = act("save", json!({"clips": trimmed_clips}));
    assert_eq!(after_trim["can_undo"], true);
    assert_eq!(after_trim["can_redo"], false);
    assert!(core.dispatch("project_action", &json!({"id":"a.json","action":"redo","payload":{}})).is_err());
}
