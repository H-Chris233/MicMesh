use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use std::{fs, process::Command};

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_micmesh"))
}

#[test]
fn no_device_demo() {
    let output = cli().arg("demo").output().unwrap();
    assert!(output.status.success());
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("SNR gain")
    );
}

#[test]
fn wav_and_pipe_preserve_partial_tail_and_refuse_overwrite() {
    let dir = std::env::temp_dir().join(format!(
        "micmesh-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("input.wav");
    let output = dir.join("output.wav");
    let spec = WavSpec {
        channels: 1,
        sample_rate: 16000,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut writer = WavWriter::create(&path, spec).unwrap();
    let input: Vec<i16> = (0..1579).map(|i| (i * 911) as i16).collect();
    for &x in &input {
        writer.write_sample(x).unwrap();
    }
    writer.finalize().unwrap();
    let run = |to: &std::path::Path| {
        cli()
            .arg("mix")
            .arg(&path)
            .arg(&path)
            .arg("-o")
            .arg(to)
            .output()
            .unwrap()
    };
    let wav = run(&output);
    assert!(wav.status.success(), "{:?}", wav.stderr);
    assert!(!run(&output).status.success());
    let mut reader = WavReader::open(&output).unwrap();
    assert_eq!(reader.spec(), spec);
    assert_eq!(
        reader
            .samples::<i16>()
            .map(Result::unwrap)
            .collect::<Vec<_>>(),
        input
    );
    drop(reader);
    let raw = run(std::path::Path::new("-"));
    assert!(raw.status.success());
    assert_eq!(
        raw.stdout,
        input
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect::<Vec<_>>()
    );
    fs::remove_dir_all(dir).unwrap();
}
