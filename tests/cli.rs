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

#[test]
fn array_paths_preserve_subframe_and_reject_bad_inputs_before_output() {
    let dir = std::env::temp_dir().join(format!(
        "micmesh-array-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let spec = WavSpec {
        channels: 1,
        sample_rate: 16000,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let output = dir.join("refuse.wav");
    let mut paths = Vec::new();
    for len in [1, 159, 160, 161, 319, 321, 8003] {
        let path = dir.join(format!("clip-{len}.wav"));
        let samples = (0..len)
            .map(|j| ((j + 1) * 2311) as i16)
            .collect::<Vec<_>>();
        let mut w = WavWriter::create(&path, spec).unwrap();
        for &v in &samples {
            w.write_sample(v).unwrap();
        }
        w.finalize().unwrap();
        let expected = samples
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>();
        for n in [1, 3, 5] {
            let raw = cli()
                .arg("mix")
                .args(std::iter::repeat_n(&path, n))
                .args(["-o", "-"])
                .output()
                .unwrap();
            assert!(raw.status.success(), "{:?}", raw.stderr);
            assert_eq!(raw.stdout, expected, "{len} samples and {n} copies");
        }
        let before = fs::read(&path).unwrap();
        let overwrite = cli()
            .arg("mix")
            .args([&path, &path, &path])
            .arg("-o")
            .arg(&path)
            .output()
            .unwrap();
        assert!(!overwrite.status.success());
        assert_eq!(fs::read(&path).unwrap(), before);
        paths.push(path);
    }
    let different = cli()
        .arg("mix")
        .args(&paths)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(!different.status.success());
    assert!(!output.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn duplicate_ids_fail_before_device_access() {
    let output = cli()
        .args([
            "record",
            "fake-a",
            "fake-b",
            "fake-a",
            "--seconds",
            "1",
            "-o",
            "-",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("distinct device IDs"));
}
