"""Prefer app-bundled FFmpeg tools; use PATH only for development."""
from pathlib import Path
import shutil


def media_tool(name):
    if name not in ("ffmpeg", "ffprobe"):
        raise ValueError("Unsupported media tool")
    bundled = Path(__file__).parent / "desktop" / "src-tauri" / "resources" / "media" / (name + ".exe")
    if bundled.is_file():
        return str(bundled)
    installed = shutil.which(name)
    if not installed:
        raise RuntimeError(f"{name} 실행 파일이 없습니다. 앱의 미디어 도구를 복구하세요.")
    return installed
