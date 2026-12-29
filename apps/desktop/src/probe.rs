//! Explicit, local-only device diagnostic. No sinks, network, model or files.
use crate::native;
use anyhow::{Result, ensure};
use micmesh_capture::{Input, elapsed_samples, inputs};
use micmesh_core::{HOP, RATE};
use micmesh_engine::{Session, policy::Transport};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Stats {
    hz: u32,
    native: usize,
    failed: bool,
    first: Option<i64>,
    last: Option<i64>,
    valid: usize,
    peak: f32,
    energy: f64,
}
impl Stats {
    fn inspect(&mut self, pcm: &[f32], t: i64) {
        self.first.get_or_insert(t);
        self.last = Some(t);
        self.valid += 1;
        for &v in pcm {
            self.peak = self.peak.max(v.abs());
            self.energy += f64::from(v).powi(2);
        }
    }
    fn report(&self, kind: Transport, epoch: i64) {
        let count = self.valid * HOP;
        let rms = (self.energy / count.max(1) as f64).sqrt();
        let span = match (self.first, self.last) {
            (Some(a), Some(b)) => ((b - a) / HOP as i64 + 1) as usize,
            _ => 0,
        };
        let first_ms = self.first.map(|a| (a - epoch) * 1000 / i64::from(RATE));
        println!(
            "{kind:?} | rate={} | callback_samples={} | first_ms={first_ms:?} | valid_10ms={} | internal_gaps={} | peak={:.1} dBFS | rms={:.1} dBFS | driver_error={}",
            self.hz,
            self.native,
            self.valid,
            span - self.valid,
            20. * self.peak.max(1e-6).log10(),
            20. * rms.max(1e-6).log10(),
            self.failed
        );
    }
}

pub fn run() -> Result<()> {
    ensure!(
        native::access() == 1,
        "requires existing microphone authorization"
    );
    let kinds = [Transport::Bluetooth, Transport::Continuity];
    let list = inputs()?;
    let mut s = Session::default();
    let clock = Instant::now();
    let mut streams = Vec::new();
    let mut stats: [Stats; 2] = Default::default();
    for (index, kind) in kinds.into_iter().enumerate() {
        let matches = list
            .iter()
            .filter(|dev| native::transport(&dev.uid) == kind)
            .collect::<Vec<_>>();
        ensure!(
            matches.len() == 1,
            "expected a single {kind:?} input, found {}",
            matches.len()
        );
        let input = Input::open(&matches[0].id, clock)?;
        stats[index].hz = input.rate();
        let token = s.connect(index as u64, input.rate(), Default::default())?;
        streams.push((input, token));
    }
    let mut at = None;
    let mut shared = 0;
    let mut both = 0;
    let mut empty = 0;
    let mut ticks = 0;
    let epoch = elapsed_samples(clock);
    let deadline = Instant::now() + Duration::from_secs(10);
    // Both devices are prepared before starting their capture clocks.
    for (stream, _) in &streams {
        stream.start()?;
    }
    let mut tick = |s: &mut Session, t: i64, stats: &mut [Stats; 2]| -> Result<()> {
        let out = s.tick(t)?;
        if let Some(m) = out {
            ticks += 1;
            if m.contributors == 2 {
                shared += 1;
            }
            if m.contributors == 0 {
                empty += 1;
            }
        }
        let mut present = 0;
        for (i, stat) in stats.iter_mut().enumerate() {
            if let Some(f) = s.monitor(i as u64) {
                stat.inspect(f, t);
                present += 1;
            }
        }
        if present == 2 {
            both += 1;
        }
        Ok(())
    };
    while Instant::now() < deadline {
        for ((input, token), stat) in streams.iter().zip(&mut stats) {
            stat.native += input.pump(&mut s, *token)?;
            stat.failed |= input.failed();
        }
        if at.is_none() {
            at = s.earliest();
        }
        let now = elapsed_samples(clock);
        if let Some(t) = &mut at {
            while *t + HOP as i64 * 15 < now && Instant::now() < deadline {
                tick(&mut s, *t, &mut stats)?;
                *t += HOP as i64;
            }
        }
        std::thread::sleep(
            deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(3)),
        );
    }
    drop(streams);
    if let Some(mut t) = at {
        while t + HOP as i64 <= epoch + 10 * i64::from(RATE) {
            tick(&mut s, t, &mut stats)?;
            t += HOP as i64;
        }
    }
    for (stat, kind) in stats.iter().zip(kinds) {
        stat.report(kind, epoch);
    }
    println!(
        "ticks={ticks} | simultaneous_10ms={both} | fused_10ms={shared} | no_source_10ms={empty}"
    );
    Ok(())
}
