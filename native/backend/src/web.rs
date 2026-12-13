use crate::Core;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    sync::{Arc, Weak},
    thread,
    time::Duration,
};
use tiny_http::{Header, Response, Server, StatusCode};

pub fn serve(core: Weak<Core>, server: Arc<Server>) {
    thread::spawn(move || loop {
        let request = match server.recv_timeout(Duration::from_millis(250)) {
            Ok(Some(request)) => request,
            Ok(None) => {
                if core.strong_count() == 0 {
                    break;
                }
                continue;
            }
            Err(_) => break,
        };
        let Some(core) = core.upgrade() else { break };
        let route = request.url();
        let path = {
            let state = core.state.lock().unwrap();
            state.editors.values().find_map(|editor| {
                if editor.state["preview_ready"] == true {
                    if route == format!("/{}/video", editor.token) { return editor.previews.first().cloned(); }
                    if let Some(index) = route.strip_prefix(&format!("/{}/video/", editor.token)) { return editor.previews.get(index.parse::<usize>().ok()?).cloned(); }
                }
                let index = route.strip_prefix(&format!("/{}/audio/", editor.token))?.parse::<u64>().ok()?;
                if !editor.audio_data.as_array()?.iter().any(|row| row["index"].as_u64() == Some(index)) { return None; }
                Some(editor.audio_directory.as_ref()?.path().join(format!("{index}.m4a")))
            })
        };
        if !["GET", "HEAD"].contains(&request.method().as_str()) || path.is_none() {
            let _ = request.respond(Response::empty(404));
            continue;
        }
        let path = path.unwrap();
        let Ok(mut file) = File::open(&path) else {
            let _ = request.respond(Response::empty(404));
            continue;
        };
        let Ok(metadata) = file.metadata() else {
            let _ = request.respond(Response::empty(404));
            continue;
        };
        let size = metadata.len();
        let range = request
            .headers()
            .iter()
            .find(|header| header.field.equiv("Range"))
            .map(|header| header.value.as_str());
        let bounds = range
            .map(|range| parse_range(range, size))
            .unwrap_or_else(|| Some((0, size.saturating_sub(1))));
        let Some((start, end)) = bounds.filter(|_| size > 0) else {
            let _ = request.respond(
                Response::empty(416)
                    .with_header(header("Content-Range", &format!("bytes */{size}"))),
            );
            continue;
        };
        if file.seek(SeekFrom::Start(start)).is_err() {
            let _ = request.respond(Response::empty(500));
            continue;
        }
        let count = end - start + 1;
        let mut headers = vec![
            header(
                "Content-Type",
                if path.extension().and_then(|s| s.to_str()) == Some("m4a") {
                    "audio/mp4"
                } else if path.extension().and_then(|s| s.to_str()) == Some("webm") {
                    "video/webm"
                } else {
                    "video/mp4"
                },
            ),
            header("Accept-Ranges", "bytes"),
            header("Cache-Control", "no-store"),
            header("X-Content-Type-Options", "nosniff"),
            header("Vary", "Origin"),
        ];
        if range.is_some() {
            headers.push(header(
                "Content-Range",
                &format!("bytes {start}-{end}/{size}"),
            ));
        }
        let origin = request
            .headers()
            .iter()
            .find(|h| h.field.equiv("Origin"))
            .map(|h| h.value.as_str());
        if let Some(origin) = origin.filter(|origin| {
            [
                "http://127.0.0.1:1420",
                "http://localhost:1420",
                "http://tauri.localhost",
                "https://tauri.localhost",
                "tauri://localhost",
            ]
            .contains(origin)
        }) {
            headers.push(header("Access-Control-Allow-Origin", origin));
        }
        // A streaming response serves large videos without loading them into memory.
        let response = Response::new(
            StatusCode(if range.is_some() { 206 } else { 200 }),
            headers,
            file.take(count),
            Some(count as usize),
            None,
        );
        // Each browser connection is independent; a slow video reader must not block seeking.
        thread::spawn(move || {
            let _ = request.respond(response);
        });
    });
}
fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}
fn parse_range(range: &str, size: u64) -> Option<(u64, u64)> {
    let (start, end) = range.strip_prefix("bytes=")?.split_once('-')?;
    let start: u64 = start.parse().ok()?;
    let end = if end.is_empty() {
        size.checked_sub(1)?
    } else {
        end.parse::<u64>().ok()?.min(size.checked_sub(1)?)
    };
    (start <= end && start < size).then_some((start, end))
}
#[cfg(test)]
mod tests {
    #[test]
    fn ranges_are_bounded() {
        assert_eq!(super::parse_range("bytes=2-5", 10), Some((2, 5)));
        assert_eq!(super::parse_range("bytes=3-", 10), Some((3, 9)));
        for range in ["bytes=50-", "bytes=5-2", "bytes=-1", "bytes=0-1,5-8"] {
            assert_eq!(super::parse_range(range, 10), None);
        }
    }
}
