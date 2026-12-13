use anyhow::{ensure, Result};
use std::{
    fs::File,
    io::Write,
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub struct AudioEncoder {
    child: Child,
    input: Option<ChildStdin>,
}
impl AudioEncoder {
    pub fn start(ffmpeg: &Path, output: &Path) -> Result<Self> {
        let mut command = Command::new(ffmpeg);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-n",
                "-f",
                "f32le",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-i",
                "pipe:0",
                "-c:a",
                "aac", "-aac_coder", "fast",
                "-b:a",
                "192k",
                "-f",
                "mp4",
            ])
            .arg(output)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::from(File::create(output.with_extension("m4a.log"))?))
            .spawn()?;
        let input = child.stdin.take();
        Ok(Self { child, input })
    }
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.input.as_mut().unwrap().write_all(bytes)?;
        Ok(())
    }
    pub fn finish(mut self, output: &Path) -> Result<()> {
        self.input.take();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait()? {
                ensure!(status.success(), "실시간 오디오 압축 실패");
                File::create(output.with_extension("m4a.ready"))?;
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "오디오 압축 종료 시간 초과");
            thread::sleep(Duration::from_millis(20));
        }
    }
}
impl Drop for AudioEncoder {
    fn drop(&mut self) {
        self.input.take();
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}
pub fn write_audio(
    file: &mut File,
    encoder: &mut Option<AudioEncoder>,
    bytes: &[u8],
) -> Result<()> {
    file.write_all(bytes)?;
    if let Some(active) = encoder {
        if let Err(error) = active.write(bytes) {
            eprintln!("오디오 압축 중단, 원시 녹음 유지: {error:#}");
            *encoder = None;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_live_encoder_keeps_pcm_and_disables_only_compression() {
        let path = std::env::temp_dir().join(format!(
            "autorecord-audio-{}.pcm",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut file = File::create(&path).unwrap();
        let mut child = Command::new("cmd.exe")
            .args(["/C", "exit 1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        child.wait().unwrap();
        let mut encoder = Some(AudioEncoder { child, input });
        write_audio(&mut file, &mut encoder, b"preserve raw audio").unwrap();
        assert!(encoder.is_none());
        drop(file);
        assert_eq!(std::fs::read(&path).unwrap(), b"preserve raw audio");
        std::fs::remove_file(path).unwrap();
    }
}
