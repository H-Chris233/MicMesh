use micmesh_core::{Frame, HOP, Mixer, Mode, Output};

struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        self.0 as i32 as f32 / 2147483648.
    }
}

fn render(a: &[f32], b: &[f32]) -> Vec<Output> {
    let mut mixer = Mixer::new();
    let mut out = Vec::new();
    for (x, y) in a.as_chunks::<HOP>().0.iter().zip(b.as_chunks::<HOP>().0) {
        out.extend(mixer.push(Some(x), Some(y)));
    }
    out.extend(mixer.finish());
    out
}

#[test]
fn offset_sign_and_snr_gain() {
    let mut rng = Noise(321);
    let source: Vec<_> = (0..HOP * 84).map(|_| rng.next() * 0.4).collect();
    let n = 80 * HOP;
    for lag in [-264, -21, 0, 53, 280] {
        let offset = (320 - lag) as usize;
        let clean = &source[320..320 + n];
        let a: Vec<_> = clean.iter().map(|v| v + rng.next() * 0.2).collect();
        let b: Vec<_> = source[offset..offset + n]
            .iter()
            .map(|v| v + rng.next() * 0.2)
            .collect();
        let out = render(&a, &b);
        assert_eq!(out.len(), 80);
        let locked = out
            .iter()
            .filter(|o| matches!(o.mode, Mode::Blended{lag:d,..} if (d-lag as f32).abs()<0.25))
            .count();
        assert!(locked > 64, "lag {lag}, locked {locked}");
        let error = |s: &[f32]| {
            s.iter()
                .zip(clean)
                .map(|(x, y)| (x - y).powi(2))
                .sum::<f32>()
        };
        let mixed: Vec<_> = out.iter().flat_map(|o| o.samples).collect();
        assert!(error(&mixed) < error(&a) * 0.75);
    }
}

#[test]
fn no_false_mix() {
    let mut rng = Noise(663);
    let a: Vec<_> = (0..HOP * 32).map(|_| rng.next() * 0.4).collect();
    for b in [
        vec![0.; a.len()],
        a.clone(),
        a.iter().map(|x| -x).collect(),
        a.iter().map(|_| rng.next() * 0.4).collect(),
        a.iter().map(|x| x + 0.6 * rng.next()).collect(),
    ] {
        let out = render(&a, &b);
        assert!(out.iter().all(|o| o.mode == Mode::Primary));
        assert!(out.iter().flat_map(|o| o.samples).eq(a.iter().copied()));
    }
}

#[test]
fn never_replays_a_missing_tick() {
    let mut mixer = Mixer::new();
    let a = [0.25; HOP];
    let b = [-0.5; HOP];
    let output: Vec<_> = [
        mixer.push(Some(&a), None),
        mixer.push(None, Some(&b)),
        mixer.push(None, None),
        mixer.push(Some(&a), None),
    ]
    .into_iter()
    .flatten()
    .chain(mixer.finish())
    .collect();
    assert_eq!(
        output.iter().map(|o| o.mode).collect::<Vec<_>>(),
        [Mode::Primary, Mode::Auxiliary, Mode::Gap, Mode::Primary]
    );
    assert_eq!(
        output.iter().map(|o| o.samples).collect::<Vec<_>>(),
        [a, b, [0.; HOP], a]
    );
}

#[test]
fn short_sessions_and_malformed_samples() {
    for n in 0..=2 {
        let mut mixer = Mixer::new();
        let mut frame: Frame = [3.; HOP];
        frame[0] = f32::NAN;
        frame[1] = f32::INFINITY;
        for _ in 0..n {
            assert!(mixer.push(Some(&frame), None).is_none());
        }
        let out: Vec<_> = mixer.finish().collect();
        assert_eq!(out.len(), n);
        for o in out {
            assert_eq!(o.samples[..3], [0., 0., 1.]);
        }
    }
}
