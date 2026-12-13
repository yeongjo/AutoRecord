use anyhow::{ensure, Result};
use ort::{session::Session, value::Tensor};
use rustfft::{num_complex::Complex, Fft, FftPlanner};
use std::{fs, path::Path, sync::Arc};

pub struct Yamnet {
    classifier: Session,
    fft: Arc<dyn Fft<f32>>,
    mel: Vec<f32>,
    hann: Vec<f32>,
}

fn read_floats(path: &Path, count: usize) -> Result<Vec<f32>> {
    let raw = fs::read(path)?;
    ensure!(
        raw.len() == count * 4,
        "Invalid constants: {}",
        path.display()
    );
    let values: Vec<f32> = raw
        .chunks_exact(4)
        .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
        .collect();
    ensure!(values.iter().all(|v| v.is_finite()), "Non-finite constants");
    Ok(values)
}

impl Yamnet {
    pub fn load(directory: &Path) -> Result<Self> {
        let classifier = Session::builder()?
            .with_intra_threads(1)?
            .commit_from_file(directory.join("classifier.onnx"))?;
        Ok(Self {
            classifier,
            fft: FftPlanner::new().plan_fft_forward(512),
            mel: read_floats(&directory.join("mel.f32le"), 257 * 64)?,
            hann: read_floats(&directory.join("hann.f32le"), 400)?,
        })
    }

    pub fn scores(&mut self, audio: &[f32]) -> Result<Vec<Vec<f32>>> {
        ensure!(
            audio.len() == 16000,
            "Expected one second of 16 kHz mono audio"
        );
        ensure!(audio.iter().all(|v| v.is_finite()), "Non-finite audio");
        // Match YAMNet's 0.975 s minimum plus complete 0.48 s hops: 1 s yields 2 patches.
        let mut features = vec![0.0f32; 144 * 64];
        let mut fft_buffer = vec![Complex::new(0.0, 0.0); 512];
        for frame in 0..144 {
            fft_buffer.fill(Complex::new(0.0, 0.0));
            for sample in 0..400 {
                fft_buffer[sample].re =
                    audio.get(frame * 160 + sample).copied().unwrap_or(0.0) * self.hann[sample];
            }
            self.fft.process(&mut fft_buffer);
            for (bin, value) in fft_buffer.iter().take(257).enumerate() {
                let magnitude = value.norm();
                for band in 0..64 {
                    features[frame * 64 + band] += magnitude * self.mel[bin * 64 + band];
                }
            }
            for band in 0..64 {
                features[frame * 64 + band] = (features[frame * 64 + band] + 0.001).ln();
            }
        }
        let mut scores = Vec::with_capacity(2);
        for patch in 0..2 {
            let start = patch * 48 * 64;
            let input = Tensor::from_array((
                [1usize, 96, 64, 1],
                features[start..start + 96 * 64].to_vec(),
            ))?;
            let outputs = self.classifier.run(ort::inputs![input])?;
            let row = outputs[0].try_extract_tensor::<f32>()?.1.to_vec();
            ensure!(
                row.len() == 521 && row.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
                "Invalid class scores"
            );
            scores.push(row);
        }
        Ok(scores)
    }
}
