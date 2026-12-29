//! Device-independent session. All timestamps below are samples on a single
//! monotonic 16 kHz clock, including when devices use different native rates.
#![forbid(unsafe_code)]
mod clock;
pub mod policy;
use anyhow::{Result, ensure};
pub use clock::Clock;
use micmesh_core::{
    Frame, HOP, LOOKAHEAD,
    array::{Area, ArrayMixer, Id, Meter, Mix, Settings},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamToken {
    pub id: Id,
    generation: u64,
}

struct Input {
    token: StreamToken,
    clock: Clock,
    settings: Settings,
    last: Option<Frame>,
}

pub struct Session {
    streams: BTreeMap<Id, Input>,
    next_generation: u64,
    mixer: ArrayMixer,
    next_tick: Option<i64>,
    cutoff: i64,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            streams: BTreeMap::new(),
            next_generation: 1,
            mixer: ArrayMixer::new(),
            next_tick: None,
            cutoff: i64::MIN,
        }
    }
}

impl Session {
    pub fn connect(&mut self, id: Id, rate: u32, settings: Settings) -> Result<StreamToken> {
        let clock = Clock::new(rate)?;
        let token = StreamToken {
            id,
            generation: self.next_generation,
        };
        self.next_generation += 1;
        self.streams.insert(
            id,
            Input {
                clock,
                token,
                settings,
                last: None,
            },
        );
        self.mixer.configure(id, settings);
        self.mixer.reset(id);
        Ok(token)
    }
    pub fn disconnect(&mut self, token: StreamToken) {
        if self
            .streams
            .get(&token.id)
            .is_some_and(|s| s.token == token)
        {
            self.streams.remove(&token.id);
            self.mixer.remove(token.id);
        }
    }
    pub fn update(&mut self, id: Id, settings: Settings) {
        if let Some(s) = self.streams.get_mut(&id)
            && s.settings != settings
        {
            self.mixer.configure(id, settings);
            s.settings = settings;
        }
    }
    pub fn lock_area(&mut self, area: Option<Area>) {
        self.mixer.lock_area(area);
    }
    pub fn set_fusion(&mut self, enabled: bool) {
        self.mixer.set_fusion(enabled);
    }
    pub fn bias(&mut self, id: Id, confidence: f32) {
        self.mixer.bias(id, confidence);
    }
    /// Reject late completions from retired streams and packets whose first
    /// sample was captured before a privacy boundary (including partials).
    pub fn feed(&mut self, token: StreamToken, index: u64, at: i64, data: &[f32]) -> Result<bool> {
        let Some(input) = self.streams.get_mut(&token.id) else {
            return Ok(false);
        };
        if token != input.token || at < self.cutoff || data.is_empty() {
            return Ok(false);
        }
        ensure!(
            data.len() <= 192000 && index.checked_add(data.len() as u64).is_some(),
            "invalid packet"
        );
        if input.clock.discontinuous(index, at) {
            self.mixer.reset(token.id);
            input.last = None;
        }
        input.clock.feed(index, at, data)?;
        Ok(true)
    }

    pub fn earliest(&self) -> Option<i64> {
        self.streams.values().filter_map(|s| s.clock.start()).min()
    }
    pub fn ppm(&self, id: Id) -> Option<f64> {
        self.streams.get(&id).map(|s| s.clock.ppm())
    }
    /// A direct monitoring tap, never routed back into the program bus.
    pub fn monitor(&self, id: Id) -> Option<&Frame> {
        self.streams.get(&id)?.last.as_ref()
    }
    pub fn meters(&self) -> impl Iterator<Item = Meter> + '_ {
        self.mixer.meters()
    }

    /// Render one tick after all currently available packets have been fed.
    /// The caller schedules the deadline, never a device. No input waits here.
    pub fn tick(&mut self, at: i64) -> Result<Option<Mix>> {
        ensure!(
            self.next_tick.is_none_or(|t| t == at),
            "non-contiguous output timeline"
        );
        ensure!(at >= self.cutoff, "attempt to render a retired time range");
        self.next_tick = Some(
            at.checked_add(HOP as i64)
                .ok_or_else(|| anyhow::anyhow!("overflow"))?,
        );
        for (&id, s) in &mut self.streams {
            s.last = s.clock.take(at);
            if let Some(block) = s.last {
                self.mixer.submit(id, block);
            }
        }
        Ok(self.mixer.advance())
    }

    /// File end only. Never use for mute, revocation, or the next consumer.
    pub fn finish(self) -> impl Iterator<Item = Mix> {
        self.mixer.finish()
    }
    pub const DELAY: i64 = (HOP * LOOKAHEAD) as i64;

    /// Keep warm devices, but throw away all PCM and invalidate old decisions.
    pub fn boundary(&mut self, at: i64) {
        self.cutoff = self.cutoff.max(at);
        self.next_tick = None;
        self.mixer.clear();
        for s in self.streams.values_mut() {
            s.last = None;
            s.clock.reset();
        }
    }
}
pub mod verification;
