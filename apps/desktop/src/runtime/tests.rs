use super::*;
fn active() -> Runtime {
    let mut runtime = Runtime::new(true);
    runtime.handle(Event::Host(Environment {
        access: 1,
        phones: 1,
        demand: Some((1, 7)),
        ..Default::default()
    }));
    runtime.inventory(demo_inventory());
    runtime.reconcile();
    runtime
}

#[test]
fn rapid_mute_and_resume_flush_every_generation() {
    let mut r = active();
    for _ in 0..8 {
        for _ in 0..12 {
            r.audio(true).unwrap();
        }
        assert!(r.state.peak > 0.);
        r.act(Action::Listen(Some(1)));
        let old = r.live[&1].token;
        r.act(Action::Mute(true));
        r.act(Action::Mute(false));
        assert!(r.live.is_empty());
        assert!(r.state.monitor.is_none());
        assert_eq!(r.state.peak, 0.);
        assert!(r.reset_latch);
        r.reconcile();
        assert_eq!(r.state.state, RunState::Active);
        assert_eq!(r.state.contributors(), 0);
        assert_ne!(r.live[&1].token, old);
        assert!(!r.session.feed(old, 0, RATE as i64, &[0.99; HOP]).unwrap());
        for _ in 0..2 {
            r.audio(true).unwrap();
            assert_eq!(r.state.peak, 0.);
        }
    }
}

#[test]
fn listening_and_window_closure_do_not_affect_the_program_bus() {
    let mut reference = active();
    let mut r = active();
    for tick in 0..80 {
        match tick {
            10 => {
                r.act(Action::Listen(Some(2)));
            }
            15 => {
                r.handle(Event::Host(Environment { phones: 0, ..r.env }));
            }
            20 => {
                r.handle(Event::Host(Environment { phones: 1, ..r.env }));
            }
            30 => {
                r.act(Action::Listen(Some(1)));
            }
            40 => {
                r.act(Action::Window(false));
            }
            50 => {
                r.act(Action::Listen(Some(1)));
            }
            60 => {
                r.act(Action::Window(true));
            }
            _ => {}
        }
        assert_eq!(
            r.state.monitor.is_some(),
            (10..15).contains(&tick) || (30..40).contains(&tick)
        );
        r.reconcile();
        r.audio(true).unwrap();
        reference.audio(true).unwrap();
        assert_eq!(r.last_program, reference.last_program);
        assert_eq!(r.state.peak, reference.state.peak);
        assert_eq!(r.state.contributors(), reference.state.contributors());
        assert_eq!(r.state.consumers, 1);
        for (a, b) in r.session.meters().zip(reference.session.meters()) {
            assert_eq!((a.weight, a.lag, a.role), (b.weight, b.lag, b.role));
        }
    }
}

#[test]
fn on_demand_warm_handoff_and_device_retirement() {
    let mut r = active();
    for _ in 0..16 {
        r.audio(true).unwrap();
    }
    let token = r.live[&1].token;
    let counter = r.live[&1].counter;
    for n in [2, 1] {
        r.handle(Event::Host(Environment {
            demand: Some((n, 7)),
            ..r.env
        }));
        r.reconcile();
        assert_eq!(r.live[&1].token, token);
        assert!(r.state.peak > 0.);
    }
    r.act(Action::Warm(true));
    r.handle(Event::Host(Environment {
        demand: Some((0, 7)),
        ..r.env
    }));
    r.reconcile();
    assert_eq!(r.state.state, RunState::Warm);
    for _ in 0..16 {
        r.audio(true).unwrap();
        assert_eq!(r.state.peak, 0.);
    }
    assert!(r.live[&1].counter > counter);
    r.handle(Event::Host(Environment {
        demand: Some((1, 8)),
        ..r.env
    }));
    r.reconcile();
    assert_eq!(r.live[&1].token, token);
    assert_eq!(r.state.contributors(), 0);
    r.act(Action::Warm(false));
    r.act(Action::Change(
        1,
        DevicePref {
            include: Some(false),
            ..Default::default()
        },
    ));
    r.reconcile();
    assert!(!r.live.contains_key(&1));
    let mut list = demo_inventory();
    list.remove(0);
    r.inventory(list);
    r.inventory(demo_inventory());
    r.reconcile();
    assert!(!r.live.contains_key(&1));
    r.handle(Event::Host(Environment {
        demand: Some((0, 8)),
        ..r.env
    }));
    r.reconcile();
    assert!(r.live.is_empty());
    assert_eq!(r.state.state, RunState::Standby);
}

#[test]
fn sleep_and_revocation_never_unlock_an_area() {
    let mut r = active();
    r.act(Action::Lock(Some(2)));
    for (epoch, suspended, permission) in [(2, true, 1), (3, false, -1), (3, false, 1)] {
        r.handle(Event::Host(Environment {
            lifecycle: (epoch, suspended),
            access: permission,
            ..r.env
        }));
        r.reconcile();
        if suspended || permission != 1 {
            assert!(r.live.is_empty());
        } else {
            for _ in 0..10 {
                r.audio(true).unwrap();
            }
            assert_eq!(r.state.contributors(), 1);
            assert_eq!(r.state.devices[3].meter.weight, 1.);
        }
        assert_eq!(r.state.prefs.locked, Some(2));
    }
}

#[test]
fn compare_modes_without_restarting_devices() {
    let mut r = active();
    let t = r.live[&1].token;
    for single in [false, true, false] {
        r.act(Action::SingleSource(single));
        r.reconcile();
        for _ in 0..30 {
            r.audio(true).unwrap();
        }
        assert_eq!(r.live[&1].token, t);
        assert_eq!(r.state.capturing(), 4);
        assert_eq!(r.state.contributors() == 1, single);
    }
}

