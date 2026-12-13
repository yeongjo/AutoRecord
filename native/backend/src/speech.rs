use crate::{media::{self, Tools}, recording::{self, Shared}};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{collections::HashMap, fs, io::{Seek, SeekFrom}, path::Path, process::Stdio, sync::{mpsc, Arc, Mutex}, thread};

const WINDOW_SECONDS: u64 = 12;

pub fn keywords(data: &Value) -> Result<Vec<String>> {
    let Some(value) = data.get("keywords") else { return Ok(Vec::new()); };
    let values = value.as_array().context("Invalid keywords")?;
    ensure!(values.len() <= 100, "키워드는 최대 100개까지 등록할 수 있습니다.");
    let mut words = Vec::new();
    for value in values {
        let word = value.as_str().context("Invalid keyword")?.trim();
        ensure!(!word.is_empty() && word.chars().count() <= 40, "키워드는 1~40자로 입력하세요.");
        ensure!(!normalize(word).is_empty(), "키워드에는 글자나 숫자가 필요합니다.");
        if !words.iter().any(|saved| saved == word) { words.push(word.to_owned()); }
    }
    Ok(words)
}

fn normalize(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}
fn matches(text: &str, words: &[String]) -> bool {
    !matched_keywords(text, words).is_empty()
}
fn matched_keywords(text: &str, words: &[String]) -> Vec<String> {
    let text = normalize(text);
    let chars: Vec<char> = text.chars().collect();
    words.iter().filter(|word| { let word = normalize(word); !word.is_empty() && (text.contains(&word) || recognition_aliases(&word).iter().any(|alias| text.contains(alias)) || near_pronunciation(&chars, &word)) }).cloned().collect()
}

// #381 benchmark rule: an equal-length Hangul span differing by exactly one whitelisted jamo
// in the same slot. No insertion/deletion or onset<->coda moves, so 신발 never matches 시발.
const NEAR_JAMO: [&[&str]; 3] = [
    &["ㄱㄲㅋ", "ㄷㄸㅌ", "ㅂㅃㅍ", "ㅅㅆ", "ㅈㅉㅊ"],
    &["ㅐㅔ", "ㅒㅖ", "ㅐㅒ", "ㅔㅖ", "ㅚㅙㅞ"],
    &["ㄱㄲㅋ", "ㅂㅍ", "ㄷㅅㅆㅈㅊㅌㅎ"],
];
const JAMO: [&str; 3] = ["ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ", "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ", "_ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ"];
fn jamo(c: char) -> Option<[char; 3]> {
    let n = (c as u32).checked_sub(0xAC00).filter(|n| *n < 11172)? as usize;
    let pick = |slot: usize, i: usize| JAMO[slot].chars().nth(i).unwrap();
    Some([pick(0, n / 588), pick(1, n / 28 % 21), pick(2, n % 28)])
}
fn near_pronunciation(text: &[char], word: &str) -> bool {
    let Some(word) = word.chars().map(jamo).collect::<Option<Vec<_>>>() else { return false; };
    text.windows(word.len()).any(|span| {
        let Some(span) = span.iter().copied().map(jamo).collect::<Option<Vec<_>>>() else { return false; };
        let mut edits = span.iter().zip(&word).flat_map(|(x, y)| (0..3).map(move |slot| (slot, x[slot], y[slot]))).filter(|(_, a, b)| a != b);
        matches!((edits.next(), edits.next()), (Some((slot, a, b)), None) if NEAR_JAMO[slot].iter().any(|group| group.contains(a) && group.contains(b)))
    })
}

// shortcut: aliases measured in the user's recording that the near-pronunciation rule cannot express.
fn recognition_aliases(word: &str) -> &'static [&'static str] {
    match word {
        "개웃겨" => &["깨웃겨"],
        "개버러지" => &["개벌어지"],
        _ => &[],
    }
}

