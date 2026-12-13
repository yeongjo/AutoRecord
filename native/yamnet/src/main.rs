use anyhow::{ensure, Context, Result};
use autorecord_yamnet::Yamnet;
use std::{
    env,
    io::{self, Read, Write},
    path::Path,
    time::Instant,
};

fn main() -> Result<()> {
    let args: Vec<String> = env::args().collect();
    ensure!(
        args.len() == 2,
        "Usage: autorecord-yamnet MODEL_DIRECTORY (stdin: 16000 float32 samples per request)"
    );
    let mut model = Yamnet::load(Path::new(&args[1]))?;
    let mut output = io::stdout().lock();
    writeln!(output, "{{\"ready\":true}}")?;
    output.flush()?;
    let mut input = io::stdin().lock();
    let mut raw = vec![0u8; 16000 * 4];
    loop {
        if input.read(&mut raw[..1])? == 0 {
            break;
        }
        input
            .read_exact(&mut raw[1..])
            .context("Incomplete audio window")?;
        let samples: Vec<f32> = raw
            .chunks_exact(4)
            .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
            .collect();
        let started = Instant::now();
        let scores = model.scores(&samples)?;
        writeln!(
            output,
            "{}",
            serde_json::json!({"scores": scores, "inference_ms": started.elapsed().as_secs_f64() * 1000.0})
        )?;
        output.flush()?;
    }
    Ok(())
}
