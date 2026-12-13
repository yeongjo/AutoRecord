mod media;
mod audio;
mod platform;
mod project;
mod recording;
mod replay;
mod share;
mod speech;
#[cfg(test)]
mod tests;
mod web;

use anyhow::{ensure, Context, Result};
use media::Tools;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
};

struct Editor {
    path: PathBuf,
    project: Value,
    /// One playable file per timeline part.
    previews: Vec<PathBuf>,
    token: String,
    state: Value,
    waveform: Option<Value>,
    audio_directory: Option<tempfile::TempDir>,
    audio_data: Value,
    undo: Vec<Value>,
    redo: Vec<Value>,
}
/// A stopped recording that is still being saved (or failed to save).
struct Job {
    id: String,
    name: String,
    /// Why it failed. While saving, progress and stage come from the recording itself.
    message: String,
    failed: bool,
    recording: recording::Shared,
}
struct State {
    editors: HashMap<String, Editor>,
    analysis: Value,
    jobs: Vec<Job>,
}
struct Core {
    root: PathBuf,
    directory: PathBuf,
    tools: Tools,
    state: Mutex<State>,
    /// The live recording. Stopping moves it into a background job and leaves a fresh one here.
    recording: Mutex<recording::Shared>,
    /// Heavy analysis runs one recording at a time.
    processing: Mutex<()>,
    // Chromium allows six connections per port, so playback, audio and thumbnails each get their own.
    port: u16,
    audio_port: u16,
    thumbnail_port: u16,
    share_auth: Arc<Mutex<share::AuthFlow>>,
}

fn stamp() -> String {
    format!(
        "{}-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S-%6f"),
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    )
}
fn recording_name(directory: &std::path::Path) -> String {
    let date = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    available_recording_name(directory, &date)
}

fn available_recording_name(directory: &std::path::Path, date: &str) -> String {
    let mut name = date.to_owned();
    let mut copy = 2;
    while ["json", "csv", "mp4", "m4a"].iter().any(|ext| directory.join(format!("{name}.{ext}")).exists()) {
        name = format!("{date}_{copy}");
        copy += 1;
    }
    name
}
fn timecode(seconds: f64) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3600000,
        ms / 60000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

