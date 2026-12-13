use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use wasapi::{DeviceEnumerator, Direction, Role};

pub fn list() -> Result<Value> {
    wasapi::initialize_mta().ok()?;
    let enumerator = DeviceEnumerator::new()?;
    let default = enumerator.get_default_device(&Direction::Render).ok().and_then(|d| d.get_id().ok());
    let communications = enumerator.get_default_device_for_role(&Direction::Render, &Role::Communications).ok().and_then(|d| d.get_id().ok());
    let devices = enumerator.get_device_collection(&Direction::Render)?;
    let mut result = Vec::new();
    for index in 0..devices.get_nbr_devices()? {
        let device = devices.get_device_at_index(index)?;
        let id = device.get_id()?;
        result.push(json!({"default":default.as_ref() == Some(&id), "communications":communications.as_ref() == Some(&id), "id":id,"name":device.get_friendlyname()?}));
    }
    Ok(json!(result))
}

pub fn selected(options: &Value) -> Result<Vec<Value>> {
    let mode = options.get("audio_capture_mode").map(|v| v.as_str().context("Invalid audio capture mode")).transpose()?.unwrap_or("system");
    ensure!(matches!(mode, "system" | "device" | "device_compensated"), "Invalid audio capture mode");
    if mode == "system" {
        return Ok(vec![json!({"id":"", "name":"전체 시스템 소리"})]);
    }
    let devices = list()?;
    let available = devices.as_array().unwrap();
    if let Some(ids) = options.get("audio_outputs") {
        let ids = ids.as_array().context("Invalid audio outputs")?;
        ensure!(!ids.is_empty() && ids.len() <= 16, "Select 1–16 audio outputs");
        let mut selected = Vec::new();
        for id in ids {
            let id = id.as_str().context("Invalid audio output ID")?;
            ensure!(!selected.iter().any(|d: &Value| d["id"] == id), "Duplicate audio output");
            selected.push(available.iter().find(|d| d["id"] == id).context("Selected audio output is unavailable")?.clone());
        }
        Ok(selected)
    } else {
        let selected: Vec<_> = available.iter().filter(|d| d["default"] == true || d["communications"] == true).cloned().collect();
        ensure!(!selected.is_empty(), "No default audio output available");
        Ok(selected)
    }
}

pub fn mono(bytes: &mut [u8]) {
    for frame in bytes.chunks_exact_mut(8) {
        let left = f32::from_le_bytes(frame[..4].try_into().unwrap());
        let right = f32::from_le_bytes(frame[4..].try_into().unwrap());
        let sample = ((left + right) * 0.5).to_le_bytes();
        frame[..4].copy_from_slice(&sample);
        frame[4..].copy_from_slice(&sample);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn system_capture_is_default_and_does_not_require_output_devices() {
        for options in [serde_json::json!({}), serde_json::json!({"audio_capture_mode":"system","audio_outputs":["disconnected"]})] {
            let selected = super::selected(&options).unwrap();
            assert_eq!(selected.len(), 1);
            assert_eq!(selected[0]["id"], "");
        }
        for mode in [serde_json::json!("unknown"), serde_json::json!(true)] {
            assert!(super::selected(&serde_json::json!({"audio_capture_mode":mode})).is_err());
        }
    }

    #[test]
    fn mono_centers_both_channels() {
        let mut bytes = [1.0f32.to_le_bytes(), 0.0f32.to_le_bytes()].concat();
        super::mono(&mut bytes);
        assert_eq!(bytes, [0.5f32.to_le_bytes(), 0.5f32.to_le_bytes()].concat());
    }
}
