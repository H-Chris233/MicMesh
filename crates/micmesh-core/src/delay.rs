use crate::{HISTORY, RATE};
use rustfft::{Fft, FftPlanner, num_complex::Complex32 as C};
use std::sync::Arc;

// No circular wrap in the searched interval (HISTORY + LIMIT < N).
pub(crate) const N: usize = 2048;
pub(crate) const LIMIT: i32 = 288;

pub(crate) struct Delay {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    work: Vec<C>,
    left: Vec<C>,
    right: Vec<C>,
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
            work: vec![C::default(); N],
            left: vec![C::default(); N],
            right: vec![C::default(); N],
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
        for (input, spectrum) in [(a, &mut self.left), (b, &mut self.right)] {
            transform(
                &self.forward,
                &self.taper,
                &mut self.scratch,
                input,
                spectrum,
            );
        }
        correlation(
            &self.inverse,
            &mut self.scratch,
            &mut self.work,
            &self.left,
            &self.right,
        )
    }

    pub(crate) fn transform(&mut self, input: &[f32], output: &mut [C]) {
        transform(&self.forward, &self.taper, &mut self.scratch, input, output)
    }

    pub(crate) fn compare(&mut self, a: &[C], b: &[C]) -> Option<f32> {
        correlation(&self.inverse, &mut self.scratch, &mut self.work, a, b)
    }
}

fn transform(
    plan: &Arc<dyn Fft<f32>>,
    taper: &[f32],
    scratch: &mut [C],
    input: &[f32],
    output: &mut [C],
) {
    output.fill(C::default());
    for ((z, &x), &w) in output.iter_mut().zip(input).zip(taper) {
        z.re = x * w;
    }
    plan.process_with_scratch(output, scratch);
}

fn correlation(
    plan: &Arc<dyn Fft<f32>>,
    scratch: &mut [C],
    work: &mut [C],
    a: &[C],
    b: &[C],
) -> Option<f32> {
    for (k, (out, (x, y))) in work.iter_mut().zip(a.iter().zip(b)).enumerate() {
        let hz = k.min(N - k) * RATE as usize / N;
        *out = if (180..=6700).contains(&hz) {
            let cross = x.conj() * y;
            cross / (cross.norm() + 1e-7).powf(0.7)
        } else {
            C::default()
        };
    }
    plan.process_with_scratch(work, scratch);
    let corr = |i: i32| work[i.rem_euclid(N as i32) as usize].re;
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
