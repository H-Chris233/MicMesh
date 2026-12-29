use micmesh_core::{
    Frame, HOP,
    array::{ArrayMixer, Role, Settings},
};

fn noise(i: i64, seed: u32) -> f32 {
    let mut n = (i as u32).wrapping_mul(0x9e3779b9).wrapping_add(seed);
    n = (n ^ (n >> 16)).wrapping_mul(0x85ebca6b);
    (n ^ (n >> 13)) as i32 as f32 / 2147483648.
}

fn synth(i: usize, delay: i64, seed: u32) -> Frame {
    std::array::from_fn(|j| {
        let t = (i * HOP + j) as i64;
        0.42 * noise(t - delay, 123) + 0.21 * noise(t, seed)
    })
}
const SOURCES: [(u64, i64, u32); 3] = [(10, 0, 188112), (20, 17, 981220), (30, -24, 800301)];

fn simulate(devices: &[(u64, i64, u32)]) -> (Vec<f32>, f32) {
    let mut engine = ArrayMixer::new();
    for &(id, _, _) in devices {
        engine.configure(
            id,
            Settings {
                prefer: id == 10,
                ..Default::default()
            },
        );
    }
    let mut frames = Vec::new();
    for i in 0..120 {
        for &(id, delay, seed) in devices {
            engine.submit(id, synth(i, delay, seed));
        }
        frames.extend(engine.advance());
        if i == 55 {
            let sum = engine.meters().map(|m| m.weight).sum::<f32>();
            assert!((sum - 1.).abs() < 1e-5);
        }
    }
    frames.extend(engine.finish());
    assert_eq!(frames.len(), 120);
    let simultaneous = frames
        .iter()
        .filter(|o| o.contributors == devices.len())
        .count();
    assert!(
        simultaneous >= 108,
        "only {simultaneous} fully fused frames"
    );
    let mut err = 0.;
    let mut clean = 0.;
    let mut result = vec![];
    for (k, out) in frames.into_iter().enumerate() {
        let lag = devices
            .iter()
            .find(|d| Some(d.0) == out.reference)
            .unwrap()
            .1;
        for (j, x) in out.samples.into_iter().enumerate() {
            let signal = 0.42 * noise((k * HOP + j) as i64 - lag, 123);
            err += (x - signal).powi(2);
            clean += signal.powi(2);
            result.push(x);
        }
    }
    (result, 10. * (clean / err).log10())
}

#[test]
fn third_independent_input_beats_the_best_pair() {
    let mut best = 0f32;
    for k in 0..3 {
        let mut pair = SOURCES.to_vec();
        pair.remove(k);
        best = best.max(simulate(&pair).1);
    }
    let (x, three) = simulate(&SOURCES);
    eprintln!("full-window SNR | best pair {best:.3} dB | three {three:.3} dB");
    assert!(three > best + 0.45);
    let mut reversed = SOURCES;
    reversed.reverse();
    assert_eq!(x, simulate(&reversed).0);
}

#[test]
fn copies_and_inverted_channels_have_no_vote() {
    let mut engine = ArrayMixer::new();
    for id in 1..=4 {
        engine.configure(id, Settings::default());
    }
    for i in 0..16 {
        let x = synth(i, 0, 188112);
        for id in 1..=3 {
            engine.submit(id, x);
        }
        engine.submit(4, x.map(|s| -s));
        if let Some(o) = engine.advance() {
            assert_eq!(o.contributors, 1);
            assert_eq!(o.reference, Some(1));
        }
    }
    assert_eq!(
        engine
            .meters()
            .filter(|m| m.role == Role::Duplicate)
            .count(),
        2
    );
}

#[test]
fn locked_room_does_not_borrow_and_removal_is_immediate() {
    let mut engine = ArrayMixer::new();
    for id in [1, 2] {
        engine.configure(
            id,
            Settings {
                area: id as u32,
                ..Default::default()
            },
        );
    }
    engine.lock_area(Some(1));
    for i in 0..12 {
        if i == 6 {
            engine.remove(1);
        }
        engine.submit(1, [0.1; HOP]);
        engine.submit(2, [0.6; HOP]);
        if let Some(o) = engine.advance() {
            assert_eq!(o.samples, [if i >= 6 { 0. } else { 0.1 }; HOP]);
        }
    }
    engine.lock_area(None);
    assert_eq!(engine.advance().unwrap().reference, Some(2));
}

