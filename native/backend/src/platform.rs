use anyhow::{Context, Result};
use std::{path::PathBuf, sync::mpsc, thread};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        System::Threading::GetCurrentThreadId,
        UI::{
            Controls::Dialogs::{
                CommDlgExtendedError, GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
                OFN_PATHMUSTEXIST, OPENFILENAMEW,
            },
            Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT, HOT_KEY_MODIFIERS},
            WindowsAndMessaging::{
                GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_HOTKEY, WM_QUIT,
            },
        },
    },
};

pub fn export_directory(app_data: &std::path::Path) -> Result<PathBuf> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Documents, FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY},
    };
    let known_folder = |id: &windows::core::GUID| unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let directory = PathBuf::from(std::ffi::OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast()));
        Some(directory)
    };
    use std::os::windows::ffi::OsStringExt;
    prepare_export_directory(
        known_folder(&FOLDERID_Videos),
        known_folder(&FOLDERID_Documents),
        app_data,
    )
}

pub(crate) fn prepare_export_directory(
    videos: Option<PathBuf>,
    documents: Option<PathBuf>,
    app_data: &std::path::Path,
) -> Result<PathBuf> {
    for directory in [
        videos.map(|path| path.join("AutoRecord")),
        documents.map(|path| path.join("exports")),
    ].into_iter().flatten() {
        if std::fs::create_dir_all(&directory).is_ok() {
            return Ok(directory);
        }
    }
    let directory = app_data.join("exports");
    std::fs::create_dir_all(&directory)?;
    Ok(directory)
}

pub fn pick_video() -> Result<Option<PathBuf>> {
    pick_file(
        "분석할 녹화 영상 선택\0",
        "영상·음성 파일\0*.mp4;*.mkv;*.webm;*.mov;*.flv;*.ts;*.avi;*.m4v;*.m4a;*.mp3;*.wav;*.flac;*.ogg\0모든 파일\0*.*\0\0",
    )
}

pub fn pick_json() -> Result<Option<PathBuf>> {
    pick_file(
        "Google OAuth client_secret.json 선택\0",
        "JSON 파일\0*.json\0모든 파일\0*.*\0\0",
    )
}

pub fn open_url(url: &str) -> Result<()> {
    anyhow::ensure!(
        url.starts_with("https://") || url.starts_with("http://127.0.0.1:"),
        "지원하지 않는 주소입니다."
    );
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = url.encode_utf16().chain(Some(0)).collect();
    let code = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    anyhow::ensure!(code.0 as isize > 32, "브라우저를 열지 못했습니다.");
    Ok(())
}

fn pick_file(title: &str, filter: &str) -> Result<Option<PathBuf>> {
    let mut buffer = vec![0u16; 32768];
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let title: Vec<u16> = title.encode_utf16().collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut dialog).as_bool() {
            let end = buffer.iter().position(|v| *v == 0).unwrap_or(buffer.len());
            return Ok(Some(PathBuf::from(String::from_utf16(&buffer[..end])?)));
        }
        anyhow::ensure!(
            CommDlgExtendedError().0 == 0,
            "파일 선택창을 열지 못했습니다."
        );
    }
    Ok(None)
}
pub struct Hotkey {
    id: u32,
    thread: Option<thread::JoinHandle<()>>,
}
impl Hotkey {
    pub fn start(key: &str, callback: impl Fn() + Send + 'static) -> Result<Self> {
        let (modifiers, key) = parse_hotkey(key)?;
        let (tx, rx) = mpsc::channel();
        let thread = thread::spawn(move || unsafe {
            let id = GetCurrentThreadId();
            let mut message = MSG::default();
            let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            if let Err(error) = RegisterHotKey(None, 1, HOT_KEY_MODIFIERS(modifiers) | MOD_NOREPEAT, key) {
                let _ = tx.send(Err(error.to_string()));
                return;
            }
            if tx.send(Ok(id)).is_err() {
                let _ = UnregisterHotKey(None, 1);
                return;
            }
            loop {
                let result = GetMessageW(&mut message, None, 0, 0).0;
                if result <= 0 {
                    break;
                }
                if message.message == WM_HOTKEY && message.wParam.0 == 1 {
                    callback();
                }
            }
            let _ = UnregisterHotKey(None, 1);
        });
        let id = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .context("F4 초기화 시간이 초과됐습니다.")?
            .map_err(anyhow::Error::msg)?;
        Ok(Self {
            id,
            thread: Some(thread),
        })
    }
}
pub fn parse_hotkey(value: &str) -> Result<(u32, u32)> {
    let mut parts = value.split('+').collect::<Vec<_>>();
    let key = parts.pop().context("단축키가 없습니다.")?;
    let mut modifiers = 0;
    for part in parts {
        let flag = match part { "Ctrl" => 2, "Alt" => 1, "Shift" => 4, _ => anyhow::bail!("지원하지 않는 단축키입니다.") };
        anyhow::ensure!(modifiers & flag == 0, "중복된 보조 키입니다.");
        modifiers |= flag;
    }
    let code = if let Some(number) = key.strip_prefix('F').and_then(|v| v.parse::<u32>().ok()).filter(|n| (1..=11).contains(n)) {
        0x70 + number - 1
    } else {
        anyhow::ensure!(key.len() == 1 && key.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) && modifiers & 3 != 0, "F1~F11 또는 Ctrl/Alt와 영문·숫자 조합을 사용하세요.");
        key.as_bytes()[0] as u32
    };
    Ok((modifiers, code))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_hotkeys() {
        assert_eq!(parse_hotkey("F4").unwrap(), (0, 0x73));
        assert_eq!(parse_hotkey("Ctrl+Shift+B").unwrap(), (6, 66));
        for key in ["F12", "B", "Shift+B", "Ctrl+Ctrl+B", "Alt+F4+X", ""] { assert!(parse_hotkey(key).is_err(), "{key}"); }
    }
}
impl Drop for Hotkey {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(
                self.id,
                WM_QUIT,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
