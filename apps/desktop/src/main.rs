//! AppKit menu bar + GPUI control room. No physical capture on first launch.
#![deny(unsafe_code)]
#[allow(unsafe_code)]
mod native;
mod probe;
mod runtime;
mod state;
mod ui;
mod voice;

use gpui::{
    ActivationPolicy, App, Bounds, QuitMode, TitlebarOptions, WindowBounds, WindowOptions,
    prelude::*, px, size,
};
use runtime::Hub;
use state::Action;
use std::{cell::Cell, path::PathBuf, rc::Rc, time::Duration};

fn open_console(
    cx: &mut App,
    hub: Hub,
    opening: Rc<Cell<bool>>,
    snapshot: Option<PathBuf>,
    voice: bool,
    smoke: bool,
) {
    let hidden = smoke || snapshot.is_some();
    if let Some(window) = cx.windows().first().copied() {
        if !hidden {
            let _ = window.update(cx, |_, win, _| win.activate_window());
        }
        return;
    }
    if opening.replace(true) {
        return;
    }
    let bounds = Bounds::centered(None, size(px(928.), px(616.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("MicMesh".into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(840.), px(560.))),
        show: !hidden,
        focus: !hidden,
        ..Default::default()
    };
    hub.send(Action::Window(true));
    let handle = cx.open_window(options, move |_, cx| {
        cx.new(|_| ui::Console::new(hub, voice))
    });
    cx.spawn(async move |cx| {
        let result = handle.await;
        opening.set(false);
        let window = match result {
            Ok(w) => w,
            Err(e) => {
                eprintln!("Unable to open MicMesh: {e:#}");
                if hidden {
                    std::process::exit(1);
                }
                return;
            }
        };
        if smoke {
            return;
        }
        if hidden {
            #[cfg(feature = "visual-test")]
            {
                cx.background_executor()
                    .timer(Duration::from_millis(650))
                    .await;
                let target = snapshot.unwrap();
                let result = cx
                    .update(|cx| {
                        window.update(cx, |_, window, cx| {
                            cx.notify();
                            window.render_to_image()
                        })
                    })
                    .and_then(|img| img)
                    .and_then(|img| img.save(target).map_err(Into::into));
                if let Err(e) = result {
                    eprintln!("Offscreen rendering failed: {e:#}");
                    std::process::exit(1);
                }
                cx.update(|cx| cx.quit());
            }
        } else {
            cx.update(|cx| {
                cx.activate(true);
                let _ = window.update(cx, |_, window, _| window.activate_window());
            });
        }
    })
    .detach();
}

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    #[cfg(feature = "visual-test")]
    if let [flag, duration] = args.as_slice()
        && flag == "--render-test-stream"
    {
        if let Err(error) = runtime::render_fixture(duration.parse().unwrap_or_default()) {
            eprintln!("Synthetic fixture failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    let simulation_only = native::simulation_only();
    if args == ["--build-info"] {
        println!(
            "MicMesh {} · simulation_only={} · voice={} · native={}",
            env!("CARGO_PKG_VERSION"),
            simulation_only,
            voice::SUPPORTED && !simulation_only,
            std::env::consts::ARCH
        );
        return;
    }
    if !simulation_only && args == ["--probe-pair", "--consent-10s"] {
        if let Err(e) = probe::run() {
            eprintln!("Device probe: {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.iter().any(|a| a.starts_with("--probe")) {
        eprintln!("10 s Bluetooth + Continuity diagnostic requires --probe-pair --consent-10s");
        std::process::exit(2);
    }
    if args == ["--doctor"] {
        if simulation_only {
            println!("Simulation only. Physical I/O disabled.");
            return;
        }
        let status = native::demand();
        println!(
            "HAL {status:?} | microphone authorization {} | confirmed headphone route {} | console {}",
            native::access(),
            native::headphones() != 0,
            native::console_state()
        );
        for d in micmesh_capture::inputs().unwrap_or_default() {
            println!("input transport: {:?}", native::transport(&d.uid));
        }
        return;
    }
    if args.iter().any(|a| a == "--help") {
        println!(
            "MicMesh Desktop  •  --demo (synthetic, no devices)  --doctor (read-only)  --open (show console)"
        );
        return;
    }
    let smoke = args == ["--ui-smoke"];
    let mut snapshot = None;
    let mut values = args.iter();
    while let Some(flag) = values.next() {
        match flag.as_str() {
            "--open" | "--demo" | "--voice-panel" => {}
            "--ui-smoke" if smoke && cfg!(feature = "visual-test") => {}
            "--snapshot" if cfg!(feature = "visual-test") && snapshot.is_none() => {
                let Some(path) = values.next().filter(|s| !s.starts_with("--")) else {
                    eprintln!("Expected a new PNG path");
                    std::process::exit(2);
                };
                let path = PathBuf::from(path);
                if path.exists() || path.extension().and_then(|s| s.to_str()) != Some("png") {
                    eprintln!("Refusing to overwrite snapshot or write a non-PNG");
                    std::process::exit(2);
                }
                snapshot = Some(path);
            }
            _ => {
                eprintln!(
                    "Unsupported arguments. See --help. UI verification requires visual-test."
                );
                std::process::exit(2);
            }
        }
    }
    let hidden = snapshot.is_some() || smoke;
    let demo = simulation_only || hidden || args.iter().any(|a| a == "--demo");
    let voice = args.iter().any(|a| a == "--voice-panel");
    let show = demo || voice || args.iter().any(|a| a == "--open");
    let (hub, thread) = Hub::start(demo);
    let application = gpui_platform::application().with_quit_mode(QuitMode::Explicit);
    let opening = Rc::new(Cell::new(false));
    let reopen = hub.clone();
    let flag = opening.clone();
    if !hidden {
        application.on_reopen(move |cx| {
            open_console(cx, reopen.clone(), flag.clone(), None, false, false)
        });
    }
    let running = hub.clone();
    application.run(move |cx| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let menu = (!hidden).then(|| native::Tray::new(true, !demo));
        let on_close = running.clone();
        cx.on_window_closed(move |cx, _| {
            if cx.windows().is_empty() {
                on_close.send(Action::Window(false));
            }
        })
        .detach();
        let on_quit = running.clone();
        cx.on_app_quit(move |_| {
            on_quit.send(Action::Quit);
            async {}
        })
        .detach();
        #[cfg(feature = "visual-test")]
        if smoke {
            smoke_test(cx, running, opening);
            return;
        }
        if show {
            open_console(cx, running.clone(), opening.clone(), snapshot, voice, false);
        }
        cx.spawn(async move |cx| {
            let mut current = String::new();
            loop {
                let mut visible = false;
                cx.update(|cx| {
                    visible = !cx.windows().is_empty();
                    if visible {
                        cx.refresh_windows();
                    }
                    if let Some(tray) = menu.as_ref() {
                        let status = running.status();
                        let prefs = &status.prefs;
                        let name = if status.demo {
                            "演示模式"
                        } else {
                            status.headline()
                        };
                        let detail = status.detail();
                        let key = format!(
                            "{name}|{detail}|{}|{}|{}|{}",
                            prefs.muted,
                            prefs.enabled,
                            prefs.warm,
                            status.capturing()
                        );
                        if key != current {
                            tray.update(
                                name,
                                &detail,
                                prefs.muted,
                                prefs.warm,
                                prefs.enabled,
                                status.capturing() > 0,
                            );
                            current = key;
                        }
                        match tray.next() {
                            1 if !demo => {
                                if !prefs.enabled && status.access != 1 {
                                    tray.request();
                                }
                                running.send(Action::Enable(!prefs.enabled));
                            }
                            2 => running.send(Action::Mute(!prefs.muted)),
                            3 => running.send(Action::Warm(false)),
                            4 => open_console(
                                cx,
                                running.clone(),
                                opening.clone(),
                                None,
                                false,
                                false,
                            ),
                            5 => {
                                running.send(Action::Quit);
                                cx.quit();
                            }
                            _ => {}
                        }
                    }
                });
                cx.background_executor()
                    .timer(Duration::from_millis(if visible { 50 } else { 100 }))
                    .await;
            }
        })
        .detach();
    });
    hub.send(Action::Quit);
    let _ = thread.join();
}

/// Drive the real AppKit menu offscreen. No global event injection, visible
/// window, tray icon, preferences, permission request or audio endpoint.
#[cfg(feature = "visual-test")]
fn smoke_test(cx: &mut App, hub: Hub, opening: Rc<Cell<bool>>) {
    let tray = native::Tray::new(false, false);
    tray.update("模拟收音", "输入测试", false, false, true, true);
    cx.spawn(async move |cx| {
        let fail = |s: &str| -> ! {
            eprintln!("UI smoke failed: {s}");
            std::process::exit(1)
        };
        let open = |cx: &mut App| {
            if !tray.test_action(4) || tray.next() != 4 {
                fail("menu action");
            }
            open_console(cx, hub.clone(), opening.clone(), None, false, true);
        };
        for _ in 0..3 {
            cx.update(|cx| {
                open(cx);
                open(cx);
            });
            cx.background_executor()
                .timer(Duration::from_millis(520))
                .await;
            let before = hub.status();
            if !before.demo || before.program_ticks == 0 || !before.connected {
                fail("demo session");
            }
            cx.update(|cx| {
                open(cx);
                let windows = cx.windows();
                if windows.len() != 1 {
                    fail("window count");
                }
                if windows[0]
                    .update(cx, |_, win, _| win.remove_window())
                    .is_err()
                {
                    fail("close window");
                }
            });
            cx.background_executor()
                .timer(Duration::from_millis(410))
                .await;
            let after = hub.status();
            if !cx.update(|cx| cx.windows().is_empty())
                || after.program_ticks <= before.program_ticks
                || !after.connected
                || after.consumers != before.consumers
            {
                fail("continuity after close");
            }
            println!(
                "offscreen menu and window OK | program ticks {} -> {}",
                before.program_ticks, after.program_ticks
            );
        }
        if !tray.test_action(5) || tray.next() != 5 {
            fail("quit action");
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}