#[test]
fn walking_between_areas_moves_the_reference() {
    let mut m = ArrayMixer::new();
    for id in [1, 2] {
        m.configure(
            id,
            Settings {
                area: id as u32,
                ..Default::default()
            },
        );
    }
    for t in 0..80 {
        let x = synth(t, 0, 183);
        m.submit(1, if t < 32 { x } else { [0.; HOP] });
        m.submit(2, if t >= 32 { x } else { [0.; HOP] });
        if let Some(o) = m.advance() {
            assert_eq!(o.reference, Some(if t < 34 { 1 } else { 2 }), "{t}");
        }
    }
}

#[test]
fn unrelated_talkers_cannot_bridge_through_a_doorway_mic() {
    for wall in [false, true] {
        let mut mixer = ArrayMixer::new();
        for id in 1..=3 {
            mixer.configure(
                id,
                Settings {
                    area: if wall && id != 1 { id as u32 } else { 0 },
                    prefer: id == 1,
                    ..Default::default()
                },
            );
        }
        for k in 0..150 {
            let a: Frame = std::array::from_fn(|j| 0.32 * noise((k * HOP + j) as i64, 10919));
            let b: Frame = std::array::from_fn(|j| 0.32 * noise((k * HOP + j) as i64, 222003));
            mixer.submit(1, std::array::from_fn(|j| a[j] + b[j]));
            mixer.submit(2, a);
            mixer.submit(3, b);
            if let Some(m) = mixer.advance() {
                assert!(
                    m.contributors < 3,
                    "different talkers were linked via their mixture"
                );
            }
        }
    }
}

#[test]
fn a_loud_overloaded_input_loses_to_a_clean_pair() {
    let mut mixer = ArrayMixer::new();
    for id in 1..=3 {
        mixer.configure(id, Settings::default());
    }
    let mut bad = 0;
    let mut both = 0;
    for k in 0..100 {
        let a = synth(k, 0, 55);
        let b = synth(k, 4, 902100);
        let c = synth(k, 9, 821001).map(|x| (x * 8.).clamp(-1., 1.));
        mixer.submit(1, a);
        mixer.submit(2, b);
        mixer.submit(3, c);
        if let Some(o) = mixer.advance() {
            bad += usize::from(o.reference == Some(3));
            both += usize::from(o.contributors == 2);
        }
    }
    assert_eq!(bad, 0);
    assert!(both > 88);
}

#[test]
fn one_fft_result_is_not_two_independent_observations() {
    let mut mixer = ArrayMixer::new();
    for id in 1..=2 {
        mixer.configure(id, Settings::default());
    }
    let mut first = None;
    for k in 0..15 {
        mixer.submit(1, synth(k, 0, 14931));
        mixer.submit(2, synth(k, 12, 852012));
        if let Some(m) = mixer.advance()
            && m.contributors == 2
        {
            first.get_or_insert(k);
        }
    }
    assert!((5..9).contains(&first.unwrap()));
}

#[test]
fn single_input_fallback_keeps_the_clock_and_recovers_fusion() {
    let mut mixer = ArrayMixer::new();
    for id in 1..=3 {
        mixer.configure(id, Settings::default());
    }
    let mut outputs = 0;
    for t in 0..70 {
        if t == 20 || t == 40 {
            mixer.set_fusion(t == 40);
        }
        for id in 1..=3 {
            mixer.submit(id, synth(t, (id as i64 - 1) * 8, id as u32 * 721121));
        }
        if let Some(out) = mixer.advance() {
            if (20..40).contains(&t) {
                assert_eq!(out.contributors, 1);
                let id = out.reference.unwrap();
                assert_eq!(
                    out.samples,
                    synth(t - 2, (id as i64 - 1) * 8, id as u32 * 721121)
                );
            } else if t > 48 {
                assert_eq!(out.contributors, 3);
            }
            outputs += 1;
        }
    }
    assert_eq!(outputs + mixer.finish().count(), 70);
}
#[test]
fn a_short_impulse_elsewhere_does_not_steal_a_pause() {
    let mut mixer = ArrayMixer::new();
    mixer.configure(
        1,
        Settings {
            area: 1,
            ..Default::default()
        },
    );
    mixer.configure(
        2,
        Settings {
            area: 2,
            ..Default::default()
        },
    );
    for t in 0..45 {
        mixer.submit(1, if t < 20 { synth(t, 0, 77) } else { [0.; HOP] });
        mixer.submit(
            2,
            if matches!(t, 23 | 24 | 32..=44) {
                synth(t, 5, 123)
            } else {
                [0.; HOP]
            },
        );
        if let Some(m) = mixer.advance() {
            assert_eq!(m.reference, Some(if t < 34 { 1 } else { 2 }), "time {t}");
        }
    }
}
