use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
};

pub const CHUNK_SECONDS: u64 = 10;
pub const AUDIO_BYTES_PER_SECOND: u64 = 48000 * 2 * 4;
pub type Shared = Arc<Mutex<Buffer>>;

pub struct Buffer {
    pub folder: PathBuf,
    pub requested: Arc<AtomicBool>,
    pub seconds: u64,
    segments: VecDeque<(u64, f64, f64)>,
    saves: u64,
    pub audio_only: bool,
    pub audio_ends: std::collections::HashMap<String, f64>,
    audio_snapshot_end: f64,
}
impl Buffer {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            requested: Arc::new(AtomicBool::new(false)),
            seconds: 300,
            segments: VecDeque::new(),
            saves: 0,
            audio_only: false,
            audio_ends: std::collections::HashMap::new(),
            audio_snapshot_end: 0.0,
        }
    }
    pub fn complete(&mut self, index: u64, start: f64, end: f64) -> Result<()> {
        ensure!(end > start, "Empty replay segment");
        self.segments.push_back((index, start, end));
        while self
            .segments
            .front()
            .is_some_and(|(_, _, end)| *end < self.segments.back().unwrap().2 - self.seconds as f64 - 10.0)
        {
            let (index, _, _) = self.segments.pop_front().unwrap();
            fs::remove_file(self.folder.join(format!("video-{index}.mp4")))?;
        }
        Ok(())
    }
    pub fn snapshot(&mut self) -> Result<Value> {
        let end = self.segments.back().unwrap().2;
        let start = self
            .segments
            .iter()
            .find(|(_, _, finish)| *finish > end - self.seconds as f64)
            .unwrap()
            .1;
        let output = self.folder.join(format!("save-{}", self.saves));
        fs::create_dir(&output)?;
        let mut segments = Vec::new();
        for &(index, begin, finish) in &self.segments {
            if finish <= start {
                continue;
            }
            let name = format!("video-{index}.mp4");
            fs::hard_link(self.folder.join(&name), output.join(&name))?;
            segments.push(json!({"file":name,"start":begin,"end":finish}));
        }
        for entry in fs::read_dir(&self.folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".f32le") {
                fs::hard_link(entry.path(), output.join(name.as_ref()))?;
            }
        }
        if self.folder.join("audio-tracks.json").is_file() { fs::copy(self.folder.join("audio-tracks.json"), output.join("audio-tracks.json"))?; }
        self.saves += 1;
        Ok(
            json!({"replay_snapshot":output,"start":start,"end":end,"segments":segments,"replay_seconds":self.seconds})
        )
    }
    pub fn audio_snapshot_ready(&self) -> bool {
        self.audio_ends.values().copied().reduce(f64::min).unwrap_or(0.0) > self.audio_snapshot_end
    }
    pub fn audio_snapshot(&mut self) -> Result<Value> {
        let end = self.audio_ends.values().copied().reduce(f64::min).unwrap_or(0.0);
        ensure!(self.audio_snapshot_ready(), "Audio buffer has no new samples");
        let output = self.folder.join(format!("save-{}", self.saves));
        fs::create_dir(&output)?;
        for entry in fs::read_dir(&self.folder)? {
            let entry = entry?;
            if entry.path().extension().is_some_and(|ext| ext == "f32le") {
                fs::hard_link(entry.path(), output.join(entry.file_name()))?;
            }
        }
        if self.folder.join("audio-tracks.json").is_file() { fs::copy(self.folder.join("audio-tracks.json"), output.join("audio-tracks.json"))?; }
        self.saves += 1;
        self.audio_snapshot_end = end;
        self.requested.store(false, Ordering::Relaxed);
        Ok(json!({"replay_snapshot":output,"start":(end-self.seconds as f64).max(0.0),"end":end,"segments":[],"replay_seconds":self.seconds,"audio_only":true}))
    }
}

