//! Dynamic microphone array. Mutate topology between ticks. Stable IDs and a
//! common sample clock make input order independent of the arrival order.
use crate::{
    CURRENT, Frame, HOP, LOOKAHEAD, START, Track,
    delay::{Delay, LIMIT, N},
    power,
};
use rustfft::num_complex::Complex32;

pub type Id = u64;
/// A user-assigned area. Zero means automatic acoustic grouping.
pub type Area = u32;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Settings {
    pub gain_db: f32,
    pub prefer: bool,
    pub area: Area,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Role {
    #[default]
    Missing,
    Idle,
    Unstable,
    Duplicate,
    Incompatible,
    Reference,
    Fused,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Meter {
    pub id: Id,
    pub dbfs: f32,
    pub lag: Option<f32>,
    pub weight: f32,
    pub role: Role,
    /// ID of the lead input for this acoustic group, when known.
    pub group: Option<Id>,
}

#[derive(Clone, Debug)]
pub struct Mix {
    pub samples: Frame,
    pub reference: Option<Id>,
    pub contributors: usize,
}

struct Channel {
    track: Track,
    spectrum: Vec<Complex32>,
    aligned: Frame,
    config: Settings,
    gain: f32,
    meter: Meter,
    quality: f32,
    signal: f32,
    floor: f32,
    // Never count reusing a previous FFT result as a second observation.
    last_lag: Option<f32>,
    locked_for: u8,
    envelope: f32,
    overloaded: u8,
    lag: f32,
    calibrated: f32,
    target: f32,
    bias: f32,
}

impl Channel {
    fn new(id: Id, config: Settings) -> Self {
        Self {
            track: Track::new(),
            spectrum: vec![Complex32::default(); N],
            aligned: [0.; HOP],
            config,
            gain: linear(config.gain_db),
            meter: Meter {
                id,
                dbfs: -120.,
                ..Default::default()
            },
            quality: 0.,
            signal: 0.,
            floor: 1e-6,
            last_lag: None,
            locked_for: 0,
            envelope: 0.,
            overloaded: 0,
            lag: 0.,
            calibrated: 1.,
            target: 0.,
            bias: 0.,
        }
    }

    fn analyze(&mut self) {
        let m = &mut self.meter;
        self.target = 0.;
        m.lag = None;
        m.group = None;
        let Some(frame) = self.track.current() else {
            m.role = Role::Missing;
            m.dbfs = -120.;
            self.quality = 0.;
            self.signal = 0.;
            self.last_lag = None;
            self.locked_for = 0;
            self.envelope = 0.;
            self.aligned.fill(0.);
            return;
        };
        self.aligned = frame;
        let p = power(&frame);
        self.signal = p;
        self.envelope = p.max(self.envelope * 0.993);
        self.locked_for = self.locked_for.saturating_sub(1);
        m.dbfs = 10. * (p * self.gain * self.gain).max(1e-12).log10();
        let clipped = frame.iter().filter(|x| x.abs() >= 0.999).count();
        self.overloaded = if clipped > 3 {
            60
        } else {
            self.overloaded.saturating_sub(1)
        };
        let movement = frame.windows(2).map(|w| (w[0] - w[1]).powi(2)).sum::<f32>() / HOP as f32;
        // A slow rising floor and a fast drop track pauses. Give broad,
        // unclipped, sustained sound preference over DC and loud hum.
        self.floor += if p < self.floor {
            0.12 * (p - self.floor)
        } else {
            0.002 * (p - self.floor)
        };
        let band = (movement / (p + 1e-10) * 8.).min(1.);
        let clean = if clipped > 3 { 0.01 } else { 1. };
        let instant = (p - self.floor * 0.6).max(0.).sqrt() * band * clean;
        self.quality = 0.78 * self.quality + 0.22 * instant;
        m.role = Role::Idle;
    }

    fn score(&self) -> f32 {
        let usable = if self.overloaded != 0 { 0.001 } else { 1. };
        (self.quality + 0.005 * self.signal.sqrt())
            * usable
            * (1. + self.bias * 1.5)
            * if self.config.prefer { 1.65 } else { 1. }
    }
    fn valid_window(&self) -> bool {
        self.track.present[CURRENT - LOOKAHEAD..].iter().all(|x| *x)
    }
}

fn linear(db: f32) -> f32 {
    if db.is_finite() {
        10f32.powf(db.clamp(-60., 18.) / 20.)
    } else {
        1.
    }
}
fn dot(x: &Frame, y: &Frame) -> f32 {
    x.iter().zip(y).map(|(x, y)| x * y).sum::<f32>() / HOP as f32
}

fn same_source(a: &Channel, lag_a: f32, b: &Channel, lag_b: f32) -> bool {
    const LEN: usize = 3 * HOP;
    let span = |lag: f32| {
        let index = (START as i32 - 2 * HOP as i32 + lag.round() as i32) as usize;
        index..index + LEN
    };
    let mut xy = 0.;
    let mut xx = 0.;
    let mut yy = 0.;
    for (&x, &y) in a.track.pcm[span(lag_a)]
        .iter()
        .zip(&b.track.pcm[span(lag_b)])
    {
        xy += x * y;
        xx += x * x;
        yy += y * y;
    }
    xy > 0.20 * (xx * yy).sqrt()
}

pub struct ArrayMixer {
    channels: Vec<Channel>,
    delay: Delay,
    input: Vec<Option<Frame>>,
    reference: Option<Id>,
    challenge: Option<(Id, u32)>,
    tick: u64,
    queued: usize,
    area: Option<Area>,
    fusion: bool,
    active: Vec<usize>,
    covariance: Vec<f32>,
    gradient: Vec<f32>,
    solution: Vec<f32>,
}

impl Default for ArrayMixer {
    fn default() -> Self {
        Self::new()
    }
}

impl ArrayMixer {
    pub fn new() -> Self {
        Self {
            channels: vec![],
            delay: Delay::new(),
            input: vec![],
            reference: None,
            challenge: None,
            tick: 0,
            queued: 0,
            area: None,
            fusion: true,
            active: vec![],
            covariance: vec![],
            gradient: vec![],
            solution: vec![],
        }
    }

    /// Discard the entire pending output timeline and all input history.
    pub fn clear(&mut self) {
        self.invalidate_reference();
        self.queued = 0;
        self.tick = 0;
        for c in &mut self.channels {
            *c = Channel::new(c.meter.id, c.config);
        }
        self.input.fill(None);
    }
    /// Register or reconfigure a device. Reopening a stream must call reset.
    pub fn configure(&mut self, id: Id, config: Settings) {
        match self.index(id) {
            Ok(i) => {
                if self.channels[i].config.area != config.area {
                    self.reset(id);
                }
                self.channels[i].config = config;
                self.channels[i].gain = linear(config.gain_db);
            }
            Err(i) => {
                self.channels.insert(i, Channel::new(id, config));
                self.input.insert(i, None);
                self.resize();
            }
        }
    }
    fn resize(&mut self) {
        let n = self.channels.len();
        self.active = Vec::with_capacity(n);
        self.covariance = vec![0.; n * n];
        self.gradient = vec![0.; n];
        self.solution = vec![0.; n];
    }
    fn index(&self, id: Id) -> Result<usize, usize> {
        self.channels.binary_search_by_key(&id, |c| c.meter.id)
    }
    pub fn remove(&mut self, id: Id) {
        if let Ok(i) = self.index(id) {
            self.channels.remove(i);
            self.input.remove(i);
            self.resize();
            if self.reference == Some(id) {
                self.invalidate_reference();
            }
        }
    }
    pub fn reset(&mut self, id: Id) {
        if let Ok(i) = self.index(id) {
            self.input[i] = None;
            self.channels[i] = Channel::new(id, self.channels[i].config);
            if self.reference == Some(id) {
                self.invalidate_reference();
            }
        }
    }
    fn invalidate_reference(&mut self) {
        self.reference = None;
        self.challenge = None;
        for c in &mut self.channels {
            c.last_lag = None;
            c.locked_for = 0;
            c.meter.weight = 0.;
            c.target = 0.;
            c.calibrated = 1.;
        }
    }

    /// A locked area never borrows audio from another one.
    pub fn lock_area(&mut self, area: Option<Area>) {
        if self.area != area {
            self.area = area;
            self.invalidate_reference();
        }
    }
    /// Select a single input with the same tracking and room policy. This
    /// leaves the sample clock intact and discards all previous joint weights.
    pub fn set_fusion(&mut self, enabled: bool) {
        if self.fusion != enabled {
            self.fusion = enabled;
            self.invalidate_reference();
        }
    }
    pub fn bias(&mut self, id: Id, confidence: f32) {
        if let Ok(i) = self.index(id) {
            self.channels[i].bias = if confidence.is_finite() {
                confidence.clamp(0., 1.)
            } else {
                0.
            };
        }
    }
    pub fn meters(&self) -> impl Iterator<Item = Meter> + '_ {
        self.channels.iter().map(|c| c.meter)
    }
    /// Supply a frame for the next tick. Omitted devices receive a gap.
    pub fn submit(&mut self, id: Id, frame: Frame) {
        if let Ok(i) = self.index(id) {
            self.input[i] = Some(frame);
        }
    }
    pub fn advance(&mut self) -> Option<Mix> {
        for (c, input) in self.channels.iter_mut().zip(&mut self.input) {
            c.track.push(input.take().as_ref());
        }
        self.tick += 1;
        if self.queued < LOOKAHEAD {
            self.queued += 1;
            return None;
        }
        for c in &mut self.channels {
            c.analyze();
        }
        Some(self.render())
    }
    pub fn finish(mut self) -> impl Iterator<Item = Mix> {
        (0..LOOKAHEAD).filter_map(move |_| self.advance())
    }

    fn choose(&mut self) -> Option<usize> {
        let eligible = |c: &Channel| {
            c.meter.role != Role::Missing && self.area.is_none_or(|a| a == c.config.area)
        };
        let best = self
            .channels
            .iter()
            .enumerate()
            .filter(|(_, c)| eligible(c))
            .max_by(|(i, x), (j, y)| {
                (x.signal >= 1e-7)
                    .cmp(&(y.signal >= 1e-7))
                    .then_with(|| x.score().total_cmp(&y.score()))
                    .then_with(|| j.cmp(i))
            })?
            .0;
        let Some(old) = self
            .reference
            .and_then(|id| self.index(id).ok())
            .filter(|i| eligible(&self.channels[*i]))
        else {
            return Some(best);
        };
        let a = &self.channels[old];
        let b = &self.channels[best];
        // Inside one confirmed acoustic group the weights can adapt without
        // moving the output's time origin. Explicit preferences and speaker
        // evidence still use the ordinary handoff threshold.
        let same_group = b.locked_for > 0
            && b.meter.weight > 0.
            && a.overloaded == 0
            && !(b.config.prefer && !a.config.prefer)
            && b.bias <= a.bias + 0.1;
        let margin = if same_group { 2.8 } else { 1.45 };
        let transient = a.signal < 1e-7
            && b.track.present[CURRENT + 1..].iter().all(|&v| v)
            && b.track.pcm[START + HOP..]
                .as_chunks::<HOP>()
                .0
                .iter()
                .any(|f| f.iter().map(|v| v * v).sum::<f32>() / (HOP as f32) < 1e-7);
        if old == best
            || transient
            || b.signal < 1e-7
            || (a.signal >= 1e-7 && b.score() <= a.score() * margin)
        {
            self.challenge = None;
            return Some(old);
        }
        let next = b.meter.id;
        let n = self
            .challenge
            .filter(|(id, _)| *id == next)
            .map_or(1, |(_, n)| n + 1);
        self.challenge = Some((next, n));
        Some(
            if a.signal < 1e-7 || (a.overloaded > 0 && b.overloaded == 0) || n >= 10 {
                best
            } else {
                old
            },
        )
    }

    fn render(&mut self) -> Mix {
        let Some(anchor) = self.choose() else {
            self.invalidate_reference();
            return Mix {
                samples: [0.; HOP],
                reference: None,
                contributors: 0,
            };
        };
        let id = self.channels[anchor].meter.id;
        if self.reference != Some(id) {
            self.invalidate_reference();
            self.reference = Some(id);
        }
        self.active.clear();
        self.active.push(anchor);
        let a = &mut self.channels[anchor];
        a.meter.role = Role::Reference;
        a.meter.lag = Some(0.);
        a.meter.group = Some(id);
        a.calibrated = 1.;
        a.lag = 0.;
        a.target = 1.;
        let can_compare = a.signal > 1e-7 && a.valid_window();
        if self.fusion && can_compare && self.channels.len() > 1 {
            self.group(anchor);
            if self.active.len() > 1 {
                self.solve();
            }
        }
        self.combine(anchor)
    }

    fn group(&mut self, anchor: usize) {
        let id = self.channels[anchor].meter.id;
        let refresh = self.tick.is_multiple_of(2) || self.channels[anchor].last_lag.is_none();
        self.channels[anchor].last_lag = Some(0.);
        if refresh {
            for c in &mut self.channels {
                if c.valid_window() && c.signal > 1e-7 {
                    self.delay.transform(&c.track.pcm, &mut c.spectrum);
                }
            }
        }
        let origin = &self.channels[anchor];
        let ref_samples = origin.aligned;
        let ref_power = origin.signal;
        let area = origin.config.area;
        let ref_envelope = origin.envelope;
        let mut assigned = (area != 0).then_some(area);
        for i in 0..self.channels.len() {
            if i == anchor {
                continue;
            }
            let c = &self.channels[i];
            if !c.valid_window()
                || c.signal < 1e-7
                || c.overloaded != 0
                || self.area.is_some_and(|a| a != c.config.area)
                || c.config.area != 0 && assigned.is_some_and(|tag| c.config.area != tag)
            {
                self.channels[i].last_lag = None;
                self.channels[i].locked_for = 0;
                continue;
            }
            let fresh = if refresh {
                let observation = self
                    .delay
                    .compare(&self.channels[anchor].spectrum, &c.spectrum);
                let old = c.last_lag;
                self.channels[i].last_lag = observation;
                observation
                    .zip(old)
                    .filter(|(a, b)| (a - b).abs() < 0.85)
                    .map(|(a, b)| (a + b) * 0.5)
            } else {
                None
            };
            let c = &self.channels[i];
            let tracking = c.locked_for > 0;
            let lag = match (fresh, tracking) {
                (Some(v), true) if (v - c.lag).abs() < 1. => 0.74 * c.lag + 0.26 * v,
                (Some(v), _) => v,
                (None, true) => c.lag,
                (None, false) => {
                    self.channels[i].meter.role = Role::Unstable;
                    continue;
                }
            };
            let samples = c.track.aligned(lag);
            let p = power(&samples);
            let corr = dot(&samples, &ref_samples) / (ref_power * p + 1e-20).sqrt();
            // Once a shared direction is established, keep averaging the
            // independent noise between syllables. Dropping all peers on
            // every fricative would pump the noise floor up and down.
            // A new loud uncorrelated source revokes this immediately.
            let quiet = ref_power < 0.22 * ref_envelope && p < 0.22 * c.envelope;
            let previously_aligned = tracking && (lag - c.lag).abs() < 1.;
            let credible = fresh.is_some() && corr >= 0.35;
            if !(credible || previously_aligned && (corr >= 0.22 || quiet && corr > -0.25))
                || !(0.24..4.0).contains(&(p / ref_power))
                || samples.iter().filter(|x| x.abs() >= 0.999).count() > 3
            {
                self.channels[i].meter.role = Role::Incompatible;
                if !quiet && corr < 0.10 {
                    self.channels[i].locked_for = 0;
                }
                continue;
            }
            if self.active.iter().any(|&j| {
                let peer = &self.channels[j].aligned;
                dot(peer, &samples) > 0.9985 * (power(peer) * p).sqrt()
            }) {
                self.channels[i].meter.role = Role::Duplicate;
                self.channels[i].locked_for = 0;
                continue;
            }
            // A doorway mic can contain A+B even though A and B share
            // nothing. Require direct agreement with every active peer
            // across three hops before trusting this transitive link.
            if self.active[1..].iter().any(|&j| {
                let peer = &self.channels[j];
                let stable_quiet = previously_aligned && quiet && peer.locked_for > 0;
                !stable_quiet && !same_source(c, lag, peer, peer.lag)
            }) {
                self.channels[i].meter.role = Role::Incompatible;
                continue;
            }
            // Confirm a rotating non-reference edge. If two devices are
            // farther apart than the search budget, never extrapolate a lag.
            if refresh && self.active.len() > 1 {
                let j = self.active[1 + (self.tick as usize / 2) % (self.active.len() - 1)];
                let other = &self.channels[j];
                let delta = lag - other.lag;
                if delta.abs() < LIMIT as f32
                    && self
                        .delay
                        .compare(&other.spectrum, &self.channels[i].spectrum)
                        .is_some_and(|v| (v - delta).abs() > 1.5)
                {
                    self.channels[i].last_lag = None;
                    self.channels[i].locked_for = 0;
                    self.channels[i].meter.role = Role::Incompatible;
                    continue;
                }
            }
            let c = &mut self.channels[i];
            c.lag = lag;
            c.aligned = samples;
            if credible {
                c.locked_for = 60;
                if corr > 0.55 {
                    c.calibrated =
                        0.93 * c.calibrated + 0.07 * (ref_power / p).sqrt().clamp(0.5, 2.);
                }
            }
            if c.config.area != 0 {
                assigned = Some(c.config.area);
            }
            c.meter.lag = Some(lag);
            c.meter.group = Some(id);
            c.meter.role = Role::Fused;
            self.active.push(i);
        }
    }

    // Minimum variance under non-negative unity-sum weights. With calibrated
    // channel gains the common speech term is constant on the simplex.
    // Diagonal loading limits sensitivity to short windows and nearly
    // identical channels. Frank-Wolfe keeps every iterate feasible.
    fn solve(&mut self) {
        let n = self.active.len();
        let mut scale = 0f32;
        for i in 0..n {
            let a = &self.channels[self.active[i]];
            for j in 0..=i {
                let b = &self.channels[self.active[j]];
                let v = dot(&a.aligned, &b.aligned) * a.calibrated * b.calibrated;
                self.covariance[i * n + j] = v;
                self.covariance[j * n + i] = v;
            }
            scale += self.covariance[i * n + i];
            self.solution[i] = 1. / n as f32;
        }
        for i in 0..n {
            self.covariance[i * n + i] += 0.06 * scale / n as f32;
        }
        for step in 0..16 {
            let mut best = 0;
            for i in 0..n {
                self.gradient[i] = self.covariance[i * n..i * n + n]
                    .iter()
                    .zip(&self.solution)
                    .map(|(v, w)| v * w)
                    .sum();
                if self.gradient[i] < self.gradient[best] {
                    best = i;
                }
            }
            let alpha = 2. / (step + 3) as f32;
            for w in &mut self.solution[..n] {
                *w *= 1. - alpha;
            }
            self.solution[best] += alpha;
        }
        for (pos, &i) in self.active.iter().enumerate() {
            self.channels[i].target = self.solution[pos];
        }
    }

    fn combine(&mut self, anchor: usize) -> Mix {
        let mut samples = [0.; HOP];
        let mut count = 0;
        let mut norm = 0.;
        let mut prev_norm = 0.;
        for c in &mut self.channels {
            if c.meter.group.is_none() {
                c.meter.weight = 0.;
                continue;
            }
            prev_norm += c.meter.weight;
            c.target = 0.65 * c.meter.weight + 0.35 * c.target;
            norm += c.target;
        }
        for &i in &self.active {
            let c = &mut self.channels[i];
            let previous = if prev_norm > 0. {
                c.meter.weight / prev_norm
            } else if i == anchor {
                1.
            } else {
                0.
            };
            let next = c.target / norm.max(1e-8);
            if next > 0.0001 {
                count += 1;
            }
            let gain = c.calibrated * c.gain;
            for (k, (s, &x)) in samples.iter_mut().zip(&c.aligned).enumerate() {
                let w = previous + (next - previous) * (k + 1) as f32 / HOP as f32;
                *s += x * w * gain;
            }
            c.meter.weight = next;
        }
        for x in &mut samples {
            *x = x.clamp(-1., 1.);
        }
        Mix {
            samples,
            reference: self.reference,
            contributors: count,
        }
    }
}
