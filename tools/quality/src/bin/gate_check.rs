//! Pass labeled local fixture pairs through the same encoder, threshold and
//! time-limited gate as the desktop. Never opens Keychain or a microphone.
use anyhow::{Result, ensure};
use micmesh_core::{Frame, HOP, RATE};
use micmesh_engine::verification::{DELAY, GRACE, STRICT_MATCH, StrictGate, WINDOW};
use micmesh_speaker::{Encoder, Template};
use std::{path::Path, time::Instant};

fn load(p: &str) -> Result<Vec<f32>> {
    let mut w = hound::WavReader::open(p)?;
    ensure!(
        w.spec().sample_rate == RATE && w.spec().channels == 1 && w.spec().bits_per_sample == 16,
        "expected 16 kHz mono s16 WAV"
    );
    let pcm = w
        .samples::<i16>()
        .map(|s| s.map(|x| x as f32 / 32768.))
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(pcm.len() >= HOP * WINDOW, "one complete window required");
    Ok(pcm)
}

#[derive(Default)]
struct Totals {
    segments: usize,
    approved: usize,
    played: usize,
    samples: usize,
    timeouts: usize,
}
fn scenario(encoder: &Encoder, speaker: &Template, clip: &[f32], totals: &mut Totals) {
    let mut gate = StrictGate::new(1);
    let frames = clip.len().div_ceil(HOP);
    let mut position = 0;
    for i in 0..frames + DELAY {
        let block: Frame = std::array::from_fn(|j| clip.get(i * HOP + j).copied().unwrap_or(0.));
        let (out, job, permit) = gate.push(Some(1), block);
        if let Some(req) = job
            && req.ticket.first_tick < frames as u64
        {
            totals.segments += 1;
            let start = Instant::now();
            let score = encoder
                .encode(&req.samples)
                .ok()
                .and_then(|v| v.similarity(speaker));
            // Count inference timeouts conservatively. This offline loop
            // simulates decision timing, not scheduling of a live worker.
            if start.elapsed().as_millis() > GRACE as u128 * 10 {
                totals.timeouts += 1;
            } else if score.is_some_and(|s| s >= STRICT_MATCH) {
                assert!(gate.approve(req.ticket));
                totals.approved += 1;
            }
        }
        if i < DELAY {
            assert!(!permit);
            continue;
        }
        let n = HOP.min(clip.len() - position);
        if permit {
            assert_eq!(out[..n], clip[position..position + n]);
            totals.played += n;
        } else {
            assert_eq!(out, [0.; HOP]);
        }
        totals.samples += n;
        position += n;
    }
    assert_eq!(position, clip.len());
}

fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    ensure!(
        args.len() >= 5 && args.len() % 2 == 1,
        "gate_check CAM++.onnx ENROLL.wav TEST.wav ENROLL2.wav TEST2.wav ..."
    );
    let model = Path::new(&args[0]);
    ensure!(
        model.file_name().and_then(|n| n.to_str()) == Some(micmesh_speaker::PRIMARY_MODEL),
        "use the desktop CAM++ model"
    );
    let encoder = Encoder::open(model)?;
    let mut pairs = Vec::new();
    for pair in args[1..].as_chunks::<2>().0 {
        let pcm = load(&pair[0])?;
        let template = encoder.encode(&pcm)?;
        pairs.push((template, pcm, load(&pair[1])?));
    }
    let mut cohorts = std::collections::BTreeMap::<&str, Totals>::new();
    for (i, (template, a, b)) in pairs.iter().enumerate() {
        let mut check = |name: &'static str, x: &[f32]| {
            scenario(&encoder, template, x, cohorts.entry(name).or_default())
        };
        check("same-label", b);
        check("short-300ms", &b[..HOP * 30]);
        check("exact-replay", a);
        for (j, (_, _, other)) in pairs.iter().enumerate() {
            if i == j {
                continue;
            }
            check("other-label", other);
            for (level, name) in [
                (1., "overlap-equal-mix"),
                (0.25, "overlap-quieter-interferer"),
            ] {
                let mixed = b
                    .iter()
                    .zip(other)
                    .map(|(x, y)| (x + y * level) / (1. + level))
                    .collect::<Vec<_>>();
                check(name, &mixed);
            }
        }
    }
    println!(
        "CAM++ gate: threshold={STRICT_MATCH} delay={}ms; open microphone with zero-padded final window",
        DELAY * 10
    );
    for (name, s) in cohorts {
        println!(
            "{name}: approved={}/{} waveform_ms={}/{} inference_timeouts={}",
            s.approved,
            s.segments,
            s.played / 16,
            s.samples / 16,
            s.timeouts
        );
    }
    Ok(())
}
