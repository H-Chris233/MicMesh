use crate::{HISTORY, RATE};
use rustfft::{Fft, FftPlanner, num_complex::Complex32 as C};
use std::sync::Arc;

// No circular wrap in the searched interval (HISTORY + LIMIT < N).
const N: usize = 2048;
const LIMIT: i32 = 288;

pub(crate) struct Delay {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    a: Vec<C>,
    b: Vec<C>,
    scratch: Vec<C>,
    taper: Vec<f32>,
}

impl Delay {
    pub fn new() -> Self {
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(N);
        let inverse = planner.plan_fft_inverse(N);
        let len = forward
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len());
        Self {
            forward,
            inverse,
            a: vec![C::default(); N],
            b: vec![C::default(); N],
            scratch: vec![C::default(); len],
            taper: (0..HISTORY)
                .map(|i| {
                    let edge = i.min(HISTORY - 1 - i).min(128);
                    (edge as f32 * std::f32::consts::FRAC_PI_2 / 128.)
                        .sin()
                        .powi(2)
                })
                .collect(),
        }
    }

    // A positive peak means B arrived later. Partial PHAT whitening preserves
    // some evidence from strong bins instead of amplifying noise-only bins.
    pub fn estimate(&mut self, a: &[f32], b: &[f32]) -> Option<f32> {
        for (input, spectrum) in [(a, &mut self.a), (b, &mut self.b)] {
            spectrum.fill(C::default());
            for ((z, &x), &w) in spectrum.iter_mut().zip(input).zip(&self.taper) {
                z.re = x * w;
            }
            self.forward
                .process_with_scratch(spectrum, &mut self.scratch);
        }
        for (k, (x, y)) in self.a.iter_mut().zip(&self.b).enumerate() {
            let hz = k.min(N - k) * RATE as usize / N;
            if (180..=6700).contains(&hz) {
                let cross = x.conj() * y;
                *x = cross / (cross.norm() + 1e-7).powf(0.7);
            } else {
                *x = C::default();
            }
        }
        self.inverse
            .process_with_scratch(&mut self.a, &mut self.scratch);
        let corr = |i: i32| self.a[i.rem_euclid(N as i32) as usize].re;
        let search = -LIMIT..=LIMIT;
        let peak = search
            .clone()
            .max_by(|&i, &j| corr(i).total_cmp(&corr(j)))?;
        let mid = corr(peak);
        if mid <= 1e-6 || peak.abs() == LIMIT {
            return None;
        }
        if search
            .filter(|&i| (i - peak).abs() > 3)
            .any(|i| corr(i).abs() > mid * 0.78)
        {
            return None;
        }
        let (left, right) = (corr(peak - 1), corr(peak + 1));
        let curvature = 2. * mid - left - right;
        if curvature <= 1e-6 {
            return None;
        }
        Some(peak as f32 + 0.5 * (right - left) / curvature)
    }
}
