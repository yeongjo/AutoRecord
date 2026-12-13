use anyhow::{ensure, Result};
use serde_json::{json, Value};
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::{IsIconic, IsHungAppWindow}};
use windows_capture::{monitor::Monitor, window::Window};

pub enum Target { Monitor(Monitor), Window(Window) }
impl TryInto<windows_capture::settings::GraphicsCaptureItemType> for Target {
    type Error = windows::core::Error;
    fn try_into(self) -> std::result::Result<windows_capture::settings::GraphicsCaptureItemType, Self::Error> {
        match self { Self::Monitor(monitor) => monitor.try_into(), Self::Window(window) => window.try_into() }
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::new();
    for chunk in bytes.chunks(3) {
        let n = ((chunk[0] as u32) << 16) | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8) | chunk.get(2).copied().unwrap_or(0) as u32;
        result.push(ALPHABET[(n >> 18) as usize] as char);
        result.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        result.push(if chunk.len() > 1 { ALPHABET[((n >> 6) & 63) as usize] as char } else { '=' });
        result.push(if chunk.len() > 2 { ALPHABET[(n & 63) as usize] as char } else { '=' });
    }
    result
}

fn preview_size(width: usize, height: usize) -> (usize, usize) {
    let longest = width.max(height).max(1);
    ((width * 320 / longest).max(1), (height * 320 / longest).max(1))
}

pub fn frame_preview(frame: &mut windows_capture::frame::Frame) -> std::result::Result<String, crate::CaptureError> {
        let mut buffer = frame.buffer()?;
        let (width, height, pitch) = (buffer.width() as usize, buffer.height() as usize, buffer.row_pitch() as usize);
        if width == 0 || height == 0 { return Err("Empty preview frame".into()); }
        let (w, h) = preview_size(width, height);
        let raw = buffer.as_raw_buffer();
        let mut pixels = Vec::with_capacity(w * h * 4);
        for y in 0..h { for x in 0..w {
            let offset = y * height / h * pitch + x * width / w * 4;
            pixels.extend_from_slice(&raw[offset..offset + 4]);
        } }
        let mut bmp = Vec::with_capacity(54 + pixels.len());
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&(54 + pixels.len() as u32).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&(w as i32).to_le_bytes());
        bmp.extend_from_slice(&(-(h as i32)).to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&32u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        bmp.extend_from_slice(&pixels);
        Ok(format!("data:image/bmp;base64,{}", base64(&bmp)))
}

struct Snapshot(std::sync::mpsc::Sender<String>);
impl windows_capture::capture::GraphicsCaptureApiHandler for Snapshot {
    type Flags = std::sync::mpsc::Sender<String>;
    type Error = crate::CaptureError;
    fn new(ctx: windows_capture::capture::Context<Self::Flags>) -> std::result::Result<Self, Self::Error> { Ok(Self(ctx.flags)) }
    fn on_frame_arrived(&mut self, frame: &mut windows_capture::frame::Frame, control: windows_capture::graphics_capture_api::InternalCaptureControl) -> std::result::Result<(), Self::Error> {
        let _ = self.0.send(frame_preview(frame)?);
        control.stop();
        Ok(())
    }
}

// Previews stay in memory and use the same capture API as the recorder.
fn thumbnail(target: Target) -> Result<String> {
    use windows_capture::{capture::GraphicsCaptureApiHandler, settings::*};
    let (tx, rx) = std::sync::mpsc::channel();
    let capture = Snapshot::start_free_threaded(Settings::new(target, CursorCaptureSettings::WithoutCursor, DrawBorderSettings::WithoutBorder, SecondaryWindowSettings::Default, MinimumUpdateIntervalSettings::Default, DirtyRegionSettings::Default, ColorFormat::Bgra8, tx)).map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let image = rx.recv_timeout(std::time::Duration::from_millis(1000));
    capture.stop().map_err(|e| anyhow::anyhow!(e.to_string()))?;
    Ok(image?)
}

pub fn preview(kind: &str, id: &str) -> Result<String> {
    let target = match kind {
        "monitor" => Target::Monitor(Monitor::from_index(id.parse()?)?),
        "window" => {
            let id: usize = id.parse()?;
            let window = Window::enumerate()?.into_iter().find(|window| window.as_raw_hwnd() as usize == id)
                .ok_or_else(|| anyhow::anyhow!("Selected window is unavailable"))?;
            ensure!(!unsafe { IsIconic(HWND(window.as_raw_hwnd())).as_bool() }, "Selected window is minimized");
            Target::Window(window)
        },
        _ => anyhow::bail!("Invalid source type"),
    };
    thumbnail(target)
}

pub fn list(kind: &str) -> Result<Vec<Value>> {
    let mut sources = Vec::new();
    if kind == "monitor" {
        for (index, monitor) in Monitor::enumerate()?.iter().enumerate() {
            let preview = thumbnail(Target::Monitor(*monitor)).map_err(|e| eprintln!("Preview: {e:#}")).ok();
            sources.push(json!({"kind":"monitor", "id":(index + 1).to_string(), "name":monitor.name()?, "thumbnail":preview}));
        }
    } else {
        ensure!(kind == "window", "Invalid source type");
        for window in Window::enumerate()? {
            let name = window.title().unwrap_or_default();
            let hwnd = HWND(window.as_raw_hwnd());
            if name.is_empty() || unsafe { IsIconic(hwnd).as_bool() || IsHungAppWindow(hwnd).as_bool() } { continue; }
            let (Ok(width), Ok(height)) = (window.width(), window.height()) else { continue; };
            if width < 320 || height < 240 { continue; }
            let preview = thumbnail(Target::Window(window)).map_err(|e| eprintln!("Preview: {e:#}")).ok();
            sources.push(json!({"kind":"window", "id":(hwnd.0 as usize).to_string(), "name":name, "process_name":window.process_name().ok(), "thumbnail":preview}));
        }
    }
    Ok(sources)
}

#[cfg(test)]
mod tests {
    #[test]
    fn portrait_previews_keep_the_window_aspect_ratio() {
        assert_eq!(super::preview_size(600, 1200), (160, 320));
        assert_eq!(super::preview_size(1920, 1080), (320, 180));
    }

    #[test]
    fn base64_padding() {
        for (input, expected) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v")] {
            assert_eq!(super::base64(input.as_bytes()), expected);
        }
    }
}
