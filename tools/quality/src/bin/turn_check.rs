//! Offline source-selection proxy with simultaneous close-talk microphones.
//! RTTM labels select the pre-test enrollment and score the output only.
//! The scoring interval is disjoint from enrollment. No Keychain or live I/O.
use anyhow::{Context, Result, ensure};
use micmesh_core::{
    Frame, HOP,
    array::{ArrayMixer, Mix, Settings},
};
use micmesh_engine::verification::{
    DELAY, GRACE, NATURAL_WINDOW, STRICT_MATCH, StrictGate, natural_bias,
};
use micmesh_speaker::{Encoder, Template};
use std::{path::Path, time::Instant};
const START: usize = 3000;
const ENROLL: usize = 600;
type Tracks = Vec<Vec<Frame>>;

fn read(path: &Path) -> Result<(Tracks, Vec<u8>)> {
    let labels = std::fs::read(path.with_extension("labels"))?;
    let mut wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    ensure!(
        (2..=8).contains(&spec.channels)
            && spec.bits_per_sample == 16
            && spec.sample_rate == 16000
            && labels.len() > START
            && labels.len() * HOP == wav.duration() as usize,
        "invalid turn fixture"
    );
    let mut tracks = vec![vec![[0.; HOP]; labels.len()]; spec.channels as usize];
    let mut pcm = wav.samples::<i16>();
    for t in 0..labels.len() {
        for i in 0..HOP {
            for track in &mut tracks {
                track[t][i] = pcm.next().context("short fixture")?? as f32 / 32768.;
            }
        }
    }
    Ok((tracks, labels))
}
fn power(x: &Frame) -> f32 {
    x.iter().map(|v| v * v).sum::<f32>()
}
fn enroll(tracks: &Tracks, labels: &[u8], model: &Encoder) -> Result<(usize, Template)> {
    let owner = (0..tracks.len())
        .max_by_key(|i| {
            labels[..START]
                .iter()
                .filter(|&&mask| mask == 1 << i)
                .count()
        })
        .unwrap();
    let speech: Vec<_> = tracks[owner][..START]
        .iter()
        .zip(labels)
        .filter(|&(_, &mask)| mask == 1 << owner)
        .take(ENROLL)
        .flat_map(|(frame, _)| frame.iter().copied())
        .collect();
    ensure!(
        speech.len() == ENROLL * HOP,
        "insufficient single-talker enrollment"
    );
    Ok((owner, model.enroll(&speech)?))
}