#[test]
fn locking_preserves_only_the_running_meeting_and_existing_inputs() {
    let mut r = active();
    let saved = r.live[&1].token;
    r.act(Action::Listen(Some(1)));
    r.handle(Event::Host(Environment {
        console: 1,
        ..r.env
    }));
    r.reconcile();
    assert_eq!(r.state.monitor, None);
    assert_eq!(r.live[&1].token, saved);
    let mut inventory = demo_inventory();
    inventory.pop();
    r.inventory(inventory);
    r.reconcile();
    r.inventory(demo_inventory());
    r.reconcile();
    assert_eq!(r.live.len(), 3);
    r.handle(Event::Host(Environment {
        demand: Some((1, 8)),
        ..r.env
    }));
    r.reconcile();
    assert!(r.live.is_empty());
    r.handle(Event::Host(Environment {
        console: 0,
        ..r.env
    }));
    r.reconcile();
    assert_eq!(r.live.len(), 4);
    assert_ne!(r.live[&1].token, saved);
    r.handle(Event::Host(Environment {
        console: 2,
        ..r.env
    }));
    r.reconcile();
    assert!(r.live.is_empty());
}

#[test]
fn a_locked_screen_cannot_start_or_retain_prewarming() {
    let mut r = active();
    r.act(Action::Warm(true));
    r.handle(Event::Host(Environment {
        demand: Some((0, 7)),
        ..r.env
    }));
    r.reconcile();
    assert_eq!(r.state.state, RunState::Warm);
    r.handle(Event::Host(Environment {
        console: 1,
        ..r.env
    }));
    r.reconcile();
    assert!(r.live.is_empty());
    r.handle(Event::Host(Environment {
        demand: Some((1, 8)),
        ..r.env
    }));
    r.reconcile();
    assert!(r.live.is_empty());
}

#[test]
fn demo_never_starts_physical_io() {
    let mut r = Runtime::new(true);
    r.handle(Event::Host(Environment {
        access: 1,
        demand: Some((1, 2)),
        phones: 1,
        ..Default::default()
    }));
    r.inventory(demo_inventory());
    r.reconcile();
    for _ in 0..40 {
        r.audio(true).unwrap();
    }
    assert_eq!(r.live.len(), 4);
    assert!(r.live.values().all(|s| s.input.is_none()));
    assert!(r.state.contributors() >= 2);
    assert!(r.outlet.is_none());
    r.act(Action::Listen(Some(1)));
    assert_eq!(r.state.monitor, Some(1));
    r.act(Action::Window(false));
    assert_eq!(r.state.monitor, None);
    assert_eq!(r.state.consumers, 1);
    r.act(Action::Mute(true));
    r.reconcile();
    assert!(r.live.is_empty());
    assert_eq!(r.state.state, RunState::Muted);
}

#[cfg(all(feature = "visual-test", debug_assertions))]
#[test]
fn console_clicks_publish_settings_and_guard_prewarming() {
    use gpui::{Modifiers, TestAppContext, VisualTestContext, px, size};
    let mut r = active();
    let (commands, rx) = unbounded();
    let latest = Arc::new(RwLock::new(r.state.clone()));
    let hub = Hub {
        commands,
        latch: Default::default(),
        latest: latest.clone(),
        stop: Default::default(),
        demo: true,
    };
    let mut app = TestAppContext::single();
    let (_, cx) = app.add_window_view(|_, _| crate::ui::Console::new(hub, false));
    cx.simulate_resize(size(px(928.), px(616.)));
    cx.run_until_parked();
    let click = |cx: &mut VisualTestContext, id: &'static str| {
        let position = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("no button {id}"))
            .center();
        cx.simulate_mouse_move(position, None, Modifiers::none());
        cx.simulate_click(position, Modifiers::none());
        cx.run_until_parked();
    };
    let apply = |cx: &mut VisualTestContext, r: &mut Runtime| {
        let cmd = rx.try_recv().expect("button did not send its command");
        assert!(r.act(cmd));
        assert!(rx.is_empty());
        r.reconcile();
        *latest.write().unwrap() = r.state.clone();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    click(cx, "toggle");
    apply(cx, &mut r);
    assert_eq!(r.state.devices[0].config.include, Some(false));
    assert_eq!(r.state.capturing(), 3);
    click(cx, "auto");
    apply(cx, &mut r);
    assert_eq!(r.state.devices[0].config.include, None);
    assert_eq!(r.state.capturing(), 4);
    click(cx, "plus");
    apply(cx, &mut r);
    assert_eq!(r.state.devices[0].config.gain, 1);
    click(cx, "lock");
    apply(cx, &mut r);
    assert_eq!(r.state.prefs.locked, Some(1));
    click(cx, "unlock-area");
    apply(cx, &mut r);
    assert_eq!(r.state.prefs.locked, None);
    click(cx, "monitor");
    apply(cx, &mut r);
    assert_eq!(r.state.monitor, Some(1));
    click(cx, "warm");
    assert!(rx.is_empty(), "one click cannot keep a microphone open");
    click(cx, "warm");
    apply(cx, &mut r);
    assert!(r.state.prefs.warm);
    click(cx, "mute");
    apply(cx, &mut r);
    assert_eq!(r.state.capturing(), 0);
    assert!(r.state.monitor.is_none());
    click(cx, "voice");
    apply(cx, &mut r);
    for control in ["strict", "natural", "enroll", "forget"] {
        click(cx, control);
        assert!(rx.is_empty(), "demo must not dispatch {control}");
    }
}
