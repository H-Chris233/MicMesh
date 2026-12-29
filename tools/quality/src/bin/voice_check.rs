//! Compare explicitly supplied 16 kHz mono test utterances. Never enrolls.
use anyhow::{Context, Result, ensure};
use micmesh_speaker::Encoder;
use std::{path::Path, time::Instant};

fn main() -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let encoder = Encoder::open(Path::new(args.first().context("provide model path")?))?;
    ensure!(
        args.len() >= 3 && args.len() % 2 == 1,
        "provide reference/test WAV pairs"
    );
    let mut vectors = vec![];
    for input in &args[1..] {
        let mut reader = hound::WavReader::open(input)?;
        let spec = reader.spec();
        ensure!(
            spec.sample_rate == 16000 && spec.channels == 1 && spec.bits_per_sample == 16,
            "expected s16 mono 16 kHz WAV"
        );
        let mut pcm = reader
            .samples::<i16>()
            .map(|s| s.map(|v| v as f32 / 32768.))
            .collect::<Result<Vec<_>, _>>()?;
        if let Ok(t) = std::env::var("MM_WINDOW_MS") {
            pcm.truncate(t.parse::<usize>()? * 16);
        }
        let start = Instant::now();
        let v = encoder.encode(&pcm)?;
        let encoded = encoder.decode(&v.bytes())?;
        ensure!(
            v.similarity(&encoded).unwrap() > 0.9999,
            "template roundtrip"
        );
        vectors.push(v);
        println!(
            "{:.2}s -> {:.2} ms",
            pcm.len() as f64 / 16000.,
            start.elapsed().as_secs_f64() * 1000.
        );
    }
    let mut same = vec![];
    let mut different = vec![];
    for (i, pair) in vectors.as_chunks::<2>().0.iter().enumerate() {
        for (j, other) in vectors.as_chunks::<2>().0.iter().enumerate() {
            let score = pair[0].similarity(&other[1]).unwrap();
            if i == j {
                same.push(score);
            } else {
                different.push(score);
            }
        }
    }
    println!("same-label {same:.3?}, different-label {different:.3?}");
    Ok(())
}
