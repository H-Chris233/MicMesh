//! Capture-only CPAL adapter. DSP and file I/O run outside the audio callbacks.
#![forbid(unsafe_code)]
use anyhow::{Context, Result, bail, ensure};
use cpal::{
    Device, FromSample, InterfaceType, Sample, SampleFormat, SizedSample, Stream,
    SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use crossbeam_channel::{Receiver, Sender, bounded};
use micmesh_core::RATE;
use micmesh_engine::{Session, StreamToken, policy::Transport};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub const INPUT_UID: &str = "org.micmesh.audio.input";
pub const WRITER_UID: &str = "org.micmesh.audio.writer";

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub id: String,
    pub uid: String,
    pub name: String,
    pub kind: Transport,
}

pub fn inputs() -> Result<Vec<DeviceInfo>> {
    let mut out = vec![];
    for device in cpal::default_host().input_devices()? {
        let (Ok(id), Ok(d)) = (device.id(), device.description()) else {
            continue;
        };
        let kind = if matches!(id.id(), INPUT_UID | WRITER_UID) {
            Transport::Own
        } else {
            match d.interface_type() {
                InterfaceType::Bluetooth => Transport::Bluetooth,
                InterfaceType::BuiltIn => Transport::BuiltIn,
                InterfaceType::Usb => Transport::Usb,
                InterfaceType::Virtual => Transport::Virtual,
                InterfaceType::Aggregate => Transport::Aggregate,
                _ => Transport::Unknown,
            }
        };
        out.push(DeviceInfo {
            id: id.to_string(),
            uid: id.id().to_owned(),
            name: d.name().to_owned(),
            kind,
        });
    }
    Ok(out)
}

const CHUNK: usize = 512;
struct Packet {
    start: i64,
    index: u64,
    len: usize,
    data: [f32; CHUNK],
}

pub struct Input {
    stream: Stream,
    hz: u32,
    rx: Receiver<Packet>,
    failed: Arc<AtomicBool>,
}
fn build<T: SizedSample>(
    device: &Device,
    config: SupportedStreamConfig,
    epoch: Instant,
    tx: Sender<Packet>,
    failed: Arc<AtomicBool>,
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
        move |err| {
            if !matches!(
                err.kind(),
                cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied
            ) {
                failed.store(true, Ordering::Release);
            }
        },
        None,
    )?;
    Ok(stream)
}

impl Input {
    pub fn open(id: &str, epoch: Instant) -> Result<Self> {
        let device = cpal::default_host()
            .input_devices()?
            .find(|d| d.id().is_ok_and(|dev| dev.to_string() == id))
            .context("input ID not found, run micmesh list")?;
        ensure!(
            !matches!(device.id()?.id(), INPUT_UID | WRITER_UID),
            "cannot feed MicMesh into itself"
        );
        let cfg = device.default_input_config()?;
        ensure!(cfg.channels() > 0, "device has no input channels");
        let hz = cfg.sample_rate();
        let failed = Arc::new(AtomicBool::new(false));
        let (tx, rx) = bounded(128);
        let stream = match cfg.sample_format() {
            SampleFormat::I16 => build::<i16>(&device, cfg, epoch, tx, failed.clone())?,
            SampleFormat::I24 => build::<cpal::I24>(&device, cfg, epoch, tx, failed.clone())?,
            SampleFormat::I32 => build::<i32>(&device, cfg, epoch, tx, failed.clone())?,
            SampleFormat::F32 => build::<f32>(&device, cfg, epoch, tx, failed.clone())?,
            SampleFormat::F64 => build::<f64>(&device, cfg, epoch, tx, failed.clone())?,
            SampleFormat::U16 => build::<u16>(&device, cfg, epoch, tx, failed.clone())?,
            other => bail!("unsupported input sample format {other}"),
        };

        Ok(Self {
            stream,
            hz,
            rx,
            failed,
        })
    }
    pub fn rate(&self) -> u32 {
        self.hz
    }
    pub fn start(&self) -> Result<()> {
        self.stream.play()?;
        Ok(())
    }
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }
    pub fn first(&self, session: &mut Session, token: StreamToken, until: Instant) -> Result<()> {
        let p = self
            .rx
            .recv_deadline(until)
            .context("input did not start before deadline")?;
        session.feed(token, p.index, p.start, &p.data[..p.len])?;
        Ok(())
    }
    /// Snapshot the batch length to avoid chasing fast producers indefinitely.
    pub fn pump(&self, session: &mut Session, token: StreamToken) -> Result<usize> {
        let mut frames = 0;
        for p in self.rx.try_iter().take(self.rx.len()) {
            if session.feed(token, p.index, p.start, &p.data[..p.len])? {
                frames += p.len;
            }
        }
        Ok(frames)
    }
}

pub fn elapsed_samples(epoch: Instant) -> i64 {
    (epoch.elapsed().as_secs_f64() * RATE as f64) as i64
}

pub fn until(epoch: Instant, at: i64) -> Instant {
    epoch + Duration::from_secs_f64(at.max(0) as f64 / RATE as f64)
}
