//! Direct, synchronous array replay with optional per-frame speaker counts.
//! Reports measurable activity and output changes without transcribing audio.
use anyhow::{Context, Result, ensure};
use micmesh_core::{
    Frame, HOP, RATE,
    array::{ArrayMixer, Mix, Settings},
};
use std::{collections::BTreeSet, path::Path};

#[derive(Default, Debug)]
struct Report {
    ticks: usize,
    active: usize,
    overlap: usize,
    fused: usize,
    triple: usize,
    peak: usize,
    silent: usize,
    flips: usize,
    previous: Option<u64>,
    talk: f64,
    pause: f64,
    pauses: usize,
    members: BTreeSet<u64>,
}
impl Report {
    fn push(&mut self, mix: Mix, labels: &[u8]) {
        let t = self.ticks;
        self.ticks += 1;
        let power = mix
            .samples
            .iter()
            .map(|v| f64::from(*v).powi(2))
            .sum::<f64>()
            / HOP as f64;
        if labels[t] != 0 {
            self.active += 1;
            self.overlap += usize::from(labels[t] > 1);
            self.fused += usize::from(mix.contributors >= 2);
            self.triple += usize::from(mix.contributors >= 3);
            self.peak = self.peak.max(mix.contributors);
            self.talk += power;
            self.silent += usize::from(power < 1e-12);
        } else if labels[t.saturating_sub(20)..(t + 21).min(labels.len())]
            .iter()
            .all(|&v| v == 0)
        {
            self.pause += power;
            self.pauses += 1;
        }
        if let Some(id) = mix.reference {
            self.members.insert(id);
        }
        self.flips += usize::from(self.previous.is_some() && self.previous != mix.reference);
        self.previous = mix.reference;
    }
    fn ratio(&self) -> Option<f64> {
        (self.pauses > 0 && self.active > 0 && self.pause > 0.).then(|| {
            10. * ((self.talk / self.active as f64) / (self.pause / self.pauses as f64)).log10()
        })
    }
}

fn process(path: &Path) -> Result<()> {
    let mut input = hound::WavReader::open(path)?;
    let spec = input.spec();
    let channels = usize::from(spec.channels);
    let labels =
        std::fs::read(path.with_extension("counts")).context("need per-frame speaker counts")?;
    ensure!(
        spec.sample_rate == RATE
            && spec.bits_per_sample == 16
            && spec.sample_format == hound::SampleFormat::Int
            && channels == 8,
        "expected 8ch, 16 kHz signed 16-bit"
    );
    ensure!(
        input.duration() as usize == labels.len() * HOP,
        "incorrect label count"
    );
    let subsets: Vec<Vec<usize>> =
        vec![vec![0], vec![0, 4], vec![0, 3, 6], (0..channels).collect()];
    let mut mixers = vec![];
    for ids in &subsets {
        let mut engine = ArrayMixer::new();
        for &id in ids {
            engine.configure(id as u64, Settings::default());
        }
        mixers.push((engine, Report::default()));
    }
    let mut samples = input.samples::<i16>();
    let mut pcm: [Frame; 8] = [[0.; HOP]; 8];
    for _ in 0..labels.len() {
        for t in 0..HOP {
            for c in &mut pcm {
                c[t] = samples.next().context("truncated input")?? as f32 / 32768.;
            }
        }
        for (ids, (engine, report)) in subsets.iter().zip(&mut mixers) {
            for &id in ids {
                engine.submit(id as u64, pcm[id]);
            }
            if let Some(m) = engine.advance() {
                report.push(m, &labels);
            }
        }
    }
    println!("{}", path.file_stem().unwrap_or_default().to_string_lossy());
    for (ids, (engine, mut report)) in subsets.into_iter().zip(mixers) {
        for m in engine.finish() {
            report.push(m, &labels);
        }
        ensure!(report.ticks == labels.len(), "incorrect output length");
        println!(
            "channels={ids:?} ticks={} speech={} overlap={} fused={} triple={} max_channels={} silent_speech={} ref_changes={} active_references={} pause_ticks={} speech_to_pause_dB={:.2?}",
            report.ticks,
            report.active,
            report.overlap,
            report.fused,
            report.triple,
            report.peak,
            report.silent,
            report.flips,
            report.members.len(),
            report.pauses,
            report.ratio()
        );
    }
    Ok(())
}
fn main() -> Result<()> {
    let files = std::env::args_os().skip(1);
    ensure!(files.len() > 0, "meeting_check target/meetings/*.wav");
    for arg in files {
        process(Path::new(&arg))?;
    }
    Ok(())
}
