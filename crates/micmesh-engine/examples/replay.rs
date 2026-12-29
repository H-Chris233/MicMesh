//! Synthetic input clocks, accelerated by default or wall-paced with --paced.
//! No microphone or HAL device I/O. Packet delivery is simulated in both modes.
use anyhow::{Result, ensure};
use micmesh_core::{HOP, RATE, array::Settings};
use micmesh_engine::Session;
use std::time::{Duration, Instant};

fn point(t: f64, seed: u32) -> f32 {
    let sample = |i: i64| {
        let x = (i as u32).wrapping_mul(0x9e3779b9).wrapping_add(seed);
        let x = (x ^ (x >> 16)).wrapping_mul(0x85ebca6b);
        (x ^ (x >> 13)) as i32 as f32 / 2147483648.
    };
    let x = t / 2.35;
    let i = x.floor() as i64;
    let a = sample(i);
    a + (sample(i + 1) - a) * (x - i as f64) as f32
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let seconds = args.get(1).map_or(Ok(120), |s| s.parse::<usize>())?;
    let channels = args.get(2).map_or(Ok(3), |s| s.parse::<usize>())?;
    let paced = args.iter().any(|s| s == "--paced");
    let blind = args.iter().any(|s| s == "--nominal");
    ensure!(
        channels > 0 && seconds > 0,
        "usage: replay SECONDS CHANNELS [--nominal] [--paced]"
    );
    let mut session = Session::default();
    let mut sources = vec![];
    for i in 0..channels {
        let rate = if i % 2 == 0 { 44100 } else { 48000 };
        let ppm = [150., 0., -180., 80., -90., 20., -25., 65.][i % 8];
        let delay = match i {
            0 => 0.,
            1 => 8.4,
            2 => -11.8,
            _ => ((i as f64 * 16.7) % 60.) - 30.,
        };
        let key = session.connect(
            i as u64,
            rate,
            Settings {
                prefer: i == 0,
                ..Default::default()
            },
        )?;
        sources.push((key, rate, ppm, delay, 0u64));
    }
    let mut worst_late = 0f64;
    let mut full = 0;
    let mut no_input = 0;
    let mut rendered = 0;
    let mut costs = vec![];
    let mut elapsed = Vec::new();
    let origin = Instant::now();
    let mut lateness = Vec::with_capacity(seconds * 100);
    for k in 0..seconds * 100 {
        let due = origin + Duration::from_millis(10 * k as u64);
        if paced {
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        let at = k as i64 * HOP as i64;
        let mut cost = 0.;
        for (i, (token, hz, ppm, delay, index)) in sources.iter_mut().enumerate() {
            let nominal = RATE as f64 / *hz as f64;
            let step = nominal / (1. + *ppm * 1e-6);
            while (*index as f64) * step < (at + 640) as f64 {
                let n = [160, 256, 401, 470, 512][(*index as usize / 160 + i) % 5];
                let mut block = [0f32; 512];
                let t = *index as f64 * step;
                for (j, x) in block[..n].iter_mut().enumerate() {
                    let pos = t + step * j as f64;
                    *x = 0.35 * point(pos - *delay, 0)
                        + 0.14 * point(pos, (i as u32 + 1).wrapping_mul(188119));
                }
                let stamp = if blind {
                    (*index as f64 * nominal).round() as i64
                } else {
                    t.round() as i64 + [0, 3, -2, 2, -3][*index as usize % 5]
                };
                let before = Instant::now();
                session.feed(*token, *index, stamp, &block[..n])?;
                cost += before.elapsed().as_secs_f64();
                *index += n as u64;
            }
        }
        let start = Instant::now();
        let out = session.tick(at)?;
        cost += start.elapsed().as_secs_f64();
        costs.push(cost * 1000.);
        if paced {
            // End-to-end includes scheduling jitter and input synthesis.
            lateness.push(due.elapsed().as_secs_f64() * 1000.);
            if (k + 1) % 6000 == 0 {
                println!(
                    "elapsed={:.2}s frames={} gaps={} full={}",
                    origin.elapsed().as_secs_f64(),
                    k + 1,
                    no_input,
                    full
                );
            }
        }
        if let Some(o) = out {
            rendered += 1;
            if o.contributors == channels {
                full += 1;
            }
            if o.contributors == 0 {
                no_input += 1;
            }
            if k > seconds * 50 {
                for m in session.meters() {
                    if let Some(d) = m.lag {
                        worst_late = worst_late.max((d as f64).abs());
                    }
                }
            }
        }
    }
    for (token, _, _, _, _) in &sources {
        elapsed.push(session.ppm(token.id).unwrap().round() as i64);
    }
    for tail in session.finish() {
        rendered += 1;
        full += usize::from(tail.contributors == channels);
        no_input += usize::from(tail.contributors == 0);
    }
    costs.sort_by(f64::total_cmp);
    println!(
        "source={}s, inputs={}, nominal={}, ticks={}, all_contributing={}, gaps={}, max_abs_lag_second_half={:.2} samples",
        seconds, channels, blind, rendered, full, no_input, worst_late
    );
    println!(
        "trim_ppm={elapsed:?} | DSP + resampling per 10 ms, p50={:.4} ms p95={:.4} ms p99={:.4} ms max={:.4} ms",
        costs[costs.len() / 2],
        costs[costs.len() * 95 / 100],
        costs[costs.len() * 99 / 100],
        costs.last().unwrap()
    );
    println!(
        "DSP ticks over 10 ms: {}",
        costs.iter().filter(|&&v| v > 10.).count()
    );
    if paced {
        lateness.sort_by(f64::total_cmp);
        println!(
            "wall-paced simulation | seconds={:.3} | scheduled tick to finished p95={:.4} ms p99={:.4} ms max={:.4} ms deadline_misses={}",
            origin.elapsed().as_secs_f64(),
            lateness[lateness.len() * 95 / 100],
            lateness[lateness.len() * 99 / 100],
            lateness.last().unwrap(),
            lateness.iter().filter(|&&v| v > 10.).count()
        );
    }
    ensure!(rendered == seconds * 100, "incorrect timebase");
    if !blind {
        ensure!(no_input == 0, "unexpected outage");
        if seconds >= 35 {
            for (i, (_, _, ppm, _, _)) in sources.iter().enumerate() {
                ensure!(
                    (elapsed[i] as f64 - ppm).abs() < 25.,
                    "unstable rate correction for device {i}"
                );
            }
        }
        if channels == 3 {
            ensure!(full * 10 > rendered * 9, "fusion lost");
        }
    }
    Ok(())
}
