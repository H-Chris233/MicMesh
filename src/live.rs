use crate::Sink;
use anyhow::{Context, Result, ensure};
use micmesh_capture::{Input, until};
use micmesh_core::{HOP, RATE, array::Settings};
use micmesh_engine::Session;
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub fn record(ids: Vec<String>, seconds: u32, path: &Path) -> Result<()> {
    ensure!(
        ids.iter().collect::<std::collections::HashSet<_>>().len() == ids.len(),
        "choose distinct device IDs"
    );
    ensure!(
        path == Path::new("-") || !path.try_exists()?,
        "output file already exists"
    );
    let mut session = Session::default();
    let epoch = Instant::now();
    let mut inputs = Vec::new();
    for (k, id) in ids.iter().enumerate() {
        let input = Input::open(id, epoch)?;
        let token = session.connect(k as u64, input.rate(), Settings::default())?;
        inputs.push((input, token));
    }
    eprintln!("Recording {} inputs locally for {seconds} s", inputs.len());
    for (input, _) in &inputs {
        input.start()?;
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    for (input, token) in &inputs {
        input.first(&mut session, *token, deadline)?;
    }
    let first = session.earliest().context("no input data")?;
    let mut sink = Sink::new(path, u64::from(seconds) * u64::from(RATE))?;
    std::thread::scope(|scope| -> Result<()> {
        let (tx, rx) = crossbeam_channel::bounded(100);
        let writer = scope.spawn(move || -> Result<()> {
            for block in rx {
                sink.write_array(block)?;
            }
            sink.finalize()
        });
        let mut valid = false;
        for tick in 0..seconds * 100 {
            let at = first + i64::from(tick) * HOP as i64;
            // Wait once, never once per device.
            std::thread::sleep(
                until(epoch, at + HOP as i64 * 4).saturating_duration_since(Instant::now()),
            );
            for (input, token) in &inputs {
                input.pump(&mut session, *token)?;
            }
            if let Some(m) = session.tick(at)? {
                valid |= m.contributors > 0;
                tx.try_send(m)
                    .map_err(|_| anyhow::anyhow!("output stalled or failed"))?;
            }
        }
        drop(inputs);
        for m in session.finish() {
            valid |= m.contributors > 0;
            tx.send(m)
                .map_err(|_| anyhow::anyhow!("output disconnected"))?;
        }
        drop(tx);
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("writer stopped"))??;
        ensure!(valid, "no audio received");
        Ok(())
    })
}
