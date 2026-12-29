use crate::Sink;
use anyhow::{Context, Result, ensure};
use crossbeam_channel::{Receiver, bounded};
use micmesh_capture::{Input, until};
use micmesh_core::{HOP, RATE, array::Settings};
use micmesh_engine::{Session, StreamToken};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// The capture deadline belongs to the session, not the slowest input.
struct Sources {
    ready: Receiver<(u64, Result<Input>)>,
    active: Vec<(Input, StreamToken)>,
    stop: Arc<AtomicBool>,
}
impl Drop for Sources {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Sources {
    fn start(ids: Vec<String>, epoch: Instant) -> Self {
        let (tx, ready) = bounded(ids.len());
        let stop = Arc::new(AtomicBool::new(false));
        for (index, id) in ids.into_iter().enumerate() {
            let tx = tx.clone();
            let retired = stop.clone();
            thread::spawn(move || {
                let result = Input::open(&id, epoch).and_then(|input| {
                    ensure!(!retired.load(Ordering::Acquire), "session ended");
                    input.start()?;
                    Ok(input)
                });
                let _ = tx.send((index as u64, result));
            });
        }
        Self {
            ready,
            active: vec![],
            stop,
        }
    }
    fn pump(&mut self, session: &mut Session) -> Result<()> {
        for (id, result) in self.ready.try_iter() {
            match result {
                Ok(input) => {
                    let token = session.connect(id, input.rate(), Settings::default())?;
                    self.active.push((input, token));
                }
                Err(error) => eprintln!("input {} unavailable: {error}", id + 1),
            }
        }
        self.active.retain(|(device, token)| {
            if device.failed() {
                session.disconnect(*token);
                eprintln!("input {} disconnected", token.id + 1);
                false
            } else {
                true
            }
        });
        for (input, token) in &self.active {
            input.pump(session, *token)?;
        }
        Ok(())
    }
}

pub fn record(ids: Vec<String>, seconds: u32, path: &Path) -> Result<()> {
    ensure!(
        !ids.is_empty() && ids.iter().collect::<std::collections::HashSet<_>>().len() == ids.len(),
        "choose distinct device IDs"
    );
    ensure!(
        path == Path::new("-") || !path.try_exists()?,
        "output file already exists"
    );
    let mut session = Session::default();
    let epoch = Instant::now();
    eprintln!(
        "Recording {} specified inputs locally for {seconds} s",
        ids.len()
    );
    let mut inputs = Sources::start(ids, epoch);
    let first = loop {
        inputs.pump(&mut session)?;
        if let Some(t) = session.earliest() {
            break t;
        }
        ensure!(
            epoch.elapsed() < Duration::from_secs(3),
            "no input started before the deadline"
        );
        thread::sleep(Duration::from_millis(2));
    };
    let mut sink = Sink::new(path, u64::from(seconds) * u64::from(RATE))?;
    let (tx, rx) = bounded(100);
    let (report, done) = bounded(1);
    thread::spawn(move || {
        let _ = report.send((|| -> Result<()> {
            for block in rx {
                sink.write_array(block)?;
            }
            sink.finalize()
        })());
    });
    let mut valid = false;
    let stream = (|| -> Result<()> {
        for tick in 0..seconds * 100 {
            let at = first + i64::from(tick) * HOP as i64;
            thread::sleep(
                until(epoch, at + HOP as i64 * 4).saturating_duration_since(Instant::now()),
            );
            inputs.pump(&mut session)?;
            if let Some(m) = session.tick(at)? {
                valid |= m.contributors > 0;
                tx.try_send(m)
                    .map_err(|_| anyhow::anyhow!("output stalled or failed"))?;
            }
        }
        Ok(())
    })();
    // Stop capture before draining or waiting on a slow consumer.
    drop(inputs);
    let drain = stream.and_then(|_| {
        for m in session.finish() {
            valid |= m.contributors > 0;
            tx.send_timeout(m, Duration::from_secs(1))
                .map_err(|_| anyhow::anyhow!("output disconnected"))?;
        }
        Ok(())
    });
    drop(tx);
    let output = done
        .recv_timeout(Duration::from_secs(3))
        .context("writer stopped or stalled")?;
    drain?;
    output?;
    ensure!(valid, "no audio received");
    Ok(())
}
