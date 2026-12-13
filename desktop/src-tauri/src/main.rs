#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::Mutex,
};

struct Backend {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Backend {
    fn start(app: &tauri::AppHandle) -> Result<Self, String> {
        use tauri::Manager;
        let root = if cfg!(debug_assertions) {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
        } else {
            app.path().resource_dir().map_err(|e| e.to_string())?.join("runtime")
        };
        let directory = if cfg!(debug_assertions) { root.join("bookmarks") }
            else { app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("bookmarks") };
        let mut command = Command::new(root.join("native/backend/bin/autorecord-backend.exe"));
        command
            .arg("--root")
            .arg(&root)
            .arg("--directory")
            .arg(directory)
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("분석 프로그램을 시작하지 못했습니다: {e}"))?;
        let input = child.stdin.take().ok_or("분석 입력 연결 실패")?;
        let output = BufReader::new(child.stdout.take().ok_or("분석 출력 연결 실패")?);
        Ok(Self {
            child,
            input,
            output,
        })
    }

    fn request(&mut self, route: &str, data: Value) -> Result<Value, String> {
        if ![
            "recordings",
            "analysis",
            "open",
            "details",
            "pick",
            "keyword_preview",
            "analyze",
            "can_close",
            "recording", "monitors", "capture_sources", "capture_preview", "audio_devices", "record_start", "record_stop", "record_bookmark", "record_threshold",
            "project", "project_action", "project_scores", "project_waveform", "project_audio", "delete", "dismiss_job", "open_folder",
            "open_url", "share_config", "share_save", "pick_client_secret", "youtube_auth", "youtube_auth_status", "youtube_auth_cancel",
        ]
        .contains(&route)
        {
            return Err("지원하지 않는 요청입니다.".into());
        }
        writeln!(self.input, "{}", json!({"route": route, "data": data}))
            .map_err(|e| e.to_string())?;
        self.input.flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        if self
            .output
            .read_line(&mut line)
            .map_err(|e| e.to_string())?
            == 0
        {
            return Err("분석 프로그램이 종료됐습니다. 앱을 다시 실행하세요.".into());
        }
        let response: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        if let Some(error) = response.get("error") {
            return Err(error.as_str().unwrap_or("분석 오류").into());
        }
        response
            .get("result")
            .cloned()
            .ok_or_else(|| "분석 응답이 올바르지 않습니다.".into())
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

type Worker = Mutex<Option<Backend>>;

#[tauri::command]
async fn backend_request(
    app: tauri::AppHandle,
    route: String,
    data: Value,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        let state = app.state::<Worker>();
        let mut worker = state.lock().map_err(|_| "분석 연결 오류")?;
        if worker.is_none() {
            *worker = Some(Backend::start(&app)?);
        }
        worker.as_mut().unwrap().request(&route, data)
    })
    .await
    .map_err(|e| e.to_string())?
}

mod updater;

fn main() {
    use tauri::Manager;
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updater::UpdateState::default())
        .manage(Mutex::new(None::<Backend>))
        .invoke_handler(tauri::generate_handler![backend_request, updater::prepare_update, updater::install_update])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<Worker>();
                let can_close = match state.try_lock() {
                    Ok(mut worker) => match worker.as_mut() {
                        Some(worker) => worker
                            .request("can_close", json!({}))
                            .map(|v| v == true)
                            .unwrap_or(true),
                        None => true,
                    },
                    Err(_) => false,
                };
                if !can_close {
                    use tauri::Emitter;
                    api.prevent_close();
                    let _ = window.emit("close-blocked", ());
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("AutoRecord 앱을 시작하지 못했습니다.")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                if let Ok(mut worker) = app.state::<Worker>().lock() {
                    worker.take();
                }
            }
        });
}
