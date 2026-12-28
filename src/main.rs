#![forbid(unsafe_code)]
mod capture;
mod clock;
mod demo;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use micmesh_core::{Frame, HOP, Mixer, Mode, Output, RATE};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Measure fusion on a deterministic synthetic pair. No device access.
    Demo,
    /// Print the input device IDs available to this process.
    List,
    /// Combine two synchronized mono 16 kHz WAV files. Use - for raw s16le stdout.
    Mix {
        primary: PathBuf,
        auxiliary: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Capture two device IDs from list. Use - for raw s16le stdout.
    Record {
        primary: String,
        auxiliary: String,
        #[arg(short, long)]
        output: PathBuf,
        /// Duration in seconds, up to the WAV size limit.
        #[arg(long,default_value_t=10,value_parser=clap::value_parser!(u32).range(1..=134217))]
        seconds: u32,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Demo => demo::run(),
        Command::List => capture::list(),
        Command::Mix {
            primary,
            auxiliary,
            output,
        } => mix(&primary, &auxiliary, &output),
        Command::Record {
            primary,
            auxiliary,
            seconds,
            output,
        } => {
            ensure!(primary != auxiliary, "choose two different device IDs");
            capture::record([&primary, &auxiliary], seconds, &output)
        }
    }
}

enum Destination {
    Wav(WavWriter<BufWriter<File>>),
    Pipe(BufWriter<std::io::Stdout>),
}

struct Sink {
    output: Destination,
    left: u64,
    counts: [u64; 4],
}

impl Sink {
    fn new(path: &Path, samples: u64) -> Result<Self> {
        let output = if path == Path::new("-") {
            Destination::Pipe(BufWriter::new(std::io::stdout()))
        } else {
            ensure!(
                samples <= 134217 * RATE as u64,
                "recording exceeds WAV size limit"
            );
            let spec = WavSpec {
                channels: 1,
                sample_rate: RATE,
                bits_per_sample: 16,
                sample_format: SampleFormat::Int,
            };
            let file = File::create_new(path).with_context(|| {
                format!(
                    "cannot create {} (existing files are preserved)",
                    path.display()
                )
            })?;
            Destination::Wav(WavWriter::new(BufWriter::new(file), spec)?)
        };
        Ok(Self {
            output,
            left: samples,
            counts: [0; 4],
        })
    }

    fn write(&mut self, o: Output) -> Result<()> {
        self.counts[match o.mode {
            Mode::Primary => 0,
            Mode::Blended { .. } => 1,
            Mode::Auxiliary => 2,
            Mode::Gap => 3,
        }] += 1;
        let n = self.left.min(HOP as u64) as usize;
        self.left -= n as u64;
        for x in &o.samples[..n] {
            let s = (x * 32768.).round() as i16;
            match &mut self.output {
                Destination::Wav(w) => w.write_sample(s)?,
                Destination::Pipe(w) => w.write_all(&s.to_le_bytes())?,
            }
        }
        if let Destination::Pipe(w) = &mut self.output {
            w.flush()?;
        }
        Ok(())
    }

    fn finish(mut self, mixer: Mixer) -> Result<()> {
        for o in mixer.finish() {
            self.write(o)?;
        }
        match self.output {
            Destination::Wav(w) => w.finalize()?,
            Destination::Pipe(mut w) => w.flush()?,
        }
        let [primary, blended, auxiliary, gap] = self.counts;
        eprintln!(
            "10 ms frames | primary {primary} | blended {blended} | auxiliary {auxiliary} | gap {gap}"
        );
        ensure!(self.left == 0, "input ended early");
        Ok(())
    }
}

type Input = WavReader<BufReader<File>>;
fn open(path: &Path) -> Result<Input> {
    let reader = WavReader::open(path).with_context(|| path.display().to_string())?;
    let spec = reader.spec();
    ensure!(
        spec.sample_rate == RATE
            && spec.channels == 1
            && matches!(
                (spec.sample_format, spec.bits_per_sample),
                (SampleFormat::Int, 16 | 24 | 32) | (SampleFormat::Float, 32)
            ),
        "{} needs mono 16 kHz PCM (16/24/32-bit) or float32 WAV",
        path.display()
    );
    Ok(reader)
}

fn read(reader: &mut Input) -> Result<Frame> {
    let spec = reader.spec();
    let mut frame = [0.; HOP];
    match spec.sample_format {
        SampleFormat::Float => {
            for (x, s) in frame.iter_mut().zip(reader.samples::<f32>()) {
                *x = s?;
            }
        }
        SampleFormat::Int => {
            let scale = 2f32.powi(i32::from(spec.bits_per_sample) - 1);
            for (x, s) in frame.iter_mut().zip(reader.samples::<i32>()) {
                *x = s? as f32 / scale;
            }
        }
    }
    Ok(frame)
}

fn mix(primary: &Path, auxiliary: &Path, output: &Path) -> Result<()> {
    let (mut a, mut b) = (open(primary)?, open(auxiliary)?);
    let len = a.duration();
    ensure!(
        len > 0 && len == b.duration(),
        "WAVs must be nonempty and have the same duration"
    );
    let mut sink = Sink::new(output, len.into())?;
    let mut mixer = Mixer::new();
    for _ in (0..len).step_by(HOP) {
        if let Some(o) = mixer.push(Some(&read(&mut a)?), Some(&read(&mut b)?)) {
            sink.write(o)?;
        }
    }
    sink.finish(mixer)
}
