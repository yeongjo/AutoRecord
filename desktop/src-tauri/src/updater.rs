use crate::Worker;
use serde_json::json;
use std::sync::Mutex;
use tauri::{Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Default)]
pub struct UpdateState {
    pending: Mutex<Option<(Update, Vec<u8>)>>,
    checking: Mutex<bool>,
}

#[tauri::command]
pub async fn prepare_update(app: tauri::AppHandle) -> Result<Option<String>, String> {
    if cfg!(debug_assertions) { return Ok(None); }
    let state = app.state::<UpdateState>();
    {
        let mut checking = state.checking.lock().map_err(|e| e.to_string())?;
        if *checking { return Ok(None); }
        if let Some((update, _)) = state.pending.lock().map_err(|e| e.to_string())?.as_ref() {
            return Ok(Some(update.version.clone()));
        }
        *checking = true;
    }
    let result = async {
        let update = app.updater_builder().timeout(std::time::Duration::from_secs(120))
            .build().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?;
        let Some(update) = update else { return Ok(None); };
        let _ = app.emit("update-available", &update.version);
        let bytes = update.download(|_, _| {}, || {}).await.map_err(|e| e.to_string())?;
        let version = update.version.clone();
        *state.pending.lock().map_err(|e| e.to_string())? = Some((update, bytes));
        Ok(Some(version))
    }.await;
    *state.checking.lock().map_err(|e| e.to_string())? = false;
    result
}

#[tauri::command]
pub async fn install_update(app: tauri::AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        // Hold the request lock until the installer exits this process, so no work can start.
        let state = app.state::<Worker>();
        let mut worker = state.lock().map_err(|e| e.to_string())?;
        if let Some(backend) = worker.as_mut() {
            if backend.request("can_close", json!({}))? != true {
                return Err("녹화·분석·내보내기가 끝난 뒤 업데이트해 주세요.".into());
            }
        }
        let updates = app.state::<UpdateState>();
        let pending = updates.pending.lock().map_err(|e| e.to_string())?;
        let (update, bytes) = pending.as_ref().ok_or("다운로드된 업데이트가 없습니다.")?;
        worker.take();
        update.install(bytes).map_err(|e| e.to_string())?;
        Ok(())
    }).await.map_err(|e| e.to_string())?
}