impl Core {
    fn new(root: PathBuf, directory: PathBuf) -> Result<Arc<Self>> {
        fs::create_dir_all(&directory)?;
        let listen = || -> Result<_> {
            let server = Arc::new(
                tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!(e.to_string()))?,
            );
            let port = server.server_addr().to_ip().context("Media server address missing")?.port();
            Ok((server, port))
        };
        let ((server, port), (audio, audio_port), (thumbnail, thumbnail_port)) = (listen()?, listen()?, listen()?);
        let core = Arc::new(Self {
            tools: Tools { root: root.clone() },
            root,
            directory: dunce::canonicalize(directory)?,
            state: Mutex::new(State {
                editors: HashMap::new(),
                analysis: json!({"busy":false,"progress":0,"message":"","id":null}),
                jobs: Vec::new(),
            }),
            recording: Mutex::new(Default::default()),
            processing: Mutex::new(()),
            port,
            audio_port,
            thumbnail_port,
            share_auth: Arc::new(Mutex::new(Default::default())),
        });
        for server in [server, audio, thumbnail] { web::serve(Arc::downgrade(&core), server); }
        Ok(core)
    }
    fn project_path(&self, id: &str) -> Result<PathBuf> {
        project::checked_name(id)?;
        let path = dunce::canonicalize(self.directory.join(id))
            .context("프로젝트를 찾을 수 없습니다. 목록을 새로고침하세요.")?;
        ensure!(
            path.parent() == Some(self.directory.as_path()) && path.is_file(),
            "Invalid project path"
        );
        Ok(path)
    }
    /// Loads a project, checks every source is still there and fills in its audio tracks.
    fn load_project(&self, path: &std::path::Path) -> Result<Value> {
        let mut project = project::load(path)?;
        for part in project::parts(&project) {
            let video = PathBuf::from(project::text(&part["video"])?);
            ensure!(video.is_file(), "원본 영상이 이동되거나 삭제됐습니다: {}", video.display());
        }
        if !project["audio_tracks"].is_array() {
            let video = PathBuf::from(project::text(&project["video"])?);
            project["audio_tracks"] = json!(media::audio_tracks(&self.tools.probe(&video)?));
        }
        Ok(project)
    }
    fn open(self: &Arc<Self>, id: &str) -> Result<()> {
        let path = self.project_path(id)?;
        let needs_preview = {
            let mut state = self.state.lock().unwrap();
            if state.editors.contains_key(id) {
                return Ok(());
            }
            let project = self.load_project(&path)?;
            let previews: Vec<_> = project::parts(&project).iter().map(|part| PathBuf::from(part["video"].as_str().unwrap_or_default())).collect();
            let ready = previews.iter().all(|preview| preview
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("mp4") || s.eq_ignore_ascii_case("webm") || s.eq_ignore_ascii_case("m4a")));
            let mut output = project.get("last_output").cloned().unwrap_or(Value::Null);
            if output.is_null() {
                let prefix = format!("{}-edited-", path.file_stem().unwrap().to_string_lossy());
                output = fs::read_dir(&self.directory)?
                    .filter_map(|entry| entry.ok())
                    .filter(|entry| {
                        entry.file_name().to_string_lossy().starts_with(&prefix)
                            && entry.path().extension().is_some_and(|ext| ext == "mp4")
                    })
                    .max_by_key(|entry| entry.metadata().and_then(|m| m.modified()).ok())
                    .map(|entry| json!(entry.path()))
                    .unwrap_or(Value::Null);
            }
            state.editors.insert(
                id.into(),
                Editor {
                    path,
                    project,
                    previews,
                    token: uuid::Uuid::new_v4().simple().to_string(),
                    state: json!({"busy":false,"message":"","output":output,"preview_ready":ready}),
                    waveform: None,
                    audio_directory: None,
                    audio_data: Value::Null,
                    undo: Vec::new(),
                    redo: Vec::new(),
                },
            );
            !ready
        };
        if needs_preview {
            self.render(id, false)?;
        }
        Ok(())
    }
    /// The timeline without one added recording.
    fn remove_part(&self, project: &Value, path: &std::path::Path, part_id: &str) -> Result<Value> {
        let result = project::filter(project, part_id, false)?;
        if result["video"] != project["video"] {
            // The removed recording was this project's own. Keep it in the library, with its
            // edits, unless another project already lists it.
            let listed = fs::read_dir(&self.directory)?.filter_map(|entry| entry.ok()).any(|entry| {
                entry.path() != path && entry.path().extension().is_some_and(|ext| ext == "json")
                    && fs::read(entry.path()).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                        .is_some_and(|other| !other["parts"].is_array() && other["video"] == project["video"])
            });
            if !listed {
                let mut own = project::filter(project, part_id, true)?;
                own.as_object_mut().context("Invalid project")?.remove("last_output");
                let name = available_recording_name(&self.directory, &path.file_stem().unwrap_or_default().to_string_lossy());
                project::save(&self.directory.join(format!("{name}.json")), &own)?;
            }
            // A cached preview belongs to the recording that left.
            for extension in ["preview.mp4", "preview.m4a"] {
                let preview = path.with_extension(extension);
                if preview.is_file() { fs::remove_file(preview)?; }
            }
        }
        Ok(result)
    }
    fn app_data(&self) -> &std::path::Path {
        self.directory.parent().unwrap_or(&self.directory)
    }
    fn render(self: &Arc<Self>, id: &str, export: bool) -> Result<()> {
        let (project, path) = {
            let mut state = self.state.lock().unwrap();
            let editor = state.editors.get_mut(id).context("Project missing")?;
            ensure!(editor.state["busy"] != true, "영상 처리 중입니다.");
            editor.state["busy"] = json!(true);
            editor.state["message"] = json!("영상을 처리하고 있습니다…");
            editor.state["progress"] = if export { json!(0) } else { Value::Null };
            (editor.project.clone(), editor.path.clone())
        };
        let core = self.clone();
        let id = id.to_owned();
        thread::spawn(move || {
            let result = (|| -> Result<()> {
                let previews = core.tools.previews(&project, &path)?;
                {
                    let mut state = core.state.lock().unwrap();
                    let editor = state.editors.get_mut(&id).context("Project missing")?;
                    editor.previews = previews;
                    editor.state["preview_ready"] = json!(true);
                }
                let output = if export
                    && project["clips"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|c| c["selected"] == true)
                {
                    let directory = platform::export_directory(core.directory.parent().unwrap_or(&core.directory))?;
                    Some(core.tools.export(&project, &path, &directory, &|progress, stage| {
                        if let Some(editor) = core.state.lock().unwrap().editors.get_mut(&id) {
                            editor.state["progress"] = json!(progress);
                            editor.state["message"] = json!(stage);
                        }
                    })?)
                } else {
                    None
                };
                let mut state = core.state.lock().unwrap();
                let editor = state.editors.get_mut(&id).context("Project missing")?;
                if let Some(output) = output {
                    let mut project = editor.project.clone();
                    project["last_output"] = json!(output);
                    project::save(&editor.path, &project)?;
                    editor.project = project;
                    editor.state["output"] = json!(output);
                    editor.state["message"] =
                        json!(format!("편집 영상 저장 완료: {}", output.display()));
                } else {
                    editor.state["message"] = json!(if export {
                        "선택된 구간이 없습니다. 웃음 기준값을 낮추거나 구간을 직접 선택하세요. 원본은 보존됩니다."
                    } else {
                        "프로젝트를 불러왔습니다."
                    });
                }
                Ok(())
            })();
            let mut state = core.state.lock().unwrap();
            if let Some(editor) = state.editors.get_mut(&id) {
                editor.state["busy"] = json!(false);
                if let Err(error) = result {
                    editor.state["message"] = json!(format!("{error:#}"));
                }
            }
        });
        Ok(())
    }
    fn current(&self) -> recording::Shared {
        self.recording.lock().unwrap().clone()
    }
    fn set_job(&self, id: &str, change: impl FnOnce(&mut Job)) {
        if let Some(job) = self.state.lock().unwrap().jobs.iter_mut().find(|job| job.id == id) {
            change(job);
        }
    }
    /// Removes a finished job, reports it in the sidebar and offers the new project to the UI.
    fn finish_job(&self, id: &str, video: Option<PathBuf>, message: String) {
        {
            let mut state = self.state.lock().unwrap();
            state.jobs.retain(|job| job.id != id);
            if let Some(name) = video.and_then(|video| video.with_extension("json").file_name().map(|name| name.to_string_lossy().into_owned())) {
                if state.analysis["busy"] != true {
                    state.analysis = json!({"busy":false,"progress":100,"message":message,"id":name});
                }
            }
        }
        let current = self.current();
        let mut record = current.lock().unwrap();
        if record.status["recording"] != true && record.status["busy"] != true {
            record.status["message"] = json!(message);
        }
    }
    /// Stops the live recording and saves it in the background, so a new one can start at once.
    fn stop_recording(self: &Arc<Self>, data: &Value) -> Result<()> {
        let auto_export = data.get("auto_export").map(|value| value.as_bool().context("Invalid auto export option")).transpose()?.unwrap_or(true);
        let padding = data.get("padding").cloned().unwrap_or(json!({}));
        let before = padding.get("before").map(project::number).transpose()?.unwrap_or(8.0);
        let after = padding.get("after").map(project::number).transpose()?.unwrap_or(3.0);
        project::make_clips(&[], 1.0, before, after)?;
        let (shared, replay) = {
            let mut current = self.recording.lock().unwrap();
            let replay = {
                let record = current.lock().unwrap();
                ensure!(record.status["recording"] == true && record.status["busy"] != true, "진행 중인 녹화가 없거나 이미 저장 중입니다.");
                record.status["replay"] == true
            };
            (std::mem::take(&mut *current), replay)
        };
        // Release the hotkey now; the next recording registers it while this one is still saving.
        let hotkey = shared.lock().unwrap().hotkey.take();
        drop(hotkey);
        let (id, name) = {
            let mut state = self.state.lock().unwrap();
            let date = recording_name(&self.directory);
            let mut name = date.clone();
            let mut copy = 2;
            while state.jobs.iter().any(|job| job.name == name) {
                name = format!("{date}_{copy}");
                copy += 1;
            }
            let id = format!("job-{}", stamp());
            state.jobs.push(Job { id: id.clone(), name: name.clone(), message: String::new(), failed: false, recording: shared.clone() });
            (id, name)
        };
        let core = self.clone();
        thread::spawn(move || {
            let result = (|| -> Result<(Option<PathBuf>, String)> {
                if replay {
                    replay::stop(&core.tools, &core.directory, &shared, &name, before, after, auto_export)?;
                    let record = shared.lock().unwrap();
                    let video = record.status["video"].as_str().map(PathBuf::from);
                    return Ok((video, project::text(&record.status["message"])?.to_owned()));
                }
                let folder = shared.lock().unwrap().folder.clone().unwrap_or_default();
                let (video, marks) = recording::finish(&core.tools, &shared)
                    .with_context(|| format!("원본 위치: {}", folder.display()))?;
                recording::report(&shared, 50, "분석 대기");
                let _turn = core.processing.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                recording::report(&shared, 50, "분석 중");
                let (path, _) = core.tools.analyze(&video, &core.directory, &marks, Some(&name), |progress, _| recording::report(&shared, media::percent(50, 99, f64::from(progress) / 99.0), "분석 중"))
                    .with_context(|| format!("녹화는 저장했지만 분석하지 못했습니다. 영상: {}", video.display()))?;
                Ok((Some(path), "녹화를 저장했습니다.".into()))
            })();
            match result {
                Ok((video, message)) => core.finish_job(&id, video, message),
                Err(error) => core.set_job(&id, |job| {
                    job.failed = true;
                    job.message = format!("{error:#}");
                }),
            }
        });
        Ok(())
    }
    fn can_close(&self) -> bool {
        let record = recording::snapshot(&self.current());
        let state = self.state.lock().unwrap();
        record["recording"] != true
            && record["busy"] != true
            && state.analysis["busy"] != true
            && state.jobs.iter().all(|job| job.failed)
            && !state.editors.values().any(|e| e.state["busy"] == true)
    }
    fn analyze(self: &Arc<Self>, video: PathBuf, manual: Vec<f64>) -> Result<()> {
        ensure!(
            project::valid_video(&video),
            "분석할 영상 파일의 전체 경로를 확인하세요."
        );
        {
            let mut state = self.state.lock().unwrap();
            ensure!(state.analysis["busy"] != true, "이미 분석 중입니다.");
            state.analysis =
                json!({"busy":true,"progress":0,"message":"분석을 시작합니다…","id":null});
        }
        let core = self.clone();
        thread::spawn(move || {
            let result = (|| -> Result<()> {
                let (path, _) =
                    core.tools
                        .analyze(&video, &core.directory, &manual, None, |progress, message| {
                            let mut state = core.state.lock().unwrap();
                            state.analysis["progress"] = json!(progress);
                            state.analysis["message"] = json!(message);
                        })?;
                let id = path
                    .file_name()
                    .unwrap()
                    .to_str()
                    .context("Invalid project name")?;
                core.open(id)?;
                let mut state = core.state.lock().unwrap();
                state.analysis["progress"] = json!(100);
                state.analysis["message"] =
                    json!("분석 완료. 클립을 확인한 뒤 필요할 때 영상을 내보내세요.");
                state.analysis["id"] = json!(id);
                Ok(())
            })();
            let mut state = core.state.lock().unwrap();
            state.analysis["busy"] = json!(false);
            if let Err(error) = result {
                state.analysis["message"] = json!(format!("{error:#}"));
            }
        });
        Ok(())
    }
    fn action(self: &Arc<Self>, data: &Value) -> Result<Value> {
        let id = project::text(&data["id"])?;
        self.open(id)?;
        let action = project::text(&data["action"])?;
        let payload = &data["payload"];
        if action == "folder" {
            let state = self.state.lock().unwrap();
            let output = PathBuf::from(project::text(&state.editors[id].state["output"])?);
            let parent = dunce::canonicalize(output.parent().context("Output directory missing")?)?;
            let export_dir = dunce::canonicalize(platform::export_directory(self.app_data())?)?;
            ensure!(
                output.is_file() && (parent == self.directory || parent == export_dir),
                "저장된 편집 영상을 찾을 수 없습니다."
            );
            // Opens the folder with the exported file selected.
            use std::os::windows::process::CommandExt;
            media::command("explorer.exe")
                .raw_arg(format!("/select,\"{}\"", output.display()))
                .spawn()?;
            return Ok(json!({"ok":true}));
        }
        if action == "undo" || action == "redo" {
            let (project, reshaped, can_undo, can_redo) = {
                let mut state = self.state.lock().unwrap();
                let editor = state.editors.get_mut(id).context("Project missing")?;
                ensure!(
                    editor.state["busy"] != true,
                    "영상 변환·저장 중입니다. 완료 후 다시 시도하세요."
                );
                let next = if action == "undo" {
                    editor.undo.pop().context("되돌릴 작업이 없습니다.")?
                } else {
                    editor.redo.pop().context("다시 실행할 작업이 없습니다.")?
                };
                let prev = std::mem::replace(&mut editor.project, next);
                if action == "undo" {
                    editor.redo.push(prev.clone());
                } else {
                    editor.undo.push(prev.clone());
                }
                project::save(&editor.path, &editor.project)?;
                let reshaped = prev["parts"] != editor.project["parts"]
                    || prev["video"] != editor.project["video"];
                if reshaped {
                    let undo = std::mem::take(&mut editor.undo);
                    let redo = std::mem::take(&mut editor.redo);
                    state.editors.remove(id);
                    drop(state);
                    self.open(id)?;
                    let mut state = self.state.lock().unwrap();
                    if let Some(editor) = state.editors.get_mut(id) {
                        editor.undo = undo;
                        editor.redo = redo;
                        editor.state["message"] = json!(if action == "undo" { "실행 취소했습니다." } else { "다시 실행했습니다." });
                    }
                    return Ok(json!({"ok":true,"reshaped":true}));
                }
                editor.state["message"] = json!(if action == "undo" { "실행 취소했습니다." } else { "다시 실행했습니다." });
                (
                    project::without_samples(&editor.project),
                    false,
                    !editor.undo.is_empty(),
                    !editor.redo.is_empty(),
                )
            };
            return Ok(json!({"ok":true,"reshaped":reshaped,"project":project,"can_undo":can_undo,"can_redo":can_redo}));
        }
        // Read the other recording before locking: probing it can take a moment.
        let other = if action == "insert" {
            let path = self.project_path(project::text(&payload["recording"])?)?;
            let mut other = self.load_project(&path)?;
            other["title"] = json!(path.file_stem().unwrap_or_default().to_string_lossy());
            Some(other)
        } else {
            None
        };
        let mut state = self.state.lock().unwrap();
        let editor = state.editors.get_mut(id).context("Project missing")?;
        ensure!(
            editor.state["busy"] != true,
            "영상 변환·저장 중입니다. 완료 후 다시 시도하세요."
        );
        let mut project = match action {
            "bookmark" => project::bookmark(&editor.project, payload)?,
            "reselect" => project::reselect(&editor.project, payload)?,
            "save" | "export" | "share_discord" | "share_youtube" => {
                project::validate_clips(&payload["clips"], project::duration(&editor.project)?)?;
                let mut project = editor.project.clone();
                project["clips"] = payload["clips"].clone();
                project
            }
            "insert" => {
                project::validate_clips(&payload["clips"], project::duration(&editor.project)?)?;
                let mut project = editor.project.clone();
                project["clips"] = payload["clips"].clone();
                // The selection matches the old track list, so apply it before joining.
                if let Some(selected) = payload.get("audio_enabled") { audio::validate_selection(&mut project, selected)?; }
                project["title"] = json!(editor.path.file_stem().unwrap_or_default().to_string_lossy());
                project::insert(&project, other.as_ref().context("Missing recording")?, project::number(&payload["at"])?)?
            }
            "remove" => {
                project::validate_clips(&payload["clips"], project::duration(&editor.project)?)?;
                let mut project = editor.project.clone();
                project["clips"] = payload["clips"].clone();
                if let Some(selected) = payload.get("audio_enabled") { audio::validate_selection(&mut project, selected)?; }
                self.remove_part(&project, &editor.path, project::text(&payload["part_id"])?)?
            }
            _ => anyhow::bail!("Unsupported project action"),
        };
        // Joining or removing a recording changes which media the editor plays.
        let reshaped = action == "insert" || action == "remove";
        if !reshaped {
            if let Some(selected) = payload.get("audio_enabled") { audio::validate_selection(&mut project, selected)?; }
        }
        let changed = project != editor.project;
        if changed {
            editor.undo.push(editor.project.clone());
            if editor.undo.len() > 50 {
                editor.undo.remove(0);
            }
            editor.redo.clear();
        }
        project::save(&editor.path, &project)?;
        editor.project = project;
        if reshaped {
            // Reopen from disk so previews, waveforms and media URLs match the new timeline.
            let undo = std::mem::take(&mut editor.undo);
            let redo = std::mem::take(&mut editor.redo);
            state.editors.remove(id);
            drop(state);
            self.open(id)?;
            if let Some(editor) = self.state.lock().unwrap().editors.get_mut(id) {
                editor.undo = undo;
                editor.redo = redo;
            }
            return Ok(json!({"ok":true}));
        }
        // Autosave runs often; keep the last export/processing message on screen.
        if action != "save" {
            editor.state["message"] = json!("선택을 저장했습니다.");
        }
        let response = if action == "bookmark" {
            json!({"project":project::without_samples(&editor.project),"seconds":payload["seconds"],"can_undo":!editor.undo.is_empty(),"can_redo":!editor.redo.is_empty()})
        } else {
            json!({"ok":true,"can_undo":!editor.undo.is_empty(),"can_redo":!editor.redo.is_empty()})
        };
        drop(state);
        if action == "export" {
            self.render(id, true)?;
        } else if action == "share_discord" || action == "share_youtube" {
            self.share_upload(id, action, payload)?;
        }
        Ok(response)
    }
    fn share_upload(self: &Arc<Self>, id: &str, target: &str, payload: &Value) -> Result<()> {
        let app_data = self.app_data().to_path_buf();
        let config = share::load_config(&app_data);
        if target == "share_discord" {
            let webhook = config["discord"]["webhook_url"].as_str().unwrap_or("");
            share::validate_discord_webhook(webhook)
                .context("디스코드 웹훅 URL이 설정되지 않았습니다. 설정에서 웹훅을 입력하세요.")?;
        } else {
            share::ensure_youtube_token(&app_data)?;
            share::youtube_upload_metadata(
                payload["title"].as_str().unwrap_or(""),
                payload["description"].as_str().unwrap_or(""),
                payload["privacy"].as_str().unwrap_or("unlisted"),
            )?;
        }
        let (project, path) = {
            let mut state = self.state.lock().unwrap();
            let editor = state.editors.get_mut(id).context("Project missing")?;
            ensure!(editor.state["busy"] != true, "영상 처리 중입니다.");
            ensure!(
                editor.project["clips"].as_array().unwrap().iter().any(|c| c["selected"] == true),
                "선택된 클립이 없습니다."
            );
            editor.state["busy"] = json!(true);
            editor.state["progress"] = json!(0);
            editor.state["message"] = json!("올릴 영상을 준비하고 있습니다…");
            editor.state["share"] = Value::Null;
            (editor.project.clone(), editor.path.clone())
        };
        let core = self.clone();
        let id = id.to_owned();
        let target = target.to_owned();
        let payload = payload.clone();
        thread::spawn(move || {
            let update = |progress: u32, stage: &str| {
                if let Some(editor) = core.state.lock().unwrap().editors.get_mut(&id) {
                    editor.state["progress"] = json!(progress.min(100));
                    editor.state["message"] = json!(stage);
                }
            };
            let result = (|| -> Result<Value> {
                let previews = core.tools.previews(&project, &path)?;
                if let Some(editor) = core.state.lock().unwrap().editors.get_mut(&id) {
                    editor.previews = previews;
                    editor.state["preview_ready"] = json!(true);
                }
                let work_dir = tempfile::tempdir_in(path.parent().unwrap())?;
                let exported = core.tools.export(&project, &path, work_dir.path(), &|pct, stage| {
                    update(pct * 50 / 100, &stage);
                })?;
                if target == "share_discord" {
                    let config = share::load_config(&app_data);
                    let webhook = config["discord"]["webhook_url"].as_str().unwrap_or("");
                    let max_mb = config["discord"]["max_mb"].as_u64().unwrap_or(10);
                    let target_bytes = share::discord_target_bytes(max_mb);
                    let mut upload_path = exported.clone();
                    let size = fs::metadata(&exported)?.len();
                    if size > target_bytes {
                        let duration = project["clips"].as_array().unwrap().iter()
                            .filter(|c| c["selected"] == true)
                            .filter_map(|c| Some(c["end"].as_f64()? - c["start"].as_f64()?))
                            .sum::<f64>();
                        let audio_only = project["audio_only"] == true;
                        let compressed = work_dir.path().join(exported.file_name().unwrap());
                        let compressed = if compressed == exported {
                            work_dir.path().join(format!("discord.{}", exported.extension().and_then(|e| e.to_str()).unwrap_or("mp4")))
                        } else {
                            compressed
                        };
                        update(50, "디스코드 용량에 맞게 압축하는 중…");
                        share::compress_for_discord(
                            &core.tools,
                            &exported,
                            &compressed,
                            duration,
                            target_bytes,
                            audio_only,
                            &|f| update(50 + (f * 30.0) as u32, "디스코드 용량에 맞게 압축하는 중…"),
                        )?;
                        upload_path = compressed;
                    }
                    let upload_start = if upload_path != exported { 80 } else { 55 };
                    update(upload_start, "디스코드에 올리는 중…");
                    let message = payload["message"].as_str().unwrap_or("");
                    share::upload_discord(webhook, &upload_path, message, &|f| {
                        let span = 99 - upload_start;
                        update(upload_start + (f * span as f64) as u32, "디스코드에 올리는 중…");
                    })?;
                    Ok(json!({ "target": "discord", "done": true, "message": "디스코드에 올렸습니다." }))
                } else {
                    let title = payload["title"].as_str().unwrap_or("AutoRecord");
                    let description = payload["description"].as_str().unwrap_or("");
                    let privacy = payload["privacy"].as_str().unwrap_or("unlisted");
                    update(50, "유튜브 업로드 준비 중…");
                    let url = share::upload_youtube(&app_data, &exported, title, description, privacy, &|f| {
                        update(52 + (f * 47.0) as u32, "유튜브에 올리는 중…");
                    })?;
                    Ok(json!({ "target": "youtube", "done": true, "url": url, "message": "유튜브에 올렸습니다." }))
                }
            })();
            let mut state = core.state.lock().unwrap();
            if let Some(editor) = state.editors.get_mut(&id) {
                editor.state["busy"] = json!(false);
                match result {
                    Ok(share_info) => {
                        editor.state["progress"] = json!(100);
                        editor.state["message"] = share_info["message"].clone();
                        editor.state["share"] = share_info;
                    }
                    Err(error) => {
                        editor.state["message"] = json!(format!("{error:#}"));
                    }
                }
            }
        });
        Ok(())
    }
    fn dispatch(self: &Arc<Self>, route: &str, data: &Value) -> Result<Value> {
        match route {
            "can_close" => Ok(json!(self.can_close())),
            "analysis" => Ok(self.state.lock().unwrap().analysis.clone()),
            "keyword_preview" => {
                let record = recording::snapshot(&self.current());
                ensure!(record["recording"] != true && record["busy"] != true, "녹화를 중지한 뒤 키워드를 테스트하세요.");
                speech::preview(&self.tools, data)
            }
            "recording" => {
                let current = self.current();
                if let Some(active) = data["preview_active"].as_bool() {
                    let mut record = current.lock().unwrap();
                    if let Some(input) = record.process.as_mut().and_then(|p| p.0.stdin.as_mut()) {
                        writeln!(input, "{}", if active { "preview-active" } else { "preview-idle" })?;
                    }
                }
                Ok(recording::snapshot(&current))
            },
            "recordings" => {
                let mut rows:Vec<_>=fs::read_dir(&self.directory)?.filter_map(|entry|entry.ok()).filter(|entry|entry.file_type().is_ok_and(|kind|kind.is_file()) && entry.path().extension().is_some_and(|ext|ext=="json")).map(|entry|{let path=entry.path();json!({"id":entry.file_name().to_string_lossy(),"name":path.file_stem().unwrap().to_string_lossy()})}).collect();
                rows.sort_by(|a, b| b["id"].as_str().cmp(&a["id"].as_str()));
                // Recordings still saving appear first under the name they will keep.
                let state = self.state.lock().unwrap();
                rows.retain(|row| !state.jobs.iter().any(|job| !job.failed && row["name"] == job.name.as_str()));
                let mut all: Vec<_> = state.jobs.iter().rev().map(|job| {
                    let record = job.recording.lock().unwrap();
                    let message = if job.failed { job.message.as_str() } else { record.status["stage"].as_str().unwrap_or("저장 중") };
                    json!({"id":job.id,"name":job.name,"pending":true,"failed":job.failed,"progress":record.status["progress"].as_u64().unwrap_or(0),"message":message})
                }).collect();
                all.append(&mut rows);
                Ok(json!(all))
            }
            "audio_devices" => {
                let output = media::command(self.root.join("native/recorder/bin/autorecord-recorder.exe")).arg("--audio-devices").output()?;
                ensure!(output.status.success(), "오디오 장치를 가져오지 못했습니다: {}", String::from_utf8_lossy(&output.stderr));
                Ok(serde_json::from_slice(&output.stdout)?)
            }
            "project_audio" => {
                let id = project::text(&data["id"])?;
                self.open(id)?;
                let mut state = self.state.lock().unwrap();
                let editor = state.editors.get_mut(id).unwrap();
                if !editor.audio_data.is_null() {
                    let mut result = editor.audio_data.clone();
                    if let Some(rows) = result.as_array_mut() {
                        for row in rows { row["url"] = json!(format!("http://127.0.0.1:{}/{}/audio/{}", self.audio_port, editor.token, row["index"])); }
                    }
                    return Ok(result);
                }
                let directory = tempfile::tempdir()?;
                let folder = directory.path().to_path_buf();
                editor.audio_directory = Some(directory);
                editor.audio_data = json!({"busy":true});
                let project = editor.project.clone();
                let core = self.clone();
                let id = id.to_owned();
                let token = editor.token.clone();
                thread::spawn(move || {
                    let result = audio::prepare(&core.tools, &project, &folder).unwrap_or_else(|e| json!({"error":format!("{e:#}")}));
                    if let Some(editor) = core.state.lock().unwrap().editors.get_mut(&id).filter(|e| e.token == token) { editor.audio_data = result; }
                });
                Ok(json!({"busy":true}))
            }
            "monitors" | "capture_sources" | "capture_preview" => {
                let output = media::command(
                    self.root
                        .join("native/recorder/bin/autorecord-recorder.exe"),
                )
                .args(if route == "monitors" { vec!["--monitors"] } else {
                    let kind = data["kind"].as_str().context("Missing source type")?;
                    ensure!(matches!(kind, "monitor" | "window"), "Invalid source type");
                    if route == "capture_preview" {
                        let id = data["id"].as_str().context("Missing source ID")?;
                        ensure!(id.parse::<usize>().is_ok_and(|id| id > 0), "Invalid source ID");
                        vec!["--preview", kind, id]
                    } else { vec!["--sources", kind] }
                })
                .output()?;
                ensure!(
                    output.status.success(),
                    "화면 목록을 가져오지 못했습니다: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                Ok(serde_json::from_slice(&output.stdout)?)
            }
            "pick" => Ok(
                json!({"path":platform::pick_video()?.map(|p|p.to_string_lossy().into_owned()).unwrap_or_default()}),
            ),
            "record_start" => recording::start(&self.root, &self.directory, &self.current(), data),
            "record_threshold" => {
                let threshold = recording::threshold(data)?;
                let hits = data.get("hits").map(|_| recording::hits(data)).transpose()?;
                let rate = data.get("checks_per_second").map(|_| recording::checks_per_second(data)).transpose()?;
                let current = self.current();
                let mut record = current.lock().unwrap();
                if let Some(rate) = rate { record.status["checks_per_second"] = json!(rate); }
                record.status["threshold"] = json!(threshold);
                if let Some(hits) = hits { record.status["hits"] = json!(hits); }
                Ok(json!({"ok":true}))
            }
            "record_bookmark" => recording::bookmark(&self.current()),
            "dismiss_job" => {
                let id = project::text(&data["id"])?;
                self.state.lock().unwrap().jobs.retain(|job| !(job.failed && job.id == id));
                Ok(json!({"ok":true}))
            }
            "open_folder" => {
                let directory = platform::export_directory(self.app_data())?;
                media::command("explorer.exe").arg(directory).spawn()?;
                Ok(json!({"ok":true}))
            }
            "open_url" => {
                platform::open_url(project::text(&data["url"])?)?;
                Ok(json!({"ok":true}))
            }
            "share_config" => Ok(share::sanitize_config(&share::load_config(self.app_data()))),
            "share_save" => share::update_config(self.app_data(), data),
            "pick_client_secret" => {
                let Some(path) = platform::pick_json()? else {
                    return Ok(json!({"cancelled": true}));
                };
                let raw = fs::read_to_string(&path).context("client_secret.json을 읽지 못했습니다.")?;
                let (client_id, client_secret) = share::parse_client_secret(&raw)?;
                share::update_config(
                    self.app_data(),
                    &json!({"youtube": {"client_id": client_id, "client_secret": client_secret}}),
                )
            }
            "youtube_auth" => {
                share::start_youtube_oauth(self.app_data().to_path_buf(), self.share_auth.clone())?;
                Ok(json!({"ok": true}))
            }
            "youtube_auth_status" => {
                let flow = self.share_auth.lock().unwrap();
                let config = share::sanitize_config(&share::load_config(self.app_data()));
                Ok(json!({
                    "busy": flow.busy,
                    "connected": flow.connected || config["youtube"]["connected"] == true,
                    "message": flow.message,
                    "error": flow.error,
                    "config": config,
                }))
            }
            "youtube_auth_cancel" => {
                share::cancel_youtube_oauth(&self.share_auth);
                Ok(json!({"ok": true}))
            }
            "record_stop" => {
                self.stop_recording(data)?;
                Ok(json!({"ok":true}))
            }
            "analyze" => {
                let record = recording::snapshot(&self.current());
                ensure!(
                    record["recording"] != true && record["busy"] != true,
                    "녹화를 중지한 뒤 분석하세요."
                );
                let video = dunce::canonicalize(project::text(&data["video"])?)?;
                let manual = data
                    .get("manual_bookmarks")
                    .map(|v| {
                        v.as_array()
                            .context("Invalid bookmarks")
                            .and_then(|a| a.iter().map(project::number).collect::<Result<Vec<_>>>())
                    })
                    .transpose()?
                    .unwrap_or_default();
                self.analyze(video, manual)?;
                Ok(json!({"ok":true}))
            }
            "project_waveform" => {
                let id = project::text(&data["id"])?;
                self.open(id)?;
                let mut state = self.state.lock().unwrap();
                let editor = state.editors.get_mut(id).context("Project missing")?;
                if let Some(waveform) = &editor.waveform { return Ok(waveform.clone()); }
                editor.waveform = Some(json!({"busy":true}));
                let project = editor.project.clone();
                let id = id.to_owned();
                let token = editor.token.clone();
                let core = self.clone();
                thread::spawn(move || {
                    let result = core.tools.waveform(&project).unwrap_or_else(|error| json!({"error":format!("{error:#}")}));
                    if let Some(editor) = core.state.lock().unwrap().editors.get_mut(&id).filter(|e| e.token == token) { editor.waveform = Some(result); }
                });
                Ok(json!({"busy":true}))
            }
            "open" | "project" | "project_scores" => {
                let id = project::text(&data["id"])?;
                self.open(id)?;
                let state = self.state.lock().unwrap();
                let editor = &state.editors[id];
                if route == "project_scores" {
                    return project::graph(&editor.project);
                }
                let mut result = editor.state.clone();
                result["id"] = json!(id);
                result["can_undo"] = json!(!editor.undo.is_empty());
                result["can_redo"] = json!(!editor.redo.is_empty());
                result["project"] = project::without_samples(&editor.project);
                result["video_url"] = json!(format!(
                    "http://127.0.0.1:{}/{}/video",
                    self.port, editor.token
                ));
                result["thumbnail_url"] = json!(format!("http://127.0.0.1:{}/{}/video", self.thumbnail_port, editor.token));
                if editor.project["parts"].is_array() {
                    let mut start = 0.0;
                    let parts: Vec<_> = project::parts(&editor.project).iter().enumerate().map(|(index, part)| {
                        let (from, to) = (part["in"].as_f64().unwrap_or(0.0), part["out"].as_f64().unwrap_or(0.0));
                        let url = |port: u16| format!("http://127.0.0.1:{port}/{}/video/{index}", editor.token);
                        let row = json!({"part_id":part["part_id"],"title":part["title"],"start":start,"in":from,"out":to,"url":url(self.port),"thumbnail":url(self.thumbnail_port)});
                        start += to - from;
                        row
                    }).collect();
                    result["video_url"] = parts[0]["url"].clone();
                    result["parts"] = json!(parts);
                }
                Ok(result)
            }
            "project_action" => self.action(data),
            "details" | "delete" => {
                let id = project::text(&data["id"])?;
                let path = self.project_path(id)?;
                let project = project::load(&path)?;
                let video = PathBuf::from(project::text(&project["video"])?);
                if route == "details" {
                    return Ok(json!({"video":video,"exists":video.is_file()}));
                }
                ensure!(data["confirm"] == true, "삭제 확인이 필요합니다.");
                let original = data
                    .get("original")
                    .map(|v| v.as_bool().context("Invalid delete option"))
                    .transpose()?
                    .unwrap_or(false);
                let mut state = self.state.lock().unwrap();
                ensure!(
                    !state
                        .editors
                        .get(id)
                        .is_some_and(|e| e.state["busy"] == true),
                    "영상 변환·저장 중에는 삭제할 수 없습니다."
                );
                if original {
                    ensure!(
                        data["video_confirmation"] == json!(video) && project::valid_video(&video),
                        "원본 영상 경로를 확인해 주세요."
                    );
                    // A joined timeline in another project still needs this file.
                    for entry in fs::read_dir(&self.directory)?.filter_map(|entry| entry.ok()) {
                        let other = entry.path();
                        if other == path || other.extension().is_none_or(|ext| ext != "json") { continue; }
                        let used = fs::read(&other).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                            .is_some_and(|other| other["video"] == json!(video) || other["parts"].as_array().is_some_and(|parts| parts.iter().any(|part| part["video"] == json!(video))));
                        ensure!(!used, "다른 타임라인({})에서 사용 중인 원본이라 지울 수 없습니다.", other.file_stem().unwrap().to_string_lossy());
                    }
                    fs::remove_file(&video)?;
                }
                let prefix = format!("{}.", path.file_stem().unwrap().to_string_lossy());
                let previews: Vec<_> = fs::read_dir(&self.directory)?.filter_map(|entry| entry.ok()).filter(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    name.starts_with(&prefix) && (name.ends_with(".preview.mp4") || name.ends_with(".preview.m4a"))
                }).map(|entry| entry.path()).collect();
                for related in previews.into_iter().chain([path.with_extension("csv")]) {
                    if related.exists() {
                        ensure!(
                            dunce::canonicalize(&related)?.parent()
                                == Some(self.directory.as_path()),
                            "프로젝트 폴더 밖의 파일은 삭제할 수 없습니다."
                        );
                        fs::remove_file(related)?;
                    }
                }
                fs::remove_file(path)?;
                state.editors.remove(id);
                Ok(json!({"ok":true}))
            }
            _ => anyhow::bail!("Unsupported desktop request"),
        }
    }
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    ensure!(
        args.len() == 5 && args[1] == "--root" && args[3] == "--directory",
        "Usage: autorecord-backend --root RESOURCES --directory PROJECTS"
    );
    let core = Core::new(dunce::canonicalize(&args[2])?, PathBuf::from(&args[4]))?;
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let result = (|| -> Result<Value> {
            let request: Value = serde_json::from_str(&line?)?;
            core.dispatch(
                project::text(&request["route"])?,
                request.get("data").unwrap_or(&json!({})),
            )
        })();
        let response = match result {
            Ok(result) => json!({"result":result}),
            Err(error) => json!({"error":format!("{error:#}")}),
        };
        writeln!(output, "{response}")?;
        output.flush()?;
    }
    Ok(())
}
