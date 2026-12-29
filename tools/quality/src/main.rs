//! Offline CER comparison, separate from production builds. Never reads a
//! real microphone. Inputs are a model directory and a three-column TSV.
use anyhow::{Context, Result, ensure};
use micmesh_core::{
    HOP, Mixer, RATE,
    array::{ArrayMixer, Settings},
};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};

fn distance(a: &str, b: &str) -> usize {
    let a = a.chars().collect::<Vec<_>>();
    let mut previous = (0..=a.len()).collect::<Vec<_>>();
    let mut current = previous.clone();
    for (i, x) in b.chars().enumerate() {
        current[0] = i + 1;
        for (j, &y) in a.iter().enumerate() {
            current[j + 1] = (current[j] + 1)
                .min(previous[j + 1] + 1)
                .min(previous[j] + usize::from(x != y));
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[a.len()]
}

fn recognize(model: &OfflineRecognizer, pcm: &[f32]) -> Result<String> {
    let stream = model.create_stream();
    stream.accept_waveform(RATE as i32, pcm);
    model.decode(&stream);
    Ok(stream
        .get_result()
        .context("no ASR result")?
        .text
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect())
}

const CASES: usize = 10;

fn pair_baseline(input: &[Vec<f32>]) -> Vec<f32> {
    let mut m = Mixer::new();
    let mut data = Vec::new();
    for at in (0..input[0].len()).step_by(HOP) {
        let frame = |i: usize| std::array::from_fn(|j| input[i].get(at + j).copied().unwrap_or(0.));
        if let Some(y) = m.push(Some(&frame(0)), Some(&frame(1))) {
            data.extend(y.samples);
        }
    }
    for tail in m.finish() {
        data.extend(tail.samples);
    }
    data.truncate(input[0].len());
    data
}

fn mix(input: &[Vec<f32>], subset: usize) -> (Vec<f32>, usize) {
    let mut m = ArrayMixer::new();
    m.set_fusion(subset != 8);
    let subset = if subset == 8 { 7 } else { subset };
    let mut data = Vec::new();
    let mut fused = 0;
    for i in 0..input.len() {
        if subset & (1 << i) != 0 {
            m.configure(i as u64, Settings::default());
        }
    }
    for at in (0..input[0].len()).step_by(HOP) {
        for (i, track) in input.iter().enumerate() {
            if subset & (1 << i) == 0 {
                continue;
            }
            m.submit(
                i as u64,
                std::array::from_fn(|j| track.get(at + j).copied().unwrap_or(0.)),
            );
        }
        if let Some(o) = m.advance() {
            data.extend(o.samples);
            fused += usize::from(o.contributors >= 2);
        }
    }
    for o in m.finish() {
        data.extend(o.samples);
    }
    data.truncate(input[0].len());
    (data, fused)
}

#[derive(Default)]
struct Results {
    chars: usize,
    cases: usize,
    errors: [usize; CASES],
    misses: [usize; CASES],
    first: [usize; CASES],
    last: [usize; CASES],
    oracle: [usize; 2],
    fused: usize,
    ticks: usize,
}
impl Results {
    fn push(
        &mut self,
        reference: &str,
        actual: &[String; CASES],
        errors: &[usize; CASES],
        fused: usize,
        ticks: usize,
    ) {
        self.chars += reference.chars().count();
        self.cases += 1;
        self.fused += fused;
        self.ticks += ticks;
        for (i, out) in actual.iter().enumerate() {
            self.errors[i] += errors[i];
            self.misses[i] += usize::from(out.is_empty());
            self.first[i] += usize::from(reference.chars().next() != out.chars().next());
            self.last[i] += usize::from(reference.chars().next_back() != out.chars().next_back());
        }
        for (n, masks) in [[1, 2, 4], [3, 5, 6]].iter().enumerate() {
            self.oracle[n] += masks.iter().map(|m| errors[*m]).min().unwrap();
        }
    }
    fn report(&self, label: &str) {
        println!(
            "summary {label} cases={} chars={} errors={:?} missing={:?} first_mismatch={:?} last_mismatch={:?} fusion_ticks={}/{} oracle_min_errors_per_clip(single,pair)={:?}",
            self.cases,
            self.chars,
            self.errors,
            self.misses,
            self.first,
            self.last,
            self.fused,
            self.ticks,
            self.oracle
        );
    }
}
fn paired_intervals(speakers: &std::collections::BTreeMap<String, Results>) {
    // Resample whole voice clusters, never individual characters.
    let groups = speakers.values().collect::<Vec<_>>();
    if groups.len() < 2 {
        return;
    }
    for baseline in [1, 3, 8, 9] {
        let mut seed = 76012u64;
        let mut samples = Vec::with_capacity(10000);
        for _ in 0..10000 {
            let mut delta = 0f64;
            let mut symbols = 0usize;
            for _ in 0..groups.len() {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let group = groups[(seed >> 32) as usize % groups.len()];
                delta += group.errors[7] as f64 - group.errors[baseline] as f64;
                symbols += group.chars;
            }
            samples.push(100. * delta / symbols as f64);
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "cluster bootstrap n={} | CER(7) - CER({baseline}) pp | 95% [{:.2},{:.2}]",
            groups.len(),
            samples[249],
            samples[9749]
        );
    }
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    ensure!(
        args.len() >= 3,
        "quality MODEL_DIR FIXTURES.tsv [noise dB below RMS] [scene] [seed]"
    );
    let mut cfg = OfflineRecognizerConfig::default();
    cfg.model_config.zipformer_ctc.model = Some(format!("{}/model.int8.onnx", args[1]));
    cfg.model_config.tokens = Some(format!("{}/tokens.txt", args[1]));
    cfg.model_config.num_threads = 1;
    cfg.model_config.provider = Some("cpu".to_string());
    cfg.decoding_method = Some("greedy_search".into());
    let model = OfflineRecognizer::create(&cfg).context("cannot open Zipformer")?;
    let snr: f32 = args.get(3).map_or(Ok(6.), |v| v.parse())?;
    let mut overall = Results::default();
    let mut speakers = std::collections::BTreeMap::<String, Results>::new();
    let scene = args.get(4).map_or("independent", String::as_str);
    ensure!(
        matches!(
            scene,
            "independent" | "common" | "fan" | "clean" | "clipping" | "copies" | "echo"
        ),
        "invalid scene"
    );
    let mut worst = [0; 2];
    ensure!(snr.is_finite(), "invalid SNR");
    let mut seed = args.get(5).map_or(Ok(163498u32), |v| v.parse())?;
    println!("noise seed {seed}");
    let mut rng = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed as i32) as f32 / 2147483648.
    };
    for (i, line) in std::fs::read_to_string(&args[2])?.lines().enumerate() {
        let fields = line.split('\t').collect::<Vec<_>>();
        ensure!(fields.len() == 3, "need label, path, transcript");
        let mut wav = hound::WavReader::open(fields[1])?;
        let spec = wav.spec();
        ensure!(
            spec.channels == 1 && spec.sample_rate == RATE && spec.bits_per_sample == 16,
            "expected s16 mono 16 kHz"
        );
        let pcm = wav
            .samples::<i16>()
            .map(|s| s.map(|v| v as f32 / 32768.))
            .collect::<Result<Vec<_>, _>>()?;
        let reftext: String = fields[2].chars().filter(|c| c.is_alphanumeric()).collect();
        ensure!(!reftext.is_empty() && !pcm.is_empty(), "empty fixture");
        let rms = (pcm.iter().map(|x| x * x).sum::<f32>() / pcm.len() as f32).sqrt();
        let noise = rms * 3f32.sqrt() * 10f32.powf(-snr / 20.);
        let shared: Vec<_> = if matches!(scene, "common" | "copies") {
            (0..pcm.len()).map(|_| noise * rng()).collect()
        } else {
            vec![]
        };
        let inputs: Vec<Vec<_>> = [0, 13, -7]
            .into_iter()
            .enumerate()
            .map(|(mic, d): (usize, i32)| {
                (0..pcm.len())
                    .map(|j| {
                        let x = pcm
                            .get((j as i64 - i64::from(d)) as usize)
                            .copied()
                            .unwrap_or(0.);
                        let y = match scene {
                            "common" => {
                                x + shared
                                    .get((j as i64 - i64::from(d)) as usize)
                                    .copied()
                                    .unwrap_or(0.)
                            }
                            "copies" => pcm[j] + shared[j],
                            "fan" if mic == 1 => {
                                x + noise
                                    * (0.4 * rng()
                                        + 2.5
                                            * (std::f32::consts::TAU * 96. * j as f32
                                                / RATE as f32)
                                                .sin())
                            }
                            "clean" => x,
                            "clipping" if mic == 2 => (x + noise * rng()) * 15.,
                            "echo" => {
                                x + noise * rng()
                                    + 0.55
                                        * pcm
                                            .get(j.wrapping_sub(341 + mic * 107))
                                            .copied()
                                            .unwrap_or(0.)
                            }
                            _ => x + noise * rng(),
                        };
                        y.clamp(-1., 1.)
                    })
                    .collect()
            })
            .collect();
        let mut errors = [0usize; CASES];
        let mut fused = 0;
        let mut actual: [String; CASES] = Default::default();
        for (k, transcribed) in actual.iter_mut().enumerate() {
            let output = if k == 0 {
                pcm.clone()
            } else if k == 9 {
                pair_baseline(&inputs)
            } else {
                let (y, f) = mix(&inputs, k);
                if k == 7 {
                    fused = f;
                }
                y
            };
            *transcribed = recognize(&model, &output)?;
            errors[k] = distance(&reftext, transcribed);
        }
        let ticks = pcm.len().div_ceil(HOP);
        overall.push(&reftext, &actual, &errors, fused, ticks);
        speakers
            .entry(fields[0].into())
            .or_default()
            .push(&reftext, &actual, &errors, fused, ticks);
        if errors[7].saturating_sub(errors[1]) > worst[0] {
            worst = [errors[7] - errors[1], i + 1];
        }
        println!(
            "{} {} chars={} errors={errors:?} fused={fused}",
            i + 1,
            fields[0],
            reftext.chars().count()
        );
    }
    ensure!(overall.chars != 0, "no reference text");
    paired_intervals(&speakers);
    for (speaker, stats) in speakers {
        stats.report(&speaker);
    }
    overall.report("ALL");
    println!(
        "scene={scene} worst_excess_vs_fixed_one={} case={}",
        worst[0], worst[1]
    );
    let chars = overall.chars;
    let totals = overall.errors;
    println!(
        "SNR {snr} dB | chars {chars} | errors by mask (0=clean,1/2/4=single,3/5/6=pair,7=array,8=selection,9=legacy) {totals:?}"
    );
    println!(
        "CER % {:.2?}",
        totals.map(|e| e as f64 * 100. / chars as f64)
    );
    Ok(())
}