fn process(tracks: &Tracks, model: &Encoder, template: &Template, natural: bool) -> Vec<Mix> {
    let mut array = ArrayMixer::new();
    let mut output = vec![];
    for id in 0..tracks.len() {
        array.configure(id as u64, Settings::default());
    }
    for tick in START..tracks[0].len() {
        for (i, track) in tracks.iter().enumerate() {
            array.submit(i as u64, track[tick]);
        }
        output.extend(array.advance());
        // Idealized synchronous upper bound. Desktop recognition runs
        // asynchronously. It can time out or skip busy inference windows.
        if natural && (tick + 1 - START).is_multiple_of(NATURAL_WINDOW) {
            for (i, track) in tracks.iter().enumerate() {
                let x = track[tick + 1 - NATURAL_WINDOW..=tick].as_flattened();
                let score = model
                    .encode(x)
                    .ok()
                    .and_then(|v| v.similarity(template))
                    .unwrap_or(-1.);
                array.bias(i as u64, natural_bias(score));
            }
        }
    }
    output.extend(array.finish());
    output
}
fn evaluate(path: &Path, model: &Encoder) -> Result<()> {
    let (tracks, labels) = read(path)?;
    let (owner, template) = enroll(&tracks, &labels, model)?;
    let normal = process(&tracks, model, &template, false);
    let natural = process(&tracks, model, &template, true);
    let labels = &labels[START..];
    ensure!(
        normal.len() == labels.len() && natural.len() == labels.len(),
        "inconsistent duration"
    );
    let mut single = 0;
    let mut hit = [0; 3];
    let mut target = [0; 3];
    let mut solo_target = 0;
    let mut other = 0;
    let mut overlap = 0;
    let mut admitted = [[0usize; 3]; 3];
    let mut changes = [0; 3];
    let mut previous = [None; 3];
    let thresholds = [0.48, 0.55, 0.60];
    let mut gates = thresholds.map(|_| StrictGate::new(1));
    for (t, &mask) in labels.iter().enumerate() {
        let loudest = (0..tracks.len())
            .max_by(|&a, &b| power(&tracks[a][START + t]).total_cmp(&power(&tracks[b][START + t])));
        let picks = [
            loudest,
            normal[t].reference.map(|v| v as usize),
            natural[t].reference.map(|v| v as usize),
        ];
        for (i, pick) in picks.into_iter().enumerate() {
            changes[i] += usize::from(previous[i].is_some() && previous[i] != pick);
            previous[i] = pick;
            if mask.count_ones() == 1 {
                hit[i] += usize::from(pick == Some(mask.trailing_zeros() as usize));
                if mask == 1 << owner {
                    target[i] += usize::from(pick == Some(owner));
                }
            }
        }
        if mask.count_ones() == 1 {
            single += 1;
            if mask == 1 << owner {
                solo_target += 1;
            } else {
                other += 1;
            }
        } else if mask.count_ones() > 1 {
            overlap += 1;
        }
        let decisions = gates
            .each_mut()
            .map(|gate| gate.push(normal[t].reference, normal[t].samples));
        let permits = decisions.each_ref().map(|(_, _, permit)| *permit);
        let (_, job, _) = decisions.into_iter().next().unwrap();
        if let Some(request) = job {
            let start = Instant::now();
            let score = model
                .encode(&request.samples)
                .ok()
                .and_then(|v| v.similarity(&template));
            let elapsed = start.elapsed().as_millis();
            if std::env::var_os("MM_TRACE").is_some() {
                let from = request.ticket.first_tick as usize;
                let last = t + 1;
                let interval = &labels[from..last];
                let truth = interval.iter().filter(|&&m| m == 1 << owner).count();
                let alternative = interval
                    .iter()
                    .filter(|&&m| m.count_ones() == 1 && m != 1 << owner)
                    .count();
                let mixed = interval.iter().filter(|&&m| m.count_ones() > 1).count();
                let identity = usize::from(request.ticket.source == owner as u64);
                let contributors = normal[from..last]
                    .iter()
                    .filter(|m| m.contributors > 1)
                    .count();
                let mut halves = [-1.; 2];
                for (j, part) in request
                    .samples
                    .chunks(request.samples.len() / 2)
                    .enumerate()
                {
                    halves[j] = model
                        .encode(part)
                        .ok()
                        .and_then(|v| v.similarity(&template))
                        .unwrap_or(-1.);
                }
                println!(
                    "decision {from}-{last} target={truth} other={alternative} overlap={mixed} same_track={identity} multiple_inputs={contributors} score={:.4} halves={halves:.4?}",
                    score.unwrap_or(-1.)
                );
            }
            for (gate, threshold) in gates.iter_mut().zip(thresholds) {
                if score.is_some_and(|s| s >= threshold) && elapsed <= GRACE as u128 * 10 {
                    gate.approve(request.ticket);
                }
            }
        }
        for (permit, admitted) in permits.into_iter().zip(&mut admitted) {
            if !permit || t < DELAY {
                continue;
            }
            let m = labels[t - DELAY];
            if m.count_ones() == 1 {
                admitted[usize::from(m != 1 << owner)] += 1;
            } else if m.count_ones() > 1 {
                admitted[2] += 1;
            }
        }
    }
    println!("strict thresholds {thresholds:?} (desktop CAM++ threshold {STRICT_MATCH})");
    println!(
        "{} channels={} | single_talker={} selected(loudest,default,natural)={hit:?} changes={changes:?} | target_only={solo_target} selected_target={target:?} other_only={other} overlap={overlap} strict_approved(target,other,overlap)={admitted:?}",
        path.file_stem().unwrap_or_default().to_string_lossy(),
        tracks.len(),
        single
    );
    Ok(())
}
fn main() -> Result<()> {
    let args = std::env::args().collect::<Vec<_>>();
    ensure!(
        args.len() > 2,
        "turn_check SPEAKER_MODEL.onnx target/turns/*.wav"
    );
    let path = Path::new(&args[1]);
    // Encoder::open validates both supported model digests.
    let model = Encoder::open(path)?;
    for p in &args[2..] {
        evaluate(Path::new(p), &model)?;
    }
    Ok(())
}
