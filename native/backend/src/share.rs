use crate::media::{self, Tools};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const YOUTUBE_SCOPE: &str = "https://www.googleapis.com/auth/youtube.upload";
const YOUTUBE_CHUNK_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressionPlan {
    pub video_kbps: u32,
    pub audio_kbps: u32,
    pub max_height: Option<u32>,
}

pub fn config_path(app_data: &Path) -> PathBuf {
    app_data.join("share-config.json")
}

pub fn load_config(app_data: &Path) -> Value {
    fs::read(config_path(app_data))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| json!({}))
}

pub fn save_config(app_data: &Path, config: &Value) -> Result<()> {
    let path = config_path(app_data);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(config)?)?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn validate_discord_webhook(raw: &str) -> Result<String> {
    let url = raw.trim();
    let rest = url
        .strip_prefix("https://")
        .context("디스코드 웹훅 URL은 https://로 시작해야 합니다.")?;
    let (host, path_and_query) = rest
        .split_once('/')
        .context("올바른 디스코드 웹훅 URL이 아닙니다.")?;
    let host_lower = host.to_ascii_lowercase();
    ensure!(
        matches!(
            host_lower.as_str(),
            "discord.com" | "discordapp.com" | "ptb.discord.com" | "canary.discord.com"
        ),
        "discord.com 웹훅 URL만 사용할 수 있습니다."
    );
    let path = path_and_query.split(['?', '#']).next().unwrap_or("");
    let rest_path = path
        .strip_prefix("api/webhooks/")
        .context("웹훅 경로(/api/webhooks/...)가 올바르지 않습니다.")?;
    let mut parts = rest_path.split('/');
    let id = parts.next().unwrap_or("");
    let token = parts.next().unwrap_or("");
    ensure!(
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && !token.is_empty()
            && !token.chars().any(char::is_whitespace),
        "웹훅 ID 또는 토큰 형식이 올바르지 않습니다."
    );
    Ok(url.to_owned())
}

pub fn mask_webhook(url: &str) -> String {
    if url.trim().is_empty() {
        return String::new();
    }
    let tail: String = url
        .trim()
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("https://discord.com/api/webhooks/••••{tail}")
}

pub fn mask_client_id(client_id: &str) -> String {
    let trimmed = client_id.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 16 {
        return "••••".into();
    }
    let head: String = chars[..8].iter().collect();
    let tail: String = chars[chars.len() - 12..].iter().collect();
    format!("{head}…{tail}")
}

pub fn sanitize_config(config: &Value) -> Value {
    let discord = &config["discord"];
    let webhook = discord["webhook_url"].as_str().unwrap_or("");
    let max_mb = match discord["max_mb"].as_u64() {
        Some(25) => 25,
        Some(50) => 50,
        _ => 10,
    };
    let youtube = &config["youtube"];
    let client_id = youtube["client_id"].as_str().unwrap_or("");
    let client_secret = youtube["client_secret"].as_str().unwrap_or("");
    let has_token = !youtube["refresh_token"].as_str().unwrap_or("").is_empty()
        || !youtube["access_token"].as_str().unwrap_or("").is_empty();
    json!({
        "discord": {
            "configured": !webhook.is_empty(),
            "alias": discord["alias"].as_str().unwrap_or(""),
            "max_mb": max_mb,
            "webhook_preview": mask_webhook(webhook),
        },
        "youtube": {
            "has_client": !client_id.is_empty() && !client_secret.is_empty(),
            "client_id_preview": mask_client_id(client_id),
            "connected": !client_id.is_empty() && !client_secret.is_empty() && has_token,
        }
    })
}

