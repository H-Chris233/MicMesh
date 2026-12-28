//! Map a device's sample counter onto a shared monotonic timeline.
//! The controller sees samples produced (including unread samples), so
//! changing the size of an OS callback does not look like oscillator drift.
use std::collections::VecDeque;

use anyhow::{Result, ensure};
use micmesh_core::{Frame, HOP, RATE};
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction, audioadapter_buffers::direct::InterleavedSlice,
};

pub struct Clock {
    converter: Async<f32>,
    ratio: f64,
    input: VecDeque<f32>,
    output: VecDeque<f32>,
    head: Option<i64>,
    next: u64,
    correction: f64,
    delay: i64,
}

impl Clock {
    pub fn new(hz: u32) -> Result<Self> {
        ensure!((8000..=192000).contains(&hz), "unsupported input rate {hz}");
        let ratio = RATE as f64 / hz as f64;
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: None,
            interpolation: SincInterpolationType::Cubic,
            oversampling_factor: 64,
            window: WindowFunction::BlackmanHarris2,
        };
        let converter = Async::<f32>::new_sinc(ratio, 1.002, &params, HOP, 1, FixedAsync::Output)?;
        Ok(Self {
            delay: converter.output_delay() as i64,
            converter,
            ratio,
            input: VecDeque::with_capacity(hz as usize / 10),
            output: VecDeque::with_capacity(RATE as usize / 2),
            head: None,
            next: 0,
            correction: 0.,
        })
    }

    /// Timestamp of the first sample, in units of 1/16000 s.
    pub fn start(&self) -> Option<i64> {
        self.head.map(|h| h + self.delay)
    }

    pub fn feed(&mut self, index: u64, at: i64, data: &[f32]) -> Result<()> {
        let predicted = self.start().unwrap_or(at) as f64
            + self.output.len() as f64
            + self.input.len() as f64 * self.ratio;
        let error = (predicted - at as f64) / RATE as f64;
        if self.head.is_none() || index != self.next || error.abs() > 0.1 {
            self.converter.reset();
            self.input.clear();
            self.output.clear();
            self.head = Some(at - self.delay);
            self.correction = 0.;
        } else {
            // Smooth timestamp jitter over ~1 second. Remove phase error over
            // ~6 seconds, keeping the trim safely inside the resampler range.
            let dt = data.len() as f64 * self.ratio / RATE as f64;
            self.correction += (error / 6. - self.correction) * dt.min(1.);
            self.correction = self.correction.clamp(-0.001, 0.001);
        }
        self.next = index + data.len() as u64;
        self.input.extend(data);
        self.converter
            .as_adjustable()
            .unwrap()
            .set_resample_ratio_relative(1. / (1. + self.correction), true)?;
        loop {
            let n = self.converter.input_frames_next();
            if self.input.len() < n {
                break;
            }
            let mut frame = [0.; HOP];
            let src = InterleavedSlice::new(&self.input.make_contiguous()[..n], 1, n)?;
            let mut dst = InterleavedSlice::new_mut(&mut frame, 1, HOP)?;
            let (used, written) = self.converter.process_into_buffer(&src, &mut dst, None)?;
            self.input.drain(..used);
            self.output.extend(&frame[..written]);
        }
        // Bound storage even if the host stops polling this track.
        let discard = self.output.len().saturating_sub(RATE as usize);
        self.discard(discard);
        Ok(())
    }

    fn discard(&mut self, n: usize) {
        self.output.drain(..n);
        if let Some(h) = self.head.as_mut() {
            *h += n as i64;
        }
    }

    pub fn take(&mut self, at: i64) -> Option<Frame> {
        let head = self.head?;
        if at < head {
            return None;
        }
        self.discard(((at - head) as usize).min(self.output.len()));
        if self.output.len() < HOP {
            return None;
        }
        let frame = std::array::from_fn(|i| self.output[i]);
        self.discard(HOP);
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_both_clock_directions_without_inserting_gaps() {
        for (rate, ppm) in [(44100, 180.), (48000, -160.)] {
            let mut clock = Clock::new(rate).unwrap();
            let step = RATE as f64 / (rate as f64 * (1. + ppm / 1e6));
            let mut index = 0;
            let mut t = 0;
            for n in [101, 400, 256, 512, 189].into_iter().cycle() {
                let time = index as f64 * step;
                clock
                    .feed(index, time.round() as i64, &[0.1; 512][..n])
                    .unwrap();
                index += n as u64;
                while time > (t + HOP as i64 * 4) as f64 {
                    assert!(clock.take(t).is_some());
                    t += HOP as i64;
                }
                if time > RATE as f64 * 35. {
                    break;
                }
            }
            assert!(
                (clock.correction * 1e6 - ppm).abs() < 15.,
                "{}",
                clock.correction
            );
        }
    }

    #[test]
    fn callback_loss_resets_and_never_replays_old_audio() {
        let mut clock = Clock::new(RATE).unwrap();
        clock.feed(0, 0, &[0.2; 512]).unwrap();
        assert!(clock.take(0).is_some());
        clock.feed(800, 800, &[-0.4; 512]).unwrap();
        assert!(clock.take(160).is_none());
        assert!(clock.take(800).unwrap()[80] < -0.39);
        assert!(clock.take(800).is_none());
    }
}
