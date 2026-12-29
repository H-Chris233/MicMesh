use super::*;

/// Only compiled in the test build. This path cannot inject commands or
/// real inputs. Its output is a synthetic 48 kHz mono Float32 fixture.
pub fn render_fixture(seconds: u32) -> Result<()> {
    use anyhow::{Context, ensure};
    use std::io::{IsTerminal, Write};
    ensure!(
        (1..=86400).contains(&seconds),
        "expected a duration from 1 to 86400 seconds"
    );
    ensure!(
        !std::io::stdout().is_terminal(),
        "pipe the fixture into the private host"
    );
    let mut r = Runtime::new(true);
    r.handle(Event::Host(Environment {
        access: 1,
        demand: Some((1, 1)),
        phones: 1,
        ..Default::default()
    }));
    r.inventory(demo_inventory());
    r.reconcile();
    r.outlet = Some(native::Feed::memory()?);
    let mut output = std::io::stdout().lock();
    let mut cadence = native::Cadence::default();
    let mut latencies = Vec::with_capacity((seconds * 100) as usize);
    let mut fused = 0;
    let mut silent = 0;
    let mut late = 0;
    let mut block = [0.; 480];
    let mut raw = [0u8; 480 * 4];
    let start = Instant::now();
    for tick in 0..seconds * 100 + micmesh_core::LOOKAHEAD as u32 {
        let deadline = start + Duration::from_millis(u64::from(tick) * 10);
        cadence.wait_until(deadline, true);
        if tick % 300 == 50 {
            r.act(Action::Listen(Some(1)));
        }
        if tick % 300 == 100 {
            r.act(Action::Window(false));
        }
        if tick % 300 == 200 {
            r.act(Action::Window(true));
        }
        r.reconcile();
        r.audio(tick % 5 == 0)?;
        if tick < micmesh_core::LOOKAHEAD as u32 {
            continue;
        }
        r.outlet
            .as_mut()
            .context("lost synthetic output")?
            .pull(&mut block)?;
        silent += usize::from(block.iter().all(|x| *x == 0.));
        fused += usize::from(r.session.meters().filter(|m| m.weight > 0.0001).count() > 1);
        for (x, bytes) in block.iter().zip(raw.as_chunks_mut::<4>().0) {
            *bytes = x.to_ne_bytes();
        }
        output.write_all(&raw)?;
        output.flush()?;
        let time = deadline.elapsed().as_secs_f64() * 1000.;
        latencies.push(time);
        late += usize::from(time > 10.);
        if latencies.len().is_multiple_of(6000) {
            eprintln!(
                "fixture ticks={} fused={fused} silent={silent} over_10ms={late}",
                latencies.len()
            );
        }
    }
    latencies.sort_by(f64::total_cmp);
    let n = latencies.len();
    eprintln!(
        "desktop fixture ticks={n} fused={fused} silent={silent} scheduled_to_pipe_ms p95={:.4} p99={:.4} max={:.4} over_10ms={late}",
        latencies[n * 95 / 100],
        latencies[n * 99 / 100],
        latencies[n - 1]
    );
    ensure!(
        silent == 0 && fused > n / 2,
        "unexpected silent or unaligned output"
    );
    Ok(())
}