pub struct Audio {
    buffer: Shared,
    folder: PathBuf,
    seconds: u64,
    name: String,
    index: Option<u64>,
    file: Option<File>,
    written: u64,
    announced: u64,
    audio_only: bool,
}
impl Audio {
    #[cfg(test)]
    pub fn new(buffer: Shared, microphone: bool) -> Self {
        Self::named(buffer, if microphone { "microphone" } else { "desktop" }.into())
    }
    pub fn named(buffer: Shared, name: String) -> Self {
        let (folder, seconds, audio_only) = { let state = buffer.lock().unwrap(); (state.folder.clone(), state.seconds, state.audio_only) };
        Self {
            buffer,
            folder,
            seconds,
            name,
            index: None,
            file: None,
            written: 0,
            announced: 0,
            audio_only,
        }
    }
    pub fn write(&mut self, mut bytes: &[u8]) -> Result<()> {
        let chunk_bytes = CHUNK_SECONDS * AUDIO_BYTES_PER_SECOND;
        while !bytes.is_empty() {
            let index = self.written / chunk_bytes;
            if self.index != Some(index) {
                // Only coordinate file creation/deletion with snapshots, never audio writes or stdout.
                let _buffer = self.buffer.lock().unwrap();
                self.file = Some(
                    OpenOptions::new()
                        .create_new(true)
                        .write(true)
                        .open(self.folder.join(format!("{}-{index}.f32le", self.name)))?,
                );
                self.index = Some(index);
                // Keep 20 seconds beyond the video buffer so detection and snapshots can read safely.
                let retained_chunks = self.seconds / CHUNK_SECONDS + 3;
                if index >= retained_chunks {
                    fs::remove_file(self.folder.join(format!(
                        "{}-{}.f32le",
                        self.name,
                        index - retained_chunks
                    )))?;
                }
            }
            let count = (chunk_bytes - self.written % chunk_bytes).min(bytes.len() as u64) as usize;
            self.file.as_mut().unwrap().write_all(&bytes[..count])?;
            self.written += count as u64;
            bytes = &bytes[count..];
        }
        let tick = self.written / (AUDIO_BYTES_PER_SECOND / 2);
        if tick >= 2 && tick > self.announced {
            self.announced = tick;
            self.file.as_mut().unwrap().flush()?;
            if self.audio_only { self.buffer.lock().unwrap().audio_ends.insert(self.name.clone(), self.written as f64 / AUDIO_BYTES_PER_SECOND as f64); }
            println!("{}", json!({"replay_audio":self.name,"tick":tick}));
            std::io::stdout().flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_snapshot_waits_for_new_samples_on_every_track() {
        let mut buffer = Buffer::new(PathBuf::from("unused"));
        assert!(!buffer.audio_snapshot_ready());
        buffer.audio_snapshot_end = 3.0;
        buffer.audio_ends.insert("desktop".into(), 3.5);
        buffer.audio_ends.insert("microphone".into(), 3.0);
        assert!(!buffer.audio_snapshot_ready());
        assert!(buffer.audio_snapshot().is_err());
        buffer.audio_ends.insert("microphone".into(), 3.5);
        assert!(buffer.audio_snapshot_ready());
    }
    #[test]
    fn audio_snapshot_needs_no_video_and_uses_the_shortest_ready_track() {
        let directory = std::env::temp_dir().join(format!("audio-only-snapshot-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let mut buffer = Buffer::new(directory.clone());
        buffer.audio_only = true;
        buffer.seconds = 30;
        buffer.audio_ends.insert("desktop".into(), 62.0);
        buffer.audio_ends.insert("microphone".into(), 61.5);
        fs::write(directory.join("desktop-6.f32le"), b"desktop").unwrap();
        fs::write(directory.join("microphone-6.f32le"), b"mic").unwrap();
        let event = buffer.audio_snapshot().unwrap();
        assert_eq!(event["start"], 31.5);
        assert_eq!(event["end"], 61.5);
        assert_eq!(event["audio_only"], true);
        assert_eq!(event["segments"], json!([]));
        assert_eq!(fs::read(directory.join("save-0/desktop-6.f32le")).unwrap(), b"desktop");
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn audio_writes_continue_while_snapshot_holds_the_buffer_lock() {
        let directory = std::env::temp_dir().join(format!("replay-audio-lock-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let shared = Arc::new(Mutex::new(Buffer::new(directory.clone())));
        let mut audio = Audio::new(shared.clone(), false);
        audio.write(&[1; 8]).unwrap();
        let guard = shared.lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            audio.write(&[2; 8]).unwrap();
            tx.send(()).unwrap();
        });
        let completed = rx.recv_timeout(std::time::Duration::from_secs(1));
        drop(guard);
        worker.join().unwrap();
        assert!(completed.is_ok(), "Audio waited for a snapshot lock");
        assert_eq!(fs::read(directory.join("desktop-0.f32le")).unwrap(), [1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2]);
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn short_replay_keeps_only_selected_duration_plus_segment_margin() {
        let directory = std::env::temp_dir().join(format!("replay-duration-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let mut buffer = Buffer::new(directory.clone());
        buffer.seconds = 30;
        for index in 0..10 {
            fs::write(directory.join(format!("video-{index}.mp4")), b"video").unwrap();
            buffer.complete(index, index as f64 * 10.0, (index + 1) as f64 * 10.0).unwrap();
        }
        assert!(!directory.join("video-0.mp4").exists());
        assert!(directory.join("video-7.mp4").exists());
        assert_eq!(buffer.segments.len(), 5);
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn announces_half_second_steps_after_first_full_window() {
        let directory = std::env::temp_dir().join(format!("replay-half-step-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let shared = Arc::new(Mutex::new(Buffer::new(directory.clone())));
        let mut audio = Audio::new(shared, false);
        let half = vec![0; (AUDIO_BYTES_PER_SECOND / 2) as usize];
        audio.write(&half).unwrap();
        assert_eq!(audio.announced, 0);
        audio.write(&half).unwrap();
        assert_eq!(audio.announced, 2);
        audio.write(&half).unwrap();
        assert_eq!(audio.announced, 3);
        drop(audio);
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn rolling_audio_splits_at_exact_sample_boundary() {
        let directory = std::env::temp_dir().join(format!(
            "replay-audio-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let shared = Arc::new(Mutex::new(Buffer::new(directory.clone())));
        let mut audio = Audio::new(shared, false);
        let chunk = CHUNK_SECONDS * AUDIO_BYTES_PER_SECOND;
        audio.write(&vec![1; chunk as usize + 8]).unwrap();
        drop(audio);
        assert_eq!(
            fs::metadata(directory.join("desktop-0.f32le"))
                .unwrap()
                .len(),
            chunk
        );
        assert_eq!(fs::read(directory.join("desktop-1.f32le")).unwrap(), [1; 8]);
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn audio_retention_deletes_only_expired_chunk() {
        let directory = std::env::temp_dir().join(format!("replay-retention-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("desktop-0.f32le"), b"expired").unwrap();
        fs::write(directory.join("keep.txt"), b"keep").unwrap();
        let shared = Arc::new(Mutex::new(Buffer::new(directory.clone())));
        let mut audio = Audio::new(shared, false);
        audio.written = 33 * CHUNK_SECONDS * AUDIO_BYTES_PER_SECOND;
        audio.write(&[0; 8]).unwrap();
        drop(audio);
        assert!(!directory.join("desktop-0.f32le").exists());
        assert_eq!(fs::read(directory.join("desktop-33.f32le")).unwrap(), [0; 8]);
        assert_eq!(fs::read(directory.join("keep.txt")).unwrap(), b"keep");
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn snapshot_pins_files_and_retention_removes_only_old_buffer_segments() {
        let directory = std::env::temp_dir().join(format!(
            "replay-video-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let mut buffer = Buffer::new(directory.clone());
        for index in 0..32 {
            fs::write(directory.join(format!("video-{index}.mp4")), b"video").unwrap();
            buffer
                .complete(index, index as f64 * 10.0, (index + 1) as f64 * 10.0)
                .unwrap();
        }
        buffer.snapshot().unwrap();
        for index in 32..65 {
            fs::write(directory.join(format!("video-{index}.mp4")), b"video").unwrap();
            buffer
                .complete(index, index as f64 * 10.0, (index + 1) as f64 * 10.0)
                .unwrap();
        }
        assert!(!directory.join("video-2.mp4").exists());
        assert!(directory.join("save-0/video-2.mp4").exists());
        assert!(buffer.segments.len() <= 32);
        fs::remove_dir_all(directory).unwrap();
    }
}