pub fn parse_client_secret(raw: &str) -> Result<(String, String)> {
    let value: Value = serde_json::from_str(raw).context("client_secret.json 형식이 올바르지 않습니다.")?;
    let entry = value
        .get("installed")
        .or_else(|| value.get("web"))
        .context("Google OAuth client_secret.json(installed 또는 web)이 아닙니다.")?;
    let client_id = entry["client_id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("client_id가 없습니다.")?;
    let client_secret = entry["client_secret"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("client_secret이 없습니다.")?;
    Ok((client_id.to_owned(), client_secret.to_owned()))
}

pub fn update_config(app_data: &Path, data: &Value) -> Result<Value> {
    let mut config = load_config(app_data);
    if !config.is_object() {
        config = json!({});
    }
    if let Some(discord) = data.get("discord") {
        let mut current = config.get("discord").cloned().unwrap_or_else(|| json!({}));
        if !current.is_object() {
            current = json!({});
        }
        if discord["clear_webhook"] == true {
            current["webhook_url"] = json!("");
        } else if let Some(url) = discord["webhook_url"].as_str() {
            let trimmed = url.trim();
            if !trimmed.is_empty() {
                current["webhook_url"] = json!(validate_discord_webhook(trimmed)?);
            }
        }
        if let Some(alias) = discord["alias"].as_str() {
            current["alias"] = json!(alias.trim());
        }
        if let Some(max_mb) = discord["max_mb"].as_u64() {
            ensure!(matches!(max_mb, 10 | 25 | 50), "지원하지 않는 용량 제한입니다.");
            current["max_mb"] = json!(max_mb);
        }
        config["discord"] = current;
    }
    if let Some(youtube) = data.get("youtube") {
        let mut current = config.get("youtube").cloned().unwrap_or_else(|| json!({}));
        if !current.is_object() {
            current = json!({});
        }
        if youtube["disconnect"] == true {
            current["access_token"] = json!("");
            current["refresh_token"] = json!("");
            current["expires_at"] = json!(0);
        }
        if let Some(client_id) = youtube["client_id"].as_str() {
            let trimmed = client_id.trim();
            if !trimmed.is_empty() {
                current["client_id"] = json!(trimmed);
            }
        }
        if let Some(client_secret) = youtube["client_secret"].as_str() {
            let trimmed = client_secret.trim();
            if !trimmed.is_empty() {
                current["client_secret"] = json!(trimmed);
            }
        }
        config["youtube"] = current;
    }
    save_config(app_data, &config)?;
    Ok(sanitize_config(&config))
}

pub fn discord_target_bytes(max_mb: u64) -> u64 {
    let mb = match max_mb {
        25 => 25.0,
        50 => 50.0,
        _ => 10.0,
    };
    // 95% safety margin (e.g. 10MB -> 9.5MB) so Discord never rejects borderline files.
    (mb * 0.95 * 1024.0 * 1024.0) as u64
}

pub fn discord_compression_plan(
    duration_secs: f64,
    target_bytes: u64,
    audio_only: bool,
) -> CompressionPlan {
    let duration = duration_secs.max(1.0);
    // 10% margin for MP4/M4A container overhead and VBR variance.
    let total_kbps = (target_bytes as f64) * 8.0 * 0.90 / duration / 1000.0;
    if audio_only {
        return CompressionPlan {
            video_kbps: 0,
            audio_kbps: (total_kbps as u32).clamp(32, 192),
            max_height: None,
        };
    }
    let audio_kbps = if total_kbps < 240.0 {
        64
    } else if total_kbps < 600.0 {
        96
    } else {
        128
    };
    let video_kbps = (total_kbps - audio_kbps as f64).max(120.0) as u32;
    let max_height = if video_kbps < 400 {
        Some(480)
    } else if video_kbps < 1000 {
        Some(720)
    } else {
        None
    };
    CompressionPlan {
        video_kbps,
        audio_kbps,
        max_height,
    }
}

pub fn compress_for_discord(
    tools: &Tools,
    input: &Path,
    output: &Path,
    duration: f64,
    target_bytes: u64,
    audio_only: bool,
    progress: &dyn Fn(f64),
) -> Result<()> {
    for (attempt, factor) in [(0, 1.0), (1, 0.75)] {
        let budget = ((target_bytes as f64) * factor) as u64;
        let plan = discord_compression_plan(duration, budget, audio_only);
        let mut args = vec![
            "-y".to_owned(),
            "-i".to_owned(),
            input.to_string_lossy().into_owned(),
        ];
        if audio_only {
            args.extend([
                "-vn".to_owned(),
                "-c:a".to_owned(),
                "aac".to_owned(),
                "-b:a".to_owned(),
                format!("{}k", plan.audio_kbps),
                "-aac_coder".to_owned(),
                "fast".to_owned(),
            ]);
        } else {
            if let Some(height) = plan.max_height {
                args.extend(["-vf".to_owned(), format!("scale=-2:'min({height},ih)'")]);
            }
            args.extend([
                "-c:v".to_owned(),
                "libx264".to_owned(),
                "-preset".to_owned(),
                "veryfast".to_owned(),
                "-b:v".to_owned(),
                format!("{}k", plan.video_kbps),
                "-maxrate".to_owned(),
                format!("{}k", plan.video_kbps),
                "-bufsize".to_owned(),
                format!("{}k", plan.video_kbps * 2),
                "-pix_fmt".to_owned(),
                "yuv420p".to_owned(),
                "-c:a".to_owned(),
                "aac".to_owned(),
                "-b:a".to_owned(),
                format!("{}k", plan.audio_kbps),
                "-aac_coder".to_owned(),
                "fast".to_owned(),
                "-movflags".to_owned(),
                "+faststart".to_owned(),
            ]);
        }
        args.push(output.to_string_lossy().into_owned());
        tools.ffmpeg_progress(&args, duration, &|fraction| {
            let base = if attempt == 0 { 0.0 } else { 0.5 };
            let span = if attempt == 0 { 0.9 } else { 0.5 };
            progress((base + fraction * span).min(1.0));
        })?;
        if fs::metadata(output)?.len() <= target_bytes {
            progress(1.0);
            return Ok(());
        }
    }
    bail!("영상이 너무 길어 디스코드 용량 제한에 맞추지 못했습니다. 클립을 줄이거나 설정에서 최대 용량을 높이세요.");
}

pub fn upload_discord(
    webhook_url: &str,
    file_path: &Path,
    message: &str,
    progress: &dyn Fn(f64),
) -> Result<()> {
    let url = validate_discord_webhook(webhook_url)?;
    let filename = file_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("autorecord.mp4");
    let mut cmd = media::command("curl.exe");
    cmd.arg("--fail-with-body")
        .arg("--progress-meter")
        .arg("-o")
        .arg("NUL");
    if !message.trim().is_empty() {
        let payload = json!({ "content": message.trim() }).to_string();
        cmd.arg("-F").arg(format!("payload_json={payload}"));
    }
    cmd.arg("-F")
        .arg(format!("file=@{};filename={filename}", file_path.display()))
        .arg(&url)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let mut child = cmd.spawn().context("curl.exe를 실행하지 못했습니다.")?;
    let mut stderr = child.stderr.take().context("curl stderr missing")?;
    let mut buf = [0u8; 512];
    let mut tail = String::new();
    let mut err_text = String::new();
    loop {
        let n = stderr.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let chunk = String::from_utf8_lossy(&buf[..n]);
        err_text.push_str(&chunk);
        tail.push_str(&chunk);
        while let Some(pos) = tail.find(['\r', '\n']) {
            let line = tail[..pos].trim();
            if let Some(pct) = parse_curl_percent(line) {
                progress(pct as f64 / 100.0);
            }
            tail = tail[pos + 1..].to_owned();
        }
    }
    let status = child.wait()?;
    if !status.success() {
        let detail = err_text
            .lines()
            .rev()
            .find(|l| l.contains("curl:") || l.contains("HTTP") || l.contains("message"))
            .unwrap_or("업로드 요청이 거절됐습니다.");
        bail!("디스코드 업로드 실패: {detail}");
    }
    progress(1.0);
    Ok(())
}

pub fn parse_curl_percent(line: &str) -> Option<u32> {
    let first = line.split_whitespace().next()?;
    let pct: u32 = first.parse().ok()?;
    (pct <= 100).then_some(pct)
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(val) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                out.push(val);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn build_auth_url(client_id: &str, redirect_uri: &str, state: &str) -> String {
    format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent&state={}",
        percent_encode(client_id),
        percent_encode(redirect_uri),
        percent_encode(YOUTUBE_SCOPE),
        percent_encode(state),
    )
}

pub fn parse_oauth_callback(url: &str, expected_state: &str) -> Result<String> {
    let query = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    let mut code = None;
    let mut state = None;
    let mut error = None;
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let val = percent_decode(v);
        match k {
            "code" => code = Some(val),
            "state" => state = Some(val),
            "error" => error = Some(val),
            _ => {}
        }
    }
    if let Some(err) = error {
        bail!("Google 로그인 취소 또는 거부: {err}");
    }
    ensure!(
        state.as_deref() == Some(expected_state),
        "OAuth state 검증에 실패했습니다."
    );
    code.filter(|c| !c.is_empty()).context("인증 코드가 없습니다.")
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn post_form(url: &str, params: &[(&str, &str)]) -> Result<Value> {
    let body = params
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let output = media::command("curl.exe")
        .args([
            "--silent",
            "--show-error",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/x-www-form-urlencoded",
            "--data-raw",
            &body,
            url,
        ])
        .output()
        .context("curl.exe를 실행하지 못했습니다.")?;
    let json: Value = serde_json::from_slice(&output.stdout)
        .with_context(|| format!("토큰 응답 파싱 실패: {}", String::from_utf8_lossy(&output.stderr)))?;
    if !output.status.success() || json.get("error").is_some() {
        let msg = json["error_description"]
            .as_str()
            .or_else(|| json["error"].as_str())
            .unwrap_or("Google 토큰 요청 실패");
        bail!("{msg}");
    }
    Ok(json)
}

#[derive(Default)]
pub struct AuthFlow {
    pub busy: bool,
    pub connected: bool,
    pub message: String,
    pub error: String,
    cancel: Option<Arc<AtomicBool>>,
}

pub fn start_youtube_oauth(
    app_data: PathBuf,
    auth_state: Arc<Mutex<AuthFlow>>,
) -> Result<()> {
    let config = load_config(&app_data);
    let client_id = config["youtube"]["client_id"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let client_secret = config["youtube"]["client_secret"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    ensure!(
        !client_id.is_empty() && !client_secret.is_empty(),
        "먼저 Google OAuth client_secret.json 또는 Client ID/Secret을 설정하세요."
    );

    let server = tiny_http::Server::http("127.0.0.1:0")
        .map_err(|e| anyhow::anyhow!("OAuth 콜백 서버를 열지 못했습니다: {e}"))?;
    let port = server
        .server_addr()
        .to_ip()
        .context("OAuth 포트 확인 실패")?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let state_token = uuid::Uuid::new_v4().simple().to_string();
    let auth_url = build_auth_url(&client_id, &redirect_uri, &state_token);

    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut flow = auth_state.lock().unwrap();
        if let Some(prev) = flow.cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        flow.busy = true;
        flow.connected = false;
        flow.error.clear();
        flow.message = "브라우저에서 Google 계정 로그인을 완료해 주세요…".into();
        flow.cancel = Some(cancel.clone());
    }

    crate::platform::open_url(&auth_url)?;

    std::thread::spawn(move || {
        let outcome = (|| -> Result<()> {
            let deadline = std::time::Instant::now() + Duration::from_secs(180);
            let code = loop {
                if cancel.load(Ordering::Relaxed) {
                    bail!("Google 로그인이 취소됐습니다.");
                }
                if std::time::Instant::now() > deadline {
                    bail!("Google 로그인 시간이 초과됐습니다.");
                }
                match server.recv_timeout(Duration::from_millis(250)) {
                    Ok(Some(req)) => {
                        if !req.url().starts_with("/callback") {
                            let _ = req.respond(tiny_http::Response::empty(404));
                            continue;
                        }
                        let parsed = parse_oauth_callback(req.url(), &state_token);
                        let html = match &parsed {
                            Ok(_) => "<!doctype html><meta charset=utf-8><title>AutoRecord</title><body style='font-family:sans-serif;padding:40px;background:#161616;color:#f2f2f2'><h2>Google 계정 연결 완료</h2><p>이 창을 닫고 AutoRecord로 돌아가세요.</p></body>",
                            Err(_) => "<!doctype html><meta charset=utf-8><title>AutoRecord</title><body style='font-family:sans-serif;padding:40px;background:#161616;color:#f2f2f2'><h2>연결 실패</h2><p>AutoRecord에서 다시 시도해 주세요.</p></body>",
                        };
                        let header = tiny_http::Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap();
                        let _ = req.respond(tiny_http::Response::from_string(html).with_header(header));
                        break parsed?;
                    }
                    Ok(None) => continue,
                    Err(e) => bail!("콜백 수신 실패: {e}"),
                }
            };

            let token = post_form(
                "https://oauth2.googleapis.com/token",
                &[
                    ("code", &code),
                    ("client_id", &client_id),
                    ("client_secret", &client_secret),
                    ("redirect_uri", &redirect_uri),
                    ("grant_type", "authorization_code"),
                ],
            )?;
            let access = token["access_token"]
                .as_str()
                .context("access_token이 없습니다.")?;
            let expires_in = token["expires_in"].as_u64().unwrap_or(3600);
            let mut config = load_config(&app_data);
            if !config.is_object() {
                config = json!({});
            }
            if !config["youtube"].is_object() {
                config["youtube"] = json!({});
            }
            config["youtube"]["access_token"] = json!(access);
            if let Some(refresh) = token["refresh_token"].as_str().filter(|s| !s.is_empty()) {
                config["youtube"]["refresh_token"] = json!(refresh);
            }
            config["youtube"]["expires_at"] = json!(now_epoch() + expires_in);
            save_config(&app_data, &config)?;
            Ok(())
        })();

        let mut flow = auth_state.lock().unwrap();
        flow.busy = false;
        match outcome {
            Ok(()) => {
                flow.connected = true;
                flow.message = "Google 계정이 연결됐습니다.".into();
                flow.error.clear();
            }
            Err(e) => {
                flow.connected = false;
                flow.error = e.to_string();
                flow.message.clear();
            }
        }
    });
    Ok(())
}

pub fn cancel_youtube_oauth(auth_state: &Mutex<AuthFlow>) {
    let mut flow = auth_state.lock().unwrap();
    if let Some(cancel) = flow.cancel.take() {
        cancel.store(true, Ordering::Relaxed);
    }
    flow.busy = false;
}

pub fn ensure_youtube_token(app_data: &Path) -> Result<String> {
    let mut config = load_config(app_data);
    let yt = &config["youtube"];
    let client_id = yt["client_id"].as_str().unwrap_or("").to_owned();
    let client_secret = yt["client_secret"].as_str().unwrap_or("").to_owned();
    let access_token = yt["access_token"].as_str().unwrap_or("").to_owned();
    let refresh_token = yt["refresh_token"].as_str().unwrap_or("").to_owned();
    let expires_at = yt["expires_at"].as_u64().unwrap_or(0);
    ensure!(
        !client_id.is_empty() && !client_secret.is_empty() && (!access_token.is_empty() || !refresh_token.is_empty()),
        "유튜브 계정이 연결되지 않았습니다. 설정에서 Google 계정을 연결하세요."
    );
    if !access_token.is_empty() && now_epoch() + 60 < expires_at {
        return Ok(access_token);
    }
    ensure!(
        !refresh_token.is_empty(),
        "유튜브 인증이 만료됐습니다. 설정에서 다시 로그인하세요."
    );
    let token = post_form(
        "https://oauth2.googleapis.com/token",
        &[
            ("client_id", &client_id),
            ("client_secret", &client_secret),
            ("refresh_token", &refresh_token),
            ("grant_type", "refresh_token"),
        ],
    )?;
    let fresh = token["access_token"]
        .as_str()
        .context("새 access_token을 받지 못했습니다.")?
        .to_owned();
    let expires_in = token["expires_in"].as_u64().unwrap_or(3600);
    config["youtube"]["access_token"] = json!(fresh);
    config["youtube"]["expires_at"] = json!(now_epoch() + expires_in);
    save_config(app_data, &config)?;
    Ok(fresh)
}

pub fn youtube_upload_metadata(title: &str, description: &str, privacy: &str) -> Result<Value> {
    let clean_title = title.trim();
    ensure!(!clean_title.is_empty(), "유튜브 영상 제목을 입력하세요.");
    ensure!(
        matches!(privacy, "unlisted" | "private" | "public"),
        "공개 범위는 unlisted, private, public 중 하나여야 합니다."
    );
    Ok(json!({
        "snippet": {
            "title": clean_title,
            "description": description.trim(),
        },
        "status": {
            "privacyStatus": privacy,
        }
    }))
}

pub fn extract_location_header(headers: &str) -> Option<String> {
    headers.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("location")
            .then(|| value.trim().to_owned())
            .filter(|v| !v.is_empty())
    })
}

pub fn upload_youtube(
    app_data: &Path,
    file_path: &Path,
    title: &str,
    description: &str,
    privacy: &str,
    progress: &dyn Fn(f64),
) -> Result<String> {
    let token = ensure_youtube_token(app_data)?;
    let metadata = youtube_upload_metadata(title, description, privacy)?;
    let total_size = fs::metadata(file_path)?.len();
    ensure!(total_size > 0, "업로드할 영상 파일이 비어 있습니다.");

    let temp = tempfile::tempdir_in(file_path.parent().unwrap_or(app_data))?;
    let header_path = temp.path().join("headers.txt");
    let meta_path = temp.path().join("meta.json");
    fs::write(&meta_path, serde_json::to_vec(&metadata)?)?;

    let init = media::command("curl.exe")
        .args([
            "--silent",
            "--show-error",
            "--fail-with-body",
            "-X",
            "POST",
            "-D",
            &header_path.to_string_lossy(),
            "-H",
            &format!("Authorization: Bearer {token}"),
            "-H",
            "Content-Type: application/json; charset=UTF-8",
            "-H",
            &format!("X-Upload-Content-Length: {total_size}"),
            "-H",
            "X-Upload-Content-Type: video/mp4",
            "--data-binary",
            &format!("@{}", meta_path.display()),
            "https://www.googleapis.com/upload/youtube/v3/videos?uploadType=resumable&part=snippet,status",
        ])
        .output()
        .context("curl.exe를 실행하지 못했습니다.")?;
    if !init.status.success() {
        let err = String::from_utf8_lossy(&init.stdout);
        let stderr = String::from_utf8_lossy(&init.stderr);
        bail!("유튜브 업로드 시작 실패: {} {}", err.trim(), stderr.trim());
    }
    let headers = fs::read_to_string(&header_path).unwrap_or_default();
    let upload_url = extract_location_header(&headers)
        .context("유튜브 업로드 세션 주소를 받지 못했습니다.")?;

    let mut file = File::open(file_path)?;
    let mut offset: u64 = 0;
    let mut buf = vec![0u8; YOUTUBE_CHUNK_BYTES];
    let chunk_path = temp.path().join("chunk.bin");
    while offset < total_size {
        file.seek(SeekFrom::Start(offset))?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let end = offset + n as u64 - 1;
        {
            let mut chunk_file = File::create(&chunk_path)?;
            chunk_file.write_all(&buf[..n])?;
        }
        let out = media::command("curl.exe")
            .args([
                "--silent",
                "--show-error",
                "-X",
                "PUT",
                "-H",
                &format!("Content-Range: bytes {offset}-{end}/{total_size}"),
                "-H",
                &format!("Content-Length: {n}"),
                "-H",
                "Content-Type: video/mp4",
                "--data-binary",
                &format!("@{}", chunk_path.display()),
                "-w",
                "\n%{http_code}",
                &upload_url,
            ])
            .output()
            .context("유튜브 청크 업로드 실행 실패")?;
        let text = String::from_utf8_lossy(&out.stdout);
        let (body, code_str) = text.rsplit_once('\n').unwrap_or(("", text.trim()));
        let status_code: u16 = code_str.trim().parse().unwrap_or(0);
        if end + 1 < total_size {
            ensure!(
                status_code == 308 || status_code == 200 || status_code == 201,
                "유튜브 업로드 중 오류(HTTP {status_code}): {}",
                body.trim()
            );
            offset = end + 1;
            progress(offset as f64 / total_size as f64);
        } else {
            ensure!(
                status_code == 200 || status_code == 201,
                "유튜브 업로드 완료 실패(HTTP {status_code}): {}",
                body.trim()
            );
            let parsed: Value = serde_json::from_str(body)
                .context("유튜브 응답에서 영상 ID를 읽지 못했습니다.")?;
            let id = parsed["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("유튜브 영상 ID가 없습니다.")?;
            progress(1.0);
            return Ok(format!("https://youtu.be/{id}"));
        }
    }
    bail!("유튜브 업로드가 완료되지 않았습니다.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_masks_discord_webhooks() {
        let valid = "https://discord.com/api/webhooks/1234567890/AbCdEfGhIjKlMnOpQrStUvWxYz";
        assert_eq!(validate_discord_webhook(valid).unwrap(), valid);
        assert!(validate_discord_webhook("https://ptb.discord.com/api/webhooks/999/tok").is_ok());
        assert!(validate_discord_webhook("http://discord.com/api/webhooks/123/abc").is_err());
        assert!(validate_discord_webhook("https://example.com/api/webhooks/123/abc").is_err());
        assert!(validate_discord_webhook("https://discord.com/api/webhooks/abc/def").is_err());
        assert!(validate_discord_webhook("https://discord.com/api/webhooks/123/").is_err());

        let masked = mask_webhook(valid);
        assert!(masked.ends_with("WxYz"));
        assert!(!masked.contains("AbCdEf"));
    }

    #[test]
    fn computes_discord_compression_plan_for_target_size() {
        let target_10 = discord_target_bytes(10);
        assert_eq!(target_10, (10.0 * 0.95 * 1024.0 * 1024.0) as u64);

        let short_video = discord_compression_plan(20.0, target_10, false);
        assert!(short_video.video_kbps >= 3000);
        assert_eq!(short_video.audio_kbps, 128);
        assert_eq!(short_video.max_height, None);

        let medium_video = discord_compression_plan(120.0, target_10, false);
        assert!(medium_video.video_kbps >= 400 && medium_video.video_kbps < 1000);
        assert_eq!(medium_video.max_height, Some(720));

        let long_video = discord_compression_plan(300.0, target_10, false);
        assert!(long_video.video_kbps < 400);
        assert_eq!(long_video.max_height, Some(480));
        assert_eq!(long_video.audio_kbps, 64);

        let audio = discord_compression_plan(600.0, target_10, true);
        assert_eq!(audio.video_kbps, 0);
        assert!(audio.audio_kbps >= 32 && audio.audio_kbps <= 192);
    }

    #[test]
    fn parses_client_secret_and_oauth_callback() {
        let json = r#"{"installed":{"client_id":"123-abc.apps.googleusercontent.com","client_secret":"sec-xyz"}}"#;
        let (id, secret) = parse_client_secret(json).unwrap();
        assert_eq!(id, "123-abc.apps.googleusercontent.com");
        assert_eq!(secret, "sec-xyz");

        let url = build_auth_url(&id, "http://127.0.0.1:54321/callback", "st_1");
        assert!(url.contains("scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fyoutube.upload"));
        assert!(url.contains("state=st_1"));

        let code = parse_oauth_callback("/callback?state=st_1&code=4%2F0AfJohX", "st_1").unwrap();
        assert_eq!(code, "4/0AfJohX");
        assert!(parse_oauth_callback("/callback?state=wrong&code=abc", "st_1").is_err());
        assert!(parse_oauth_callback("/callback?error=access_denied&state=st_1", "st_1").is_err());
    }

    #[test]
    fn validates_youtube_metadata_and_extracts_location() {
        let meta = youtube_upload_metadata(" 하이라이트 ", "설명", "unlisted").unwrap();
        assert_eq!(meta["snippet"]["title"], "하이라이트");
        assert_eq!(meta["status"]["privacyStatus"], "unlisted");
        assert!(youtube_upload_metadata("   ", "", "unlisted").is_err());
        assert!(youtube_upload_metadata("제목", "", "friends").is_err());

        let headers = "HTTP/2 200\r\ncontent-type: text/plain\r\nLocation: https://www.googleapis.com/upload/youtube/v3/videos?upload_id=abc\r\n";
        assert_eq!(
            extract_location_header(headers).as_deref(),
            Some("https://www.googleapis.com/upload/youtube/v3/videos?upload_id=abc")
        );
    }

    #[test]
    fn parses_curl_progress_lines() {
        assert_eq!(parse_curl_percent("  0  9.5M    0     0    0     0"), Some(0));
        assert_eq!(parse_curl_percent(" 64  9.5M    0     0   64  6.1M"), Some(64));
        assert_eq!(parse_curl_percent("100  9.5M    0     0  100  9.5M"), Some(100));
        assert_eq!(parse_curl_percent("  % Total    % Received"), None);
    }
}