pub fn preview(tools: &Tools, data: &Value) -> Result<Value> {
    let words = keywords(data)?;
    let folder = tempfile::tempdir()?;
    let raw = folder.path().join("preview.f32le");
    let (rate, seconds, duration, done) = if let Some(path) = data.get("path") {
        let path = Path::new(path.as_str().context("Invalid media path")?);
        ensure!(path.is_file() && crate::project::valid_video(path), "영상 또는 음성 파일을 선택하세요.");
        let probe = tools.probe(path)?;
        ensure!(probe["streams"].as_array().is_some_and(|streams| streams.iter().any(|s| s["codec_type"] == "audio")), "선택한 파일에 소리가 없습니다.");
        let duration = probe["format"]["duration"].as_str().and_then(|v| v.parse::<f64>().ok()).context("파일 길이를 읽지 못했습니다.")?;
        let start = data["seconds"].as_f64().context("Invalid preview time")?;
        ensure!(duration.is_finite() && duration > 0.0 && start.is_finite() && start >= 0.0 && start < duration, "Invalid preview time");
        let length = (duration - start).min(WINDOW_SECONDS as f64);
        let microphone = probe["streams"].as_array().unwrap().iter().find(|s| s["codec_type"] == "audio" && matches!(s["tags"]["handler_name"].as_str(), Some("마이크" | "Microphone" | "microphone")));
        let mut convert = media::Process(media::command(tools.path("ffmpeg")?)
            .args(["-v", "error", "-nostdin", "-ss", &start.to_string(), "-i"]).arg(path)
            .args(microphone.and_then(|s| s["index"].as_u64()).map(|index| vec!["-map".to_owned(), format!("0:{index}")]).unwrap_or_default())
            .args(["-t", &length.to_string(), "-vn", "-ar", "16000", "-ac", "1", "-f", "f32le"])
            .arg(&raw).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ensure!(media::wait(&mut convert.0, 15)?.success(), "영상에서 소리를 읽지 못했습니다.");
        (16000, start + length, Some(duration), start + length >= duration - 0.01)
    } else {
        let rate = data["sample_rate"].as_u64().filter(|v| (8000..=96000).contains(v)).context("Invalid microphone sample rate")?;
        let samples = data["samples"].as_array().context("Invalid microphone audio")?;
        ensure!(!samples.is_empty() && samples.len() <= rate as usize * WINDOW_SECONDS as usize, "마이크 오디오는 최대 12초까지 보낼 수 있습니다.");
        let mut bytes = Vec::with_capacity(samples.len()*4);
        for sample in samples {
            let sample = sample.as_f64().filter(|v| v.is_finite() && v.abs() <= 16.0).context("Invalid microphone sample")?;
            bytes.extend_from_slice(&(sample as f32).to_le_bytes());
        }
        fs::write(&raw, bytes)?;
        (rate, samples.len() as f64 / rate as f64, None, false)
    };
    let text = recognize_pcm(tools, folder.path(), &raw, rate, 1)?;
    let matched = matched_keywords(&text, &words);
    Ok(json!({"text":text.trim(),"matched":matched,"seconds":seconds,"duration":duration,"done":done}))
}

pub struct Worker {
    pending: Arc<Mutex<HashMap<String, u64>>>,
    wake: mpsc::SyncSender<()>,
}
impl Worker {
    pub fn submit(&self, source: &str, tick: u64) {
        self.pending.lock().unwrap().insert(source.to_owned(), tick);
        let _ = self.wake.try_send(());
    }
}

// Keep only the newest endpoint per track while inference is busy.
pub fn start(tools: Tools, folder: &Path, shared: &Shared, replay: bool, words: Vec<String>) -> Worker {
    let (sender, receiver) = mpsc::sync_channel(1);
    let pending = Arc::new(Mutex::new(HashMap::<String, u64>::new()));
    let worker = Worker { pending: pending.clone(), wake: sender };
    let weak = Arc::downgrade(shared);
    let folder = folder.to_path_buf();
    thread::spawn(move || {
        let mut ends = HashMap::<String, u64>::new();
        let mut last_mark = None;
        'listening: for () in receiver {
          let mut updates: Vec<_> = pending.lock().unwrap().drain().collect();
          updates.sort_by_key(|(source, _)| source != "microphone");
          for (source, tick) in updates {
            if tick < 4 || tick < ends.get(&source).copied().unwrap_or(0) + 4 { continue; }
            let previous_tick = ends.insert(source.clone(), tick).unwrap_or(0);
            let Some(shared) = weak.upgrade() else { break 'listening; };
            { let record = shared.lock().unwrap(); if record.status["recording"] != true || record.folder.as_ref() != Some(&folder) { break 'listening; } }
            let result = transcribe(&tools, &folder, &source, previous_tick, tick, replay);
            let mut record = shared.lock().unwrap();
            if record.status["recording"] != true || record.folder.as_ref() != Some(&folder) { break 'listening; }
            match result {
                Ok(text) => {
                    record.status["keyword_status"] = json!("키워드 감지 중");
                    let now = record.started.unwrap().elapsed().as_secs_f64();
                    if matches(&text, &words) && last_mark.map_or(true, |last: f64| now - last >= 5.0) {
                        drop(record);
                        match recording::bookmark_in_session(&shared, Some(&folder)) {
                            Ok(value) if value["ok"] == true => { last_mark = Some(now); }
                            Ok(_) => (),
                            Err(error) => { shared.lock().unwrap().status["keyword_status"] = json!(format!("키워드 북마크 실패: {error:#}")); }
                        }
                    }
                }
                Err(error) => { record.status["keyword_status"] = json!(format!("키워드 감지 중단: {error:#}")); break 'listening; }
            }
          }
        }
    });
    worker
}

fn speech_window(previous_tick: u64, tick: u64) -> (f64, f64) {
    let end = tick as f64 / 2.0;
    // Keep one second of word-boundary context without repeatedly bookmarking an old 12-second window.
    ((previous_tick as f64 / 2.0 - 1.0).max(end - WINDOW_SECONDS as f64).max(0.0), end)
}

fn transcribe(tools: &Tools, folder: &Path, source: &str, previous_tick: u64, tick: u64, replay: bool) -> Result<String> {
    ensure!(crate::media::valid_audio_source(source), "Invalid speech source");
    let (start, end) = speech_window(previous_tick, tick);
    let raw = tempfile::NamedTempFile::new_in(folder)?;
    if replay { crate::replay::audio_slice(folder, source, start, end, raw.path())?; }
    else {
        let mut input = fs::File::open(folder.join(format!("{source}.f32le")))?;
        input.seek(SeekFrom::Start((start * 48000.0) as u64 * 8))?;
        std::io::copy(&mut std::io::Read::take(input, ((end-start)*48000.0) as u64 * 8), &mut raw.as_file())?;
    }
    recognize_pcm(tools, folder, raw.path(), 48000, 2)
}

fn recognize_pcm(tools: &Tools, folder: &Path, raw: &Path, rate: u64, channels: u32) -> Result<String> {
    let runtime = tools.root.join("native/speech/runtime");
    ensure!(runtime.join("Release/whisper-cli.exe").is_file() && runtime.join("ggml-small.bin").is_file() && runtime.join("ggml-silero-v6.2.0.bin").is_file(), "음성 모델이 없습니다. desktop/prepare-speech.ps1을 실행한 뒤 다시 시작하세요.");
    let bytes = fs::read(raw)?;
    let energy = bytes.chunks_exact(4).map(|v| f32::from_le_bytes(v.try_into().unwrap()) as f64).map(|v| v*v).sum::<f64>();
    if bytes.len() < 4 || energy / ((bytes.len()/4) as f64) < 1e-6 { return Ok(String::new()); }
    let work = tempfile::tempdir_in(folder)?;
    let wav = work.path().join("input.wav");
    let mut convert = media::Process(media::command(tools.path("ffmpeg")?)
        .args(["-v", "error", "-nostdin", "-y", "-f", "f32le", "-ar", &rate.to_string(), "-ac", &channels.to_string(), "-i"])
        .arg(raw).args(["-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le"])
        .arg(&wav).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
    ensure!(media::wait(&mut convert.0, 10)?.success(), "음성 인식 오디오 변환 실패");
    let output = work.path().join("transcript");
    let log = work.path().join("whisper.log");
    let threads = thread::available_parallelism().map(|n| n.get().min(8)).unwrap_or(4).to_string();
    let mut process = media::Process(media::command(runtime.join("Release/whisper-cli.exe"))
        .arg("-m").arg(runtime.join("ggml-small.bin")).arg("-f").arg(&wav)
        .args(["-l", "ko", "-nt", "-ng", "-t", &threads, "--vad", "-vm"]).arg(runtime.join("ggml-silero-v6.2.0.bin"))
        .args(["-vspd", "100", "-vsd", "400", "-vp", "200", "-otxt", "-of"]).arg(&output)
        .stdout(Stdio::null()).stderr(Stdio::from(fs::File::create(&log)?)).spawn()?);
    let status = media::wait(&mut process.0, 30)?;
    let details = fs::read_to_string(&log).unwrap_or_default().chars().rev().take(1500).collect::<String>().chars().rev().collect::<String>();
    ensure!(status.success(), "한국어 음성 인식 실패: {details}");
    fs::read_to_string(output.with_extension("txt")).with_context(|| format!("음성 인식 결과를 읽지 못했습니다: {details}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn busy_worker_keeps_latest_audio_for_every_track_with_one_wakeup() {
        let (wake, receiver) = mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let worker = Worker { pending: pending.clone(), wake };
        worker.submit("microphone", 6);
        worker.submit("desktop", 7);
        worker.submit("microphone", 18);
        worker.submit("desktop", 19);
        assert_eq!(pending.lock().unwrap().len(), 2);
        assert_eq!(pending.lock().unwrap()["microphone"], 18);
        assert_eq!(pending.lock().unwrap()["desktop"], 19);
        assert!(receiver.try_recv().is_ok());
        assert!(receiver.try_recv().is_err());
        pending.lock().unwrap().clear();
        worker.submit("microphone", 20);
        assert!(receiver.try_recv().is_ok());
    }
    #[test]
    fn live_windows_keep_word_context_and_catch_up_after_slow_inference() {
        assert_eq!(speech_window(0, 6), (0.0, 3.0));
        assert_eq!(speech_window(6, 12), (2.0, 6.0));
        assert_eq!(speech_window(12, 28), (5.0, 14.0));
        assert_eq!(speech_window(12, 50), (13.0, 25.0));
    }
    #[test]
    fn matches_verified_recording_errors_without_changing_other_keywords() {
        let words = vec!["개웃겨".to_owned(), "개버러지".to_owned()];
        assert_eq!(matched_keywords("깨 웃겨, 개벌어지", &words), words);
        assert!(matched_keywords("웃겨, 벌레", &words).is_empty());
        assert!(matched_keywords("개벌어지", &["버러지".to_owned()]).is_empty());
    }
    #[test]
    fn near_pronunciation_matches_benchmark_errors_but_not_near_words() {
        let words: Vec<String> = ["시발", "씨발", "병신", "개새끼", "개버러지", "개웃겨"].map(String::from).into();
        assert_eq!(matched_keywords("이게 버러지", &words), vec!["개버러지"]);
        assert_eq!(matched_keywords("평신", &words), vec!["병신"]);
        assert_eq!(matched_keywords("진짜 걔 웃겨", &words), vec!["개웃겨"]);
        for text in ["신발", "아 씨앗", "병실", "개 사료야", "이 개 벌레지", "계새야"] {
            assert!(matched_keywords(text, &words).is_empty(), "{text}");
        }
        assert!(matched_keywords("cut", &["cat".to_owned()]).is_empty());
    }
    #[test]
    #[ignore = "Requires AUTORECORD_SPEECH_FIXTURE pointing to the user's 31-second recording"]
    fn recorded_keywords_survive_file_microphone_and_live_audio_paths() {
        let tools = Tools { root: Path::new(env!("CARGO_MANIFEST_DIR")).join("../..") };
        let path = std::env::var("AUTORECORD_SPEECH_FIXTURE").expect("Set AUTORECORD_SPEECH_FIXTURE");
        let words = json!(["개버러지", "컷"]);
        let file = preview(&tools, &json!({"path":path,"seconds":18,"keywords":words})).unwrap();
        assert_eq!(file["matched"], words, "{file}");
        assert!(!file["text"].as_str().unwrap().contains("구독"));
        let folder = tempfile::tempdir().unwrap();
        let pcm = folder.path().join("microphone.f32le");
        tools.ffmpeg(&media::strings(&["-ss", "18", "-i", &path, "-map", "0:a:2", "-t", "12", "-ar", "48000", "-ac", "2", "-f", "f32le", pcm.to_str().unwrap()])).unwrap();
        let bytes = fs::read(&pcm).unwrap();
        let samples: Vec<_> = bytes.chunks_exact(8).map(|b| (f32::from_le_bytes(b[..4].try_into().unwrap()) + f32::from_le_bytes(b[4..].try_into().unwrap())) / 2.0).collect();
        let mic = preview(&tools, &json!({"sample_rate":48000,"samples":samples,"keywords":words})).unwrap();
        assert_eq!(mic["matched"], words, "{mic}");
        let live = transcribe(&tools, folder.path(), "microphone", 0, 24, false).unwrap();
        assert_eq!(matched_keywords(&live, &["개버러지".into(), "컷".into()]), vec!["개버러지", "컷"], "{live}");
    }
    #[test]
    fn validates_and_matches_korean_keywords() {
        let words = keywords(&json!({"keywords":[" 웃겨 ","개웃겨","웃겨","미친놈"]})).unwrap();
        assert_eq!(words.len(), 3);
        assert!(matches("진짜 개 웃겨!", &words));
        assert!(matches("이 미친 놈아", &words));
        assert_eq!(matched_keywords("개버러지가 말한다", &["개버러지".to_owned(), "웃겨".to_owned()]), vec!["개버러지"]);
        assert!(!matches("안녕하세요", &words));
        assert!(keywords(&json!({"keywords":[""]})).is_err());
        assert!(keywords(&json!({"keywords":"웃겨"})).is_err());
        assert!(keywords(&json!({"keywords":["!!!"]})).is_err());
        assert!(keywords(&json!({"keywords":[]})).unwrap().is_empty());
    }
    #[test]
    fn preview_rejects_invalid_microphone_audio() {
        let tools = Tools { root: Path::new(env!("CARGO_MANIFEST_DIR")).join("../..") };
        for data in [
            json!({"keywords":[],"sample_rate":0,"samples":[0]}),
            json!({"keywords":[],"sample_rate":16000,"samples":[]}),
            json!({"keywords":[],"sample_rate":16000,"samples":["bad"]}),
            json!({"keywords":[],"sample_rate":16000,"samples":[17]}),
            json!({"keywords":[],"sample_rate":8000,"samples":vec![0;96001]}),
        ] { assert!(preview(&tools, &data).is_err()); }
    }
    #[test]
    fn stale_recognition_cannot_bookmark_a_new_recording() {
        let shared = Arc::new(std::sync::Mutex::new(recording::Recording::default()));
        shared.lock().unwrap().folder = Some("new-session".into());
        for replay in [false, true] {
            shared.lock().unwrap().status["replay"] = json!(replay);
            assert_eq!(recording::bookmark_in_session(&shared, Some(Path::new("old-session"))).unwrap()["ok"], false);
        }
    }
    #[test]
    #[ignore = "Requires Windows Korean TTS voice, Whisper runtime and FFmpeg"]
    fn korean_speech_matches_from_both_file_and_microphone_samples() {
        let tools = Tools { root: Path::new(env!("CARGO_MANIFEST_DIR")).join("../..") };
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("speech.ps1");
        let wav = folder.path().join("speech.wav");
        fs::write(&script, "\u{feff}$ErrorActionPreference = 'Stop'\nAdd-Type -AssemblyName System.Speech\n$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer\ntry { $synth.SelectVoice('Microsoft Heami Desktop'); $synth.SetOutputToWaveFile($args[0]); $synth.Speak('진짜 웃겨. 너무 웃겨.') } finally { $synth.Dispose() }\n").unwrap();
        let status = media::command("powershell.exe").args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script).arg(&wav).status().unwrap();
        assert!(status.success());
        let result = preview(&tools, &json!({"path":wav,"seconds":0,"keywords":["웃겨"]})).unwrap();
        assert_eq!(result["matched"], json!(["웃겨"]), "{result}");
        let pcm = folder.path().join("microphone.f32le");
        tools.ffmpeg(&media::strings(&["-i", wav.to_str().unwrap(), "-ar", "16000", "-ac", "1", "-f", "f32le", pcm.to_str().unwrap()])).unwrap();
        let samples: Vec<_> = fs::read(pcm).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        let result = preview(&tools, &json!({"sample_rate":16000,"samples":samples,"keywords":["웃겨"]})).unwrap();
        assert_eq!(result["matched"], json!(["웃겨"]), "{result}");
    }
    #[test]
    #[ignore = "Requires downloaded Whisper runtime and FFmpeg"]
    fn local_whisper_transcribes_audio_without_a_network_service() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let tools = Tools { root };
        let folder = tempfile::tempdir().unwrap();
        // Quiet deterministic audio exercises conversion and the actual Korean model.
        let bytes: Vec<u8> = (0..48000 * 3 * 2).flat_map(|i| ((i as f32 * 0.13).sin() * 0.002).to_le_bytes()).collect();
        fs::write(folder.path().join("microphone.f32le"), bytes).unwrap();
        let text = transcribe(&tools, folder.path(), "microphone", 0, 6, false).unwrap();
        assert!(!matches(&text, &["웃겨".to_owned(), "시발".to_owned()]));
        let samples: Vec<f64> = (0..16000).map(|i| (i as f64 * 0.13).sin() * 0.002).collect();
        let microphone = preview(&tools, &json!({"keywords":["개버러지"],"sample_rate":16000,"samples":samples})).unwrap();
        assert!(microphone["matched"].as_array().unwrap().is_empty());
        assert_eq!(microphone["done"], false);
        let video = folder.path().join("test.wav");
        let mut convert = media::command(tools.path("ffmpeg").unwrap())
            .args(["-v", "error", "-f", "lavfi", "-i", "anullsrc=r=16000:cl=mono", "-t", "1"])
            .arg(&video).spawn().unwrap();
        assert!(convert.wait().unwrap().success());
        let file = preview(&tools, &json!({"keywords":["개버러지"],"path":video,"seconds":0})).unwrap();
        assert_eq!(file["done"], true);
        assert!(file["matched"].as_array().unwrap().is_empty());
    }
}
