use anyhow::{Result, ensure};
use micmesh_core::{HOP, Mixer, Mode, RATE};

pub fn run() -> Result<()> {
    let mut seed = 7331u32;
    let mut noise = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as i32 as f32 / 2147483648.
    };
    let n = RATE as usize * 2;
    let lag = 37;
    let clean: Vec<_> = (0..n + lag).map(|_| 0.4 * noise()).collect();
    let mut mixer = Mixer::new();
    let mut out = Vec::new();
    let mut energy = [0f64; 3];
    for i in (0..n).step_by(HOP) {
        let mut a = [0.; HOP];
        let mut b = [0.; HOP];
        for j in 0..HOP {
            let (x, y) = (0.2 * noise(), 0.2 * noise());
            a[j] = clean[i + j + lag] + x;
            b[j] = clean[i + j] + y;
            energy[0] += f64::from(x).powi(2);
            energy[1] += f64::from(y).powi(2);
        }
        out.extend(mixer.push(Some(&a), Some(&b)));
    }
    out.extend(mixer.finish());
    let mut delays = Vec::new();
    for (i, o) in out.iter().enumerate() {
        if let Mode::Blended { lag, .. } = o.mode {
            delays.push(lag);
        }
        for (j, &x) in o.samples.iter().enumerate() {
            energy[2] += f64::from(x - clean[i * HOP + j + lag]).powi(2);
        }
    }
    ensure!(
        !delays.is_empty() && out.len() * HOP == n,
        "failed to align demo"
    );
    delays.sort_by(f32::total_cmp);
    let median = delays[delays.len() / 2];
    let gain = 10. * (energy[0].min(energy[1]) / energy[2]).log10();
    println!("MicMesh  /  synthetic broadband source + independent noise");
    println!("Delay       {median:.2} samples  (injected {lag})");
    println!("Blended     {} of {} frames", delays.len(), out.len());
    println!("SNR gain    {gain:+.2} dB vs better input");
    ensure!(
        gain > 1. && (median - lag as f32).abs() < 0.25,
        "synthetic check failed"
    );
    Ok(())
}
