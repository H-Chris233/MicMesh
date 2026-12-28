use crate::{Sink, clock::Clock};
use anyhow::{Context, Result, bail, ensure};
use cpal::Sample;
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream, SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use crossbeam_channel::{Receiver, Sender, bounded};
use micmesh_core::{Frame, HOP, Mixer, RATE};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub fn list() -> Result<()> {
    for d in cpal::default_host().input_devices()? {
        let id = d.id()?;
        let name = d.description()?;
        println!("{}\t{}", id, name.name());
    }
    Ok(())
}

const CHUNK: usize = 512;
struct Packet {
    start: i64,
    index: u64,
    len: usize,
    data: [f32; CHUNK],
}

struct Input {
    stream: Stream,
    track: Track,
}

struct Track {
    rx: Receiver<Packet>,
    clock: Clock,
}

fn build<T: SizedSample>(
    device: &Device,
    config: SupportedStreamConfig,
    epoch: Instant,
    tx: Sender<Packet>,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let channels = config.channels() as usize;
    let hz = config.sample_rate() as f64;
    let mut index = 0;
    // Never block the driver on disk, FFT work, or another device. A dropped
    // packet creates an explicit index gap which resets the resampler.
    let stream = device.build_input_stream(
        config.into(),
        move |pcm: &[T], info| {
            let stamp = info.timestamp();
            let age = stamp.callback.duration_since(stamp.capture).as_secs_f64();
            let t = epoch.elapsed().as_secs_f64() - age;
            let mut offset = 0;
            for data in pcm.chunks(CHUNK * channels) {
                let mut packet = Packet {
                    start: ((t + offset as f64 / hz) * RATE as f64).round() as i64,
                    index,
                    len: data.len() / channels,
                    data: [0.; CHUNK],
                };
                for (x, frame) in packet.data.iter_mut().zip(data.chunks_exact(channels)) {
                    let v =
                        frame.iter().map(|&s| f32::from_sample(s)).sum::<f32>() / channels as f32;
                    *x = if v.is_finite() { v.clamp(-1., 1.) } else { 0. };
                }
                offset += packet.len;
                index += packet.len as u64;
                let _ = tx.try_send(packet);
            }
        },
        |err| eprintln!("Audio driver: {err}"),
        None,
    )?;
    Ok(stream)
}

impl Input {
    fn open(device: Device, epoch: Instant) -> Result<Self> {
        let cfg = device.default_input_config()?;
        ensure!(cfg.channels() > 0, "device has no input channels");
        let clock = Clock::new(cfg.sample_rate())?;
        let (tx, rx) = bounded(128);
        let stream = match cfg.sample_format() {
            SampleFormat::I16 => build::<i16>(&device, cfg, epoch, tx)?,
            SampleFormat::I24 => build::<cpal::I24>(&device, cfg, epoch, tx)?,
            SampleFormat::I32 => build::<i32>(&device, cfg, epoch, tx)?,
            SampleFormat::F32 => build::<f32>(&device, cfg, epoch, tx)?,
            SampleFormat::F64 => build::<f64>(&device, cfg, epoch, tx)?,
            SampleFormat::U16 => build::<u16>(&device, cfg, epoch, tx)?,
            other => bail!("unsupported input sample format {other}"),
        };
        Ok(Self {
            stream,
            track: Track { rx, clock },
        })
    }
}

impl Track {
    fn receive(&mut self, until: Instant) -> Result<bool> {
        let Ok(p) = self.rx.recv_deadline(until) else {
            return Ok(false);
        };
        self.clock.feed(p.index, p.start, &p.data[..p.len])?;
        Ok(true)
    }

    fn frame(&mut self, at: i64, until: Instant) -> Result<Option<Frame>> {
        loop {
            if let Some(f) = self.clock.take(at) {
                return Ok(Some(f));
            }
            if self.clock.start().is_some_and(|s| s > at) || !self.receive(until)? {
                return Ok(None);
            }
        }
    }
}

pub fn record(ids: [&str; 2], seconds: u32, path: &Path) -> Result<()> {
    let host = cpal::default_host();
    let epoch = Instant::now();
    let open = |s: &str| -> Result<Input> {
        let device = host
            .input_devices()?
            .find(|d| d.id().is_ok_and(|id| id.to_string() == s))
            .context("input ID not found, run micmesh list")?;
        Input::open(device, epoch)
    };
    ensure!(
        path == Path::new("-") || !path.try_exists()?,
        "output file already exists"
    );
    let mut a = open(ids[0])?;
    let mut b = open(ids[1])?;
    let mut mixer = Mixer::new();
    eprintln!("Recording two inputs locally for {seconds} s");
    a.stream.play()?;
    b.stream.play()?;
    let timeout = Instant::now() + Duration::from_secs(3);
    ensure!(
        a.track.receive(timeout)? && b.track.receive(timeout)?,
        "both inputs must start within 3 seconds"
    );
    let first = a
        .track
        .clock
        .start()
        .unwrap()
        .max(b.track.clock.start().unwrap());
    let mut sink = Sink::new(path, u64::from(seconds) * u64::from(RATE))?;
    let mut missing = [0u32; 2];
    for i in 0..seconds * 100 {
        let at = first + i64::from(i) * HOP as i64;
        // A stalled input may spend only the shared playout budget.
        let until = epoch + Duration::from_secs_f64((at as f64 / RATE as f64 + 0.12).max(0.));
        let x = a.track.frame(at, until)?;
        let y = b.track.frame(at, until)?;
        missing[0] += u32::from(x.is_none());
        missing[1] += u32::from(y.is_none());
        if x.is_none() && y.is_none() && Instant::now() < until {
            std::thread::sleep(until.saturating_duration_since(Instant::now()));
        }
        if let Some(o) = mixer.push(x.as_ref(), y.as_ref()) {
            sink.write(o)?;
        }
    }
    drop((a, b));
    sink.finish(mixer)?;
    if missing != [0, 0] {
        eprintln!(
            "Missing frames | primary {} | auxiliary {}",
            missing[0], missing[1]
        );
    }
    ensure!(
        missing.iter().any(|&n| n < seconds * 100),
        "no audio received"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_inside_tick_does_not_consume_future_packets() {
        let (tx, rx) = bounded(4);
        let mut track = Track {
            rx,
            clock: Clock::new(RATE).unwrap(),
        };
        track.clock.feed(0, 0, &[0.25; 368]).unwrap();
        assert!(track.clock.take(0).is_some());
        for i in 0..2 {
            tx.send(Packet {
                start: 400 + i * 512,
                index: (480 + i * 512) as u64,
                len: 512,
                data: [-0.25; 512],
            })
            .unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        assert!(track.frame(320, deadline).unwrap().is_none());
        assert_eq!(tx.len(), 1);
        let resumed = track.frame(480, deadline).unwrap().unwrap();
        assert!((resumed[80] + 0.25).abs() < 0.01);
    }
}
