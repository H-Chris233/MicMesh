//! Synchronized mono inputs on one sample clock, one mono output. No device or file I/O.
//! Push one pair per 10 ms tick. Pass None for a missing microphone. Call
//! [Mixer::finish] at EOF to recover the lookahead without a silent tail.
#![forbid(unsafe_code)]

pub mod array;
mod delay;
use delay::Delay;

/// Sample rate for both inputs and output.
pub const RATE: u32 = 16_000;
/// Samples per frame.
pub const HOP: usize = 160;
/// Algorithmic delay in frames, excluding the host's capture buffers.
pub const LOOKAHEAD: usize = 2;
/// Normalized mono samples.
pub type Frame = [f32; HOP];
const FRAMES: usize = 8;
const HISTORY: usize = HOP * FRAMES;
const CURRENT: usize = FRAMES - 1 - LOOKAHEAD;
const START: usize = CURRENT * HOP;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Primary,
    /// Estimated arrival of the auxiliary relative to the primary, in samples.
    Blended {
        lag: f32,
        weight: f32,
    },
    Auxiliary,
    Gap,
}

#[derive(Debug)]
pub struct Output {
    pub samples: Frame,
    pub mode: Mode,
}

struct Track {
    pcm: [f32; HISTORY],
    present: [bool; FRAMES],
}

impl Track {
    fn new() -> Self {
        Self {
            pcm: [0.; HISTORY],
            present: [false; FRAMES],
        }
    }
    fn push(&mut self, frame: Option<&Frame>) {
        self.pcm.copy_within(HOP.., 0);
        self.present.copy_within(1.., 0);
        self.present[FRAMES - 1] = frame.is_some();
        let slice = &mut self.pcm[HISTORY - HOP..];
        match frame {
            None => slice.fill(0.),
            Some(frame) => {
                for (to, &v) in slice.iter_mut().zip(frame) {
                    *to = if v.is_finite() { v.clamp(-1., 1.) } else { 0. };
                }
            }
        }
    }

    fn current(&self) -> Option<Frame> {
        self.present[CURRENT].then(|| self.pcm[START..START + HOP].try_into().unwrap())
    }

    fn aligned(&self, lag: f32) -> Frame {
        // Four-point Lagrange interpolation at a fixed fractional delay.
        let offset = START as f32 + lag;
        let i = offset.floor() as usize;
        let t = offset.fract();
        let k = [
            -t * (t - 1.) * (t - 2.) / 6.,
            (t + 1.) * (t - 1.) * (t - 2.) / 2.,
            -(t + 1.) * t * (t - 2.) / 2.,
            (t + 1.) * t * (t - 1.) / 6.,
        ];
        std::array::from_fn(|j| {
            let x = &self.pcm[i + j - 1..i + j + 3];
            k[0] * x[0] + k[1] * x[1] + k[2] * x[2] + k[3] * x[3]
        })
    }
}

/// The primary fixes the time axis. The auxiliary contributes only while
/// successive lag estimates agree and the current waveforms corroborate them.
pub struct Mixer {
    a: Track,
    b: Track,
    delay: Delay,
    last_candidate: Option<f32>,
    lag: f32,
    weight: f32,
    buffered: usize,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            a: Track::new(),
            b: Track::new(),
            delay: Delay::new(),
            last_candidate: None,
            lag: 0.,
            weight: 0.,
            buffered: 0,
        }
    }
}

impl Mixer {
    /// All FFT plans and work buffers are prepared by the constructor.
    pub fn new() -> Self {
        Self::default()
    }

    /// The first two ticks fill the lookahead. Every following tick produces
    /// exactly one frame, including when one or both inputs are missing.
    pub fn push(&mut self, primary: Option<&Frame>, auxiliary: Option<&Frame>) -> Option<Output> {
        self.a.push(primary);
        self.b.push(auxiliary);
        if self.buffered < LOOKAHEAD {
            self.buffered += 1;
            return None;
        }
        let a = self.a.current();
        let b = self.b.current();
        match (a, b) {
            (Some(a), Some(_)) => Some(self.render(a)),
            _ => {
                self.last_candidate = None;
                self.weight = 0.;
                let mode = match (a, b) {
                    (Some(_), _) => Mode::Primary,
                    (_, Some(_)) => Mode::Auxiliary,
                    _ => Mode::Gap,
                };
                Some(Output {
                    samples: a.or(b).unwrap_or([0.; HOP]),
                    mode,
                })
            }
        }
    }

    /// Drain only ticks supplied by the caller, including sub-lookahead sessions.
    pub fn finish(mut self) -> impl Iterator<Item = Output> {
        (0..LOOKAHEAD).filter_map(move |_| self.push(None, None))
    }

    fn render(&mut self, a: Frame) -> Output {
        let ready = self.b.present[CURRENT - LOOKAHEAD..].iter().all(|&v| v)
            && self.a.present[CURRENT - LOOKAHEAD..].iter().all(|&v| v);
        let candidate = if ready && power(&a) > 1e-7 {
            self.delay.estimate(&self.a.pcm, &self.b.pcm)
        } else {
            None
        };
        let stable = candidate
            .zip(self.last_candidate)
            .filter(|(x, y)| (x - y).abs() < 0.8)
            .map(|(x, y)| (x + y) * 0.5);
        self.last_candidate = candidate;
        let mut target = 0.;
        if let Some(lag) = stable
            && (self.weight == 0. || (lag - self.lag).abs() < 1.)
        {
            self.lag = lag;
            target = contribution(&a, &self.b.aligned(lag));
        }
        let old = self.weight;
        self.weight = if target == 0. {
            0.
        } else {
            old + 0.35 * (target - old)
        };
        if !ready || (old == 0. && self.weight == 0.) {
            return Output {
                samples: a,
                mode: Mode::Primary,
            };
        }
        let aligned = self.b.aligned(self.lag);
        let samples = std::array::from_fn(|i| {
            let w = old + (self.weight - old) * (i + 1) as f32 / HOP as f32;
            (a[i] + w * (aligned[i] - a[i])).clamp(-1., 1.)
        });
        Output {
            samples,
            mode: Mode::Blended {
                lag: self.lag,
                weight: self.weight,
            },
        }
    }
}

fn power(a: &Frame) -> f32 {
    a.iter().map(|x| x * x).sum::<f32>() / HOP as f32
}

// For signals with a common target at equal gain and independent additive
// noise, covariance estimates target power. The remaining variance gives
// inverse-noise weights. Reject obvious violations of that model.
fn contribution(a: &Frame, b: &Frame) -> f32 {
    let (pa, pb) = (power(a), power(b));
    if pa < 1e-7 || !(0.5 * pa..=2. * pa).contains(&pb) {
        return 0.;
    }
    let cross = a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>() / HOP as f32;
    let rho = cross / (pa * pb).sqrt();
    if !(0.55..0.998).contains(&rho) || cross >= pa.min(pb) {
        return 0.;
    }
    let weight = (pa - cross) / (pa + pb - 2. * cross);
    if weight < 0.15 { 0. } else { weight.min(0.5) }
}
