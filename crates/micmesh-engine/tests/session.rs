use micmesh_core::{HOP, RATE};
use micmesh_engine::Session;

#[test]
fn reconnect_retires_old_stream_and_partial_tick() {
    let mut s = Session::default();
    let a = s.connect(12, RATE, Default::default()).unwrap();
    s.feed(a, 0, 0, &[0.3; 368]).unwrap();
    s.tick(0).unwrap();
    let b = s.connect(12, RATE, Default::default()).unwrap();
    s.disconnect(a);
    assert!(!s.feed(a, 0, 0, &[-0.2; 560]).unwrap());
    s.feed(b, 0, 240, &[0.4; 700]).unwrap();
    s.tick(160).unwrap();
    assert!(s.monitor(12).is_none());
    s.tick(320).unwrap();
    assert!((s.monitor(12).unwrap()[80] - 0.4).abs() < 0.001);
    assert!(s.tick(320).is_err());
}

#[test]
fn warm_boundary_discards_filter_tail_late_packets_and_mixer_history() {
    let mut s = Session::default();
    let t = s.connect(1, 48000, Default::default()).unwrap();
    s.feed(t, 0, 0, &[0.6; 2400]).unwrap();
    s.tick(0).unwrap();
    s.tick(160).unwrap();
    s.boundary(800);
    assert!(!s.feed(t, 2400, 799, &[0.5; 512]).unwrap());
    assert!(s.monitor(1).is_none());
    assert!(s.tick(0).is_err());
    s.feed(t, 2912, 800, &[0.; 3200]).unwrap();
    for i in 0..5 {
        let o = s.tick(800 + i * 160).unwrap();
        if let Some(m) = o {
            assert_eq!(m.samples, [0.; HOP]);
        }
    }
    assert!(s.finish().all(|o| o.samples == [0.; HOP]));
}

#[test]
fn late_start_never_blocks_first_input_or_resets_timestamp() {
    let mut s = Session::default();
    let a = s.connect(1, RATE, Default::default()).unwrap();
    let b = s.connect(2, RATE, Default::default()).unwrap();
    s.feed(a, 0, 0, &[0.4; 1600]).unwrap();
    assert_eq!(s.earliest(), Some(0));
    for t in 0..6 {
        if t == 3 {
            s.feed(b, 0, 480, &[0.1; 750]).unwrap();
        }
        if let Some(o) = s.tick(t * 160).unwrap() {
            assert!(o.samples[80] > 0.39);
        }
    }
    s.disconnect(a);
    s.disconnect(b);
    for t in 6..10 {
        assert_eq!(s.tick(t * 160).unwrap().unwrap().contributors, 0);
    }
}
