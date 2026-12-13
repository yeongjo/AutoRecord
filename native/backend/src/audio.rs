use crate::{media::{self, Tools}, project};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::path::Path;

pub fn validate_selection(project: &mut Value, selected: &Value) -> Result<()> {
    let selected = selected.as_array().context("Invalid audio selection")?;
    let tracks = project["audio_tracks"].as_array_mut().context("Missing audio tracks")?;
    ensure!(selected.len() == tracks.len() && selected.iter().all(Value::is_boolean), "Invalid audio selection");
    for (track, enabled) in tracks.iter_mut().zip(selected) { track["enabled"] = enabled.clone(); }
    Ok(())
}

pub fn prepare(tools: &Tools, project: &Value, directory: &Path) -> Result<Value> {
    let tracks = project["audio_tracks"].as_array().context("Missing audio tracks")?;
    let mut result = Vec::new();
    for track in tracks {
        let index = track["index"].as_u64().filter(|i| *i < 128).context("Invalid audio stream")?;
        let output = directory.join(format!("{index}.m4a"));
        if project["parts"].is_array() {
            tools.timeline_audio(project, Some(project::text(&track["name"])?), &output)?;
        } else {
            tools.ffmpeg(&media::strings(&["-n", "-i", project::text(&project["video"])?, "-map", &format!("0:a:{index}"), "-vn", "-c:a", "aac", "-b:a", "192k", output.to_str().unwrap()]))?;
        }
        let waveform = tools.waveform(&json!({"video":output,"duration":project["duration"]}))?;
        result.push(json!({"index":index,"name":track["name"],"waveform":waveform}));
    }
    Ok(json!(result))
}

pub fn export_args(project: &Value) -> Result<Vec<String>> {
    let Some(tracks) = project.get("audio_tracks").and_then(Value::as_array) else { return Ok(media::strings(&["-map", if project["audio_only"] == true { "0:a:0" } else { "0:a?" }])); };
    let indices = tracks.iter().filter(|t| t["enabled"] != false).map(|t| t["index"].as_u64().filter(|i| *i < 128).context("Invalid audio stream")).collect::<Result<Vec<_>>>()?;
    if indices.is_empty() { return Ok(media::strings(&["-an"])); }
    if indices.len() == 1 { return Ok(media::strings(&["-map", &format!("0:a:{}", indices[0])])); }
    let inputs: String = indices.iter().map(|i| format!("[0:a:{i}]")).collect();
    Ok(media::strings(&["-filter_complex", &format!("{inputs}amix=inputs={}:duration=longest:normalize=0,alimiter=limit=0.98:level=false[selected_audio]", indices.len()), "-map", "[selected_audio]"]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selections_exclude_preview_mix_and_muted_tracks() {
        let info = json!({"streams":[{"codec_type":"audio","tags":{"handler_name":"AutoRecord Preview Mix"}},{"codec_type":"audio","tags":{"handler_name":"Game"}},{"codec_type":"audio","tags":{"handler_name":"Chat"}}]});
        let mut project = json!({"audio_tracks":media::audio_tracks(&info)});
        assert_eq!(project["audio_tracks"][0]["index"], 1);
        validate_selection(&mut project, &json!([false, true])).unwrap();
        assert_eq!(export_args(&project).unwrap(), ["-map", "0:a:2"]);
        assert!(validate_selection(&mut project, &json!([true])).is_err());
        validate_selection(&mut project, &json!([false, false])).unwrap();
        assert_eq!(export_args(&project).unwrap(), ["-an"]);
    }
    #[test]
    fn mixes_arbitrary_number_of_tracks() {
        assert!(media::audio_mix(3, 1).starts_with("[1:a][2:a][3:a]amix=inputs=3:"));
        assert!(!media::valid_audio_source("output_../file"));
        assert!(media::valid_audio_source("output_15"));
    }

    #[test]
    fn three_outputs_keep_names_waveforms_and_export_only_the_enabled_sound() {
        let tools = Tools { root: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..") };
        let folder = tempfile::tempdir().unwrap();
        let tracks = json!([{"track":"desktop","name":"SteelSeries Game"},{"track":"output_1","name":"SteelSeries Chat"},{"track":"microphone","name":"마이크"}]);
        std::fs::write(folder.path().join("audio-tracks.json"), serde_json::to_vec(&tracks).unwrap()).unwrap();
        let sources: Vec<_> = ["desktop", "output_1", "microphone"].iter().enumerate().map(|(index, track)| {
            let path = folder.path().join(format!("{track}.f32le"));
            let amplitude = if index == 1 { 0.0f32 } else { 0.25f32 };
            std::fs::write(&path, amplitude.to_le_bytes().repeat(48000 * 2)).unwrap();
            path
        }).collect();
        let video = folder.path().join("recording.m4a");
        tools.save_audio(&sources, &video, 1.0, &|_| {}).unwrap();
        let info = tools.probe(&video).unwrap();
        let mut project = json!({"video":video,"audio_only":true,"duration":1,"clips":[{"start":0,"end":1,"selected":true}],"audio_tracks":media::audio_tracks(&info)});
        assert_eq!(project["audio_tracks"].as_array().unwrap().len(), 3);
        assert_eq!(project["audio_tracks"][1]["name"], "SteelSeries Chat");
        let previews = tempfile::tempdir().unwrap();
        let prepared = prepare(&tools, &project, previews.path()).unwrap();
        assert_eq!(prepared.as_array().unwrap().len(), 3);
        assert!(prepared[1]["waveform"]["peaks"].as_array().unwrap().iter().all(|n| n.as_f64().unwrap() == 0.0));
        validate_selection(&mut project, &json!([false, true, false])).unwrap();
        let exported = tools.export(&project, &folder.path().join("edited.m4a"), folder.path(), &|_, _| {}).unwrap();
        assert_eq!(tools.probe(&exported).unwrap()["streams"].as_array().unwrap().len(), 1);
        let waveform = tools.waveform(&json!({"video":exported,"duration":1})).unwrap();
        assert!(waveform["peaks"].as_array().unwrap().iter().all(|n| n.as_f64().unwrap() == 0.0));
    }
}
