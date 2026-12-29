//! One owner of device lifetimes. No GUI handles or file I/O in capture callbacks.
use crate::{
    native,
    state::*,
    voice::{Job, SUPPORTED, VoiceSession},
};
use anyhow::Result;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use micmesh_capture::{DeviceInfo, Input, elapsed_samples};
use micmesh_core::{
    Frame, HOP, RATE,
    array::{Id, Meter},
};
use micmesh_engine::{
    Session, StreamToken,
    policy::{Demand, Policy, RunState, Transport},
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct Hub {
    commands: Sender<Action>,
    // Serialize the app-side emergency latch with command publication.
    // The AudioUnit callback only reads an atomic and never takes this lock.
    latch: Arc<Mutex<()>>,
    latest: Arc<RwLock<Status>>,
    stop: Arc<AtomicBool>,
    demo: bool,
}
impl Hub {
    pub fn send(&self, cmd: Action) {
        let _guard = self.latch.lock().unwrap_or_else(|e| e.into_inner());
        if !self.demo && cmd.interrupts_audio() {
            native::emergency(true);
        }
        let _ = self.commands.send(cmd);
    }
    pub fn status(&self) -> Status {
        self.latest
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn start(demo: bool) -> (Self, thread::JoinHandle<()>) {
        let (tx, rx) = unbounded();
        let hub = Self {
            commands: tx,
            latch: Default::default(),
            latest: Default::default(),
            stop: Default::default(),
            demo,
        };
        let (latest, stop, latch) = (hub.latest.clone(), hub.stop.clone(), hub.latch.clone());
        let worker = thread::spawn(move || {
            let result =
                std::panic::catch_unwind(|| Runtime::new(demo).run(rx, &latest, &stop, &latch));
            stop.store(true, Ordering::Release);
            if result.is_err() {
                if !demo {
                    native::emergency(true);
                }
                if let Ok(mut s) = latest.write() {
                    s.issue = Some("音频引擎已停止，请重启应用".into());
                    s.connected = false;
                    s.prefs.muted = true;
                }
            }
        });
        (hub, worker)
    }
}

#[derive(Clone, Copy, Default)]
struct Environment {
    access: i32,
    console: i32,
    demand: Option<(usize, u64)>,
    lifecycle: (u64, bool),
    phones: u32,
}
enum Event {
    Host(Environment),
    Devices(Vec<DeviceInfo>),
    Opened(Id, u64, Result<Input>),
    SaveFailed,
}

fn demo_inventory() -> Vec<DeviceInfo> {
    [
        "MacBook 内置麦克风",
        "USB 桌面麦",
        "显示器麦克风",
        "客厅摄像头",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, name)| DeviceInfo {
        id: format!("demo:{i}"),
        uid: format!("demo:{i}"),
        name: name.into(),
        kind: if i == 0 {
            Transport::BuiltIn
        } else {
            Transport::Usb
        },
    })
    .collect()
}

fn watch(stop: Arc<AtomicBool>, events: Sender<Event>) {
    let devices = events.clone();
    let stop_scan = stop.clone();
    thread::spawn(move || {
        while !stop_scan.load(Ordering::Acquire) {
            if let Ok(mut list) = micmesh_capture::inputs() {
                for d in &mut list {
                    d.kind = native::transport(&d.uid);
                }
                list.retain(|d| d.kind != Transport::Own);
                list.sort_by(|a, b| a.uid.cmp(&b.uid));
                list.dedup_by(|a, b| a.uid == b.uid);
                if devices.send(Event::Devices(list)).is_err() {
                    break;
                }
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
    thread::spawn(move || {
        let mut env = Environment::default();
        let mut last = Instant::now() - Duration::from_secs(1);
        while !stop.load(Ordering::Acquire) {
            if last.elapsed() >= Duration::from_millis(200) {
                env.console = native::console_state();
                env.access = native::access();
                env.phones = native::headphones();
                last = Instant::now();
            }
            env.lifecycle = native::lifecycle();
            env.demand = native::demand();
            if events.send(Event::Host(env)).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(if env.demand.is_some() {
                12
            } else {
                250
            }));
        }
    });
}

struct Opening {
    attempt: u64,
    cancelled: Arc<AtomicBool>,
}
impl Drop for Opening {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

struct Source {
    input: Option<Input>,
    token: StreamToken,
    last: Instant,
    counter: u64,
}

struct Runtime {
    state: Status,
    #[cfg(test)]
    last_program: Frame,
    env: Environment,
    policy: Policy,
    session: Session,
    worker: VoiceSession,
    live: BTreeMap<Id, Source>,
    opening: BTreeMap<Id, Opening>,
    retry: BTreeMap<Id, Instant>,
    ids: BTreeMap<String, Id>,
    events: Sender<Event>,
    queue: Receiver<Event>,
    origin: Instant,
    at: Option<i64>,
    reset_latch: bool,
    save_thread: Option<thread::JoinHandle<()>>,
    next_attempt: u64,
    outlet: Option<native::Feed>,
    headphones: Option<native::Feed>,
    failed_until: Instant,
    spectrum: Spectrum,
    visible: bool,
    save: Sender<Prefs>,
    disk: Option<Prefs>,
    stale_host: Instant,
    locked_session: Option<u64>,
    enrolling_since: Option<Instant>,
}

impl Runtime {
    fn new(demo: bool) -> Self {
        let (events, queue) = unbounded();
        let (save, rx) = bounded::<Prefs>(1);
        let mut issue = None;
        let mut save_thread = None;
        let prefs = if demo {
            Prefs {
                enabled: true,
                ..Default::default()
            }
        } else {
            let tx = events.clone();
            save_thread = Some(thread::spawn(move || {
                while let Ok(p) = rx.recv() {
                    if p.save().is_err() {
                        let _ = tx.send(Event::SaveFailed);
                    }
                }
            }));
            Prefs::load().unwrap_or_else(|_| {
                issue = Some("无法读取配置，已停用收音".into());
                Prefs::default()
            })
        };
        let mut voice = VoiceSession::default();
        let mut state = Status {
            prefs,
            demo,
            issue,
            ..Default::default()
        };
        if state.prefs.voice != Voice::Off {
            voice.control(Some(Job::Load), &mut state);
        }
        let disk = Some(state.prefs.clone());
        let now = Instant::now();
        Self {
            state,
            #[cfg(test)]
            last_program: [0.; HOP],
            env: Environment::default(),
            policy: Policy::default(),
            session: Session::default(),
            worker: voice,
            live: BTreeMap::new(),
            opening: BTreeMap::new(),
            retry: BTreeMap::new(),
            ids: BTreeMap::new(),
            events,
            queue,
            origin: now,
            at: None,
            reset_latch: true,
            save_thread,
            next_attempt: 0,
            outlet: None,
            headphones: None,
            failed_until: now,
            spectrum: Spectrum::new(),
            visible: demo,
            save,
            disk,
            stale_host: now,
            locked_session: None,
            enrolling_since: None,
        }
    }

    fn inventory(&mut self, list: Vec<DeviceInfo>) {
        let mut next = Vec::new();
        for (i, d) in list.into_iter().enumerate() {
            let new_id = self.ids.len() as Id + 1;
            let key = *self.ids.entry(d.uid.clone()).or_insert(new_id);
            let config = self
                .state
                .prefs
                .devices
                .get(&d.uid)
                .copied()
                .unwrap_or_else(|| DevicePref {
                    area: if self.state.demo {
                        if i < 3 { 1 } else { 2 }
                    } else {
                        0
                    },
                    ..Default::default()
                });
            if let Some(previous) = self
                .state
                .devices
                .iter()
                .find(|v| v.key == key && v.kind == d.kind)
            {
                let mut v = previous.clone();
                v.name = d.name;
                v.config = config;
                next.push(v);
            } else {
                next.push(Device {
                    key,
                    id: d.id,
                    uid: d.uid,
                    name: d.name,
                    kind: d.kind,
                    config,
                    meter: Meter {
                        id: key,
                        dbfs: -120.,
                        ..Default::default()
                    },
                    bins: [0.; 32],
                    ppm: 0.,
                    open: false,
                    failed: false,
                });
            }
        }
        self.state.devices = next;
    }

    fn stop_monitor(&mut self) {
        self.headphones = None;
        self.state.monitor = None;
    }
    fn boundary(&mut self) {
        self.outlet = None;
        self.state.connected = false;
        self.state.verified = false;
        self.state.peak = 0.;
        #[cfg(test)]
        {
            self.last_program = [0.; HOP];
        }
        self.reset_latch = true;
        self.opening.clear();
        self.at = None;
        self.session.boundary(elapsed_samples(self.origin));
        self.worker.flush();
        for d in &mut self.state.devices {
            d.bins.fill(0.);
            d.meter = Meter {
                id: d.key,
                dbfs: -120.,
                ..Default::default()
            };
        }
    }
    fn revoke(&mut self) {
        self.locked_session = None;
        self.stop_monitor();
        self.boundary();
        // Keep the session's generation counter and the selected area.
        for source in std::mem::take(&mut self.live).into_values() {
            self.session.disconnect(source.token);
        }
        if self.state.enrollment.take().is_some() {
            let next = (self.state.prefs.voice != Voice::Off).then_some(Job::Load);
            self.worker.control(next, &mut self.state);
        }
    }
    fn retire(&mut self, id: Id) {
        self.opening.remove(&id);
        if let Some(s) = self.live.remove(&id) {
            self.session.disconnect(s.token);
            self.worker.flush();
            if self.state.monitor == Some(id) {
                self.stop_monitor();
            }
        }
    }
    fn handle(&mut self, event: Event) {
        match event {
            Event::Devices(d) => self.inventory(d),
            Event::SaveFailed => self.state.issue = Some("设置未能保存".into()),
            Event::Host(env) => {
                self.stale_host = Instant::now();
                if env.console == 1 && self.env.console == 0 {
                    self.stop_monitor();
                    self.opening.clear();
                    self.locked_session = self.env.demand.and_then(|(n, generation)| {
                        (n > 0 && self.policy.state().program() && !self.live.is_empty())
                            .then_some(generation)
                    });
                }
                if env.console != 1
                    || env
                        .demand
                        .is_none_or(|(n, g)| n == 0 || Some(g) != self.locked_session)
                {
                    self.locked_session = None;
                }
                if env.lifecycle != self.env.lifecycle
                    || (env.console == 2 && self.env.console != 2)
                {
                    self.revoke();
                } else if env.demand.map(|x| x.1) != self.env.demand.map(|x| x.1)
                    && self.policy.state().program()
                {
                    self.boundary();
                }
                if env.phones != self.env.phones {
                    self.stop_monitor();
                }
                self.state.access = env.access;
                self.state.driver = env.demand.is_some();
                self.state.consumers = env.demand.map_or(0, |x| x.0);
                self.state.phones = env.phones > 0;
                self.env = env;
            }
            Event::Opened(id, attempt, opened) => {
                if self.opening.get(&id).map(|o| o.attempt) != Some(attempt) {
                    return;
                }
                self.opening.remove(&id);
                if !self.policy.state().capture()
                    || self.state.prefs.muted
                    || !self.state.prefs.enabled
                    || self.env.lifecycle.1
                    || self.env.console != 0
                    || self.env.access != 1
                {
                    return;
                }
                let Some(device) = self
                    .state
                    .devices
                    .iter()
                    .find(|d| d.key == id && d.allowed())
                else {
                    return;
                };
                let result = opened.and_then(|input| {
                    let token = self
                        .session
                        .connect(id, input.rate(), device.config.settings())?;
                    Ok(Source {
                        input: Some(input),
                        token,
                        last: Instant::now(),
                        counter: 0,
                    })
                });
                match result {
                    Ok(source) => {
                        self.retry.remove(&id);
                        self.live.insert(id, source);
                    }
                    Err(_) => {
                        self.retry
                            .insert(id, Instant::now() + Duration::from_secs(5));
                    }
                }
            }
        }
    }

    fn act(&mut self, command: Action) -> bool {
        self.reset_latch |= command.interrupts_audio();
        if matches!(command, Action::Mute(true) | Action::Enable(false)) {
            // Even if an unmute is already queued, never carry an old
            // stream, monitor, or enrollment across this command.
            self.revoke();
        }
        match command {
            Action::Quit => return false,
            Action::Enable(enabled) => self.state.prefs.enabled = enabled,
            Action::Mute(v) => self.state.prefs.muted = v,
            Action::Warm(v) => self.state.prefs.warm = v,
            Action::SingleSource(single) => {
                if self.state.prefs.single_source != single {
                    self.state.prefs.single_source = single;
                    self.session.set_fusion(!single);
                    self.worker.flush();
                    self.state.verified = false;
                }
            }
            Action::Window(visible) => {
                self.visible = visible;
                if !visible {
                    self.stop_monitor();
                }
            }
            Action::Change(id, config) => {
                if let Some(d) = self.state.devices.iter_mut().find(|d| d.key == id) {
                    let changed = d.config.area != config.area;
                    d.config = config;
                    self.state.prefs.devices.insert(d.uid.clone(), config);
                    self.session.update(id, config.settings());
                    if changed || !d.allowed() {
                        self.boundary();
                    }
                }
            }
            Action::Lock(area) => {
                self.state.prefs.locked = area;
                self.session.lock_area(area);
                self.boundary();
            }
            Action::Listen(id) => {
                self.stop_monitor();
                if let Some(id) = id
                    && self.visible
                    && self.env.console == 0
                    && self.state.enrollment.is_none()
                    && !self.state.prefs.muted
                    && self.state.prefs.enabled
                    && self.state.phones
                    && self
                        .state
                        .devices
                        .iter()
                        .any(|d| d.key == id && d.allowed())
                {
                    if !self.state.demo {
                        match native::Feed::open(self.env.phones, 0) {
                            Ok(feed) => self.headphones = Some(feed),
                            Err(_) => {
                                self.state.issue = Some("耳机不可用，未启动试听".into());
                                return true;
                            }
                        }
                    }
                    self.state.monitor = Some(id);
                }
            }
            Action::Voice(mode) => {
                if !self.state.demo {
                    self.state.prefs.voice = mode;
                    self.state.issue = None;
                    self.worker
                        .control((mode != Voice::Off).then_some(Job::Load), &mut self.state);
                    self.boundary();
                }
            }
            Action::Enroll => {
                if !self.state.demo
                    && SUPPORTED
                    && self.env.console == 0
                    && self.state.access == 1
                    && self.state.prefs.enabled
                    && !self.state.prefs.muted
                {
                    self.stop_monitor();
                    self.state.issue = None;
                    self.state.enrollment = Some(0);
                    self.enrolling_since = Some(Instant::now());
                    self.worker.control(None, &mut self.state);
                    self.boundary();
                }
            }
            Action::Cancel | Action::Forget => {
                if !self.state.demo {
                    let forget = matches!(command, Action::Forget);
                    self.state.enrollment = None;
                    if forget {
                        self.state.prefs.muted = true;
                        self.state.prefs.voice = Voice::Off;
                    }
                    let next = if forget {
                        Some(Job::Forget)
                    } else if self.state.prefs.voice != Voice::Off {
                        Some(Job::Load)
                    } else {
                        None
                    };
                    self.worker.control(next, &mut self.state);
                    self.boundary();
                }
            }
            Action::ResetError => self.state.issue = None,
        }
        true
    }

    fn reconcile(&mut self) {
        let mut demand = Demand {
            running: self.state.prefs.enabled,
            permission: self.state.access == 1,
            clients: self.state.consumers,
            muted: self.state.prefs.muted,
            warm: self.state.prefs.warm,
            listen: self.state.monitor.is_some(),
            enroll: self.state.enrollment.is_some(),
            suspended: self.env.lifecycle.1
                || self.env.console == 2
                || (self.env.console == 1 && self.locked_session.is_none())
                || (!self.state.demo && self.stale_host.elapsed() > Duration::from_secs(2)),
            strict: self.state.prefs.voice == Voice::Strict,
        };
        if !demand.state().capture() {
            self.stop_monitor();
            if self.state.enrollment.take().is_some() {
                self.worker.control(None, &mut self.state);
            }
            demand.enroll = false;
        }
        if self.policy.update(demand) {
            self.boundary();
            self.state.state = self.policy.state();
        }
        let mode = self.policy.state();
        let required = |d: &Device| {
            mode.capture()
                && d.allowed()
                && (mode != RunState::Monitor || self.state.monitor == Some(d.key))
        };
        let mut remove = Vec::new();
        for (&id, source) in &self.live {
            if !self
                .state
                .devices
                .iter()
                .any(|d| d.key == id && required(d))
            {
                remove.push(id);
            } else if source.input.as_ref().is_some_and(|input| {
                input.failed() || source.last.elapsed() > Duration::from_secs(2)
            }) {
                self.retry
                    .insert(id, Instant::now() + Duration::from_secs(2));
                remove.push(id);
            }
        }
        self.opening.retain(|id, _| {
            self.state
                .devices
                .iter()
                .any(|d| d.key == *id && required(d))
        });
        for id in remove {
            self.retire(id);
        }
        for d in &mut self.state.devices {
            let id = d.key;
            d.open = self.live.contains_key(&id);
            d.failed = self
                .retry
                .get(&id)
                .is_some_and(|until| *until > Instant::now());
            if !d.open {
                d.bins.fill(0.);
                d.ppm = 0.;
                d.meter = Meter {
                    id,
                    dbfs: -120.,
                    ..Default::default()
                };
            }
            if d.open
                || d.failed
                || !mode.capture()
                || self.env.console != 0
                || !d.allowed()
                || self.opening.contains_key(&id)
                || (mode == RunState::Monitor && self.state.monitor != Some(id))
            {
                continue;
            }
            if self.state.demo {
                let token = self.session.connect(id, RATE, d.config.settings()).unwrap();
                self.live.insert(
                    id,
                    Source {
                        token,
                        input: None,
                        last: Instant::now(),
                        counter: 0,
                    },
                );
                d.open = true;
            } else {
                self.next_attempt += 1;
                let attempt = self.next_attempt;
                let uid = d.id.clone();
                let epoch = self.origin;
                let events = self.events.clone();
                let cancelled = Arc::new(AtomicBool::new(false));
                let lifecycle = self.env.lifecycle;
                self.opening.insert(
                    id,
                    Opening {
                        attempt,
                        cancelled: cancelled.clone(),
                    },
                );
                thread::spawn(move || {
                    // Core Audio may block on a wireless endpoint. Keep the
                    // fast devices running and revalidate after negotiation.
                    let input = Input::open(&uid, epoch).and_then(|input| {
                        anyhow::ensure!(
                            !cancelled.load(Ordering::Acquire)
                                && native::console_state() == 0
                                && native::access() == 1
                                && native::lifecycle() == lifecycle,
                            "收音请求已结束"
                        );
                        input.start()?;
                        Ok(input)
                    });
                    if !cancelled.load(Ordering::Acquire) {
                        let _ = events.send(Event::Opened(id, attempt, input));
                    }
                });
            }
        }
        if mode.program()
            && !self.state.demo
            && self.outlet.is_none()
            && Instant::now() >= self.failed_until
        {
            match native::Feed::open(0, self.env.demand.map_or(0, |d| d.1)) {
                Ok(feed) => {
                    self.outlet = Some(feed);
                }
                Err(_) => self.failed_until = Instant::now() + Duration::from_secs(2),
            }
        }
        self.state.connected = mode.program() && (self.state.demo || self.outlet.is_some());
    }

    fn audio(&mut self, meters: bool) -> Result<()> {
        let mode = self.policy.state();
        if !mode.capture() {
            return Ok(());
        }
        let now = elapsed_samples(self.origin);
        for source in self.live.values_mut() {
            if let Some(input) = &source.input {
                if input.pump(&mut self.session, source.token)? > 0 {
                    source.last = Instant::now();
                }
            } else {
                let lead = if self.at.is_none() { 0 } else { 3 };
                for extra in lead..4 {
                    let idx = source.counter;
                    let id = source.token.id;
                    let block: Frame = std::array::from_fn(|j| {
                        let pos = idx + j as u64;
                        let lag = [0., 13., -7., 21.][id as usize - 1];
                        let time = (pos as f64 - lag) / RATE as f64;
                        let env = 0.61 + 0.39 * (time * 6.).sin().abs() as f32;
                        let noise = |n: u64| {
                            let h = n.wrapping_mul(0x9e3779b97f4a7c15);
                            let h = (h ^ (h >> 23)).wrapping_mul(0x85ebca6b);
                            ((h ^ (h >> 20)) as i32) as f32 / 2147483648.
                        };
                        let shared = noise((pos as f64 - lag + 60.) as u64);
                        let voice = ((time * 1103.).sin() * 0.09 + (time * 2517.).sin() * 0.04)
                            as f32
                            + shared * 0.11;
                        if id == 4 {
                            0.005 * noise(pos)
                        } else {
                            env * voice
                                + noise(pos.wrapping_add(981132 * id)) * 0.044
                                + if id == 2 {
                                    (time * 470.).sin() as f32 * 0.042
                                } else {
                                    0.
                                }
                        }
                    });
                    self.session.feed(
                        source.token,
                        idx,
                        self.at.unwrap_or(now) + HOP as i64 * extra,
                        &block,
                    )?;
                    source.counter += HOP as u64;
                }
            }
        }
        if self.at.is_none() {
            self.at = self.session.earliest();
        }
        let Some(at) = self.at else { return Ok(()) };
        if !self.state.demo && now < at + HOP as i64 * 3 {
            return Ok(());
        }
        if !self.state.demo && now > at + HOP as i64 * 15 {
            self.boundary();
            return Ok(());
        }
        self.at = Some(at + HOP as i64);
        let mix = self.session.tick(at)?;
        if let Some(id) = self.state.monitor
            && let Some(feed) = &mut self.headphones
        {
            let mut pcm = self.session.monitor(id).copied().unwrap_or([0.; HOP]);
            let gain = self
                .state
                .devices
                .iter()
                .find(|d| d.key == id)
                .map_or(0., |d| d.config.gain as f32);
            for x in &mut pcm {
                *x = (*x * 0.35 * 10f32.powf(gain / 20.)).clamp(-1., 1.);
            }
            if feed.send(&pcm).is_err() {
                self.stop_monitor();
                self.state.issue = Some("耳机连接已改变，试听已停止".into());
            }
        }
        if let Some(output) = mix {
            #[cfg(feature = "visual-test")]
            if mode.program() {
                self.state.program_ticks += 1;
            }
            let pcm = if mode == RunState::Enroll {
                self.worker.register(output, &mut self.state);
                [0.; HOP]
            } else if mode.program() {
                self.worker
                    .program(output, &mut self.state, &mut self.session)
            } else {
                [0.; HOP]
            };
            #[cfg(test)]
            {
                self.last_program = pcm;
            }
            self.state.peak = pcm.iter().fold(0f32, |p, x| p.max(x.abs()));
            if let Some(feed) = &mut self.outlet
                && feed.send(&pcm).is_err()
            {
                self.state.connected = false;
                self.boundary();
                self.failed_until = Instant::now() + Duration::from_millis(500);
                return Ok(());
            }
        }
        if meters {
            for meter in self.session.meters() {
                if let Some(d) = self.state.devices.iter_mut().find(|d| d.key == meter.id) {
                    d.meter = meter;
                    d.ppm = self.session.ppm(d.key).unwrap_or(0.);
                    if self.visible {
                        d.bins = self
                            .session
                            .monitor(d.key)
                            .map_or([0.; 32], |frame| self.spectrum.measure(frame));
                    }
                }
            }
        }
        Ok(())
    }

    fn run(
        mut self,
        commands: Receiver<Action>,
        latest: &RwLock<Status>,
        stop: &Arc<AtomicBool>,
        latch: &Mutex<()>,
    ) {
        if self.state.demo {
            self.env = Environment {
                access: 1,
                console: 0,
                demand: Some((2, 1)),
                lifecycle: (0, false),
                phones: 1,
            };
            self.handle(Event::Host(self.env));
            self.inventory(demo_inventory());
        } else {
            watch(stop.clone(), self.events.clone());
        }
        self.session.lock_area(self.state.prefs.locked);
        self.session.set_fusion(!self.state.prefs.single_source);
        let mut next = Instant::now();
        let mut publish = next;
        loop {
            let mut dirty = false;
            while let Ok(cmd) = commands.try_recv() {
                dirty = true;
                if !self.act(cmd) {
                    self.revoke();
                    if let Some(io) = self.save_thread.take() {
                        if self.disk.as_ref() != Some(&self.state.prefs) {
                            let _ = self.save.send(self.state.prefs.clone());
                        }
                        drop(self.save);
                        let _ = io.join();
                    }
                    return;
                }
            }
            for _ in 0..128 {
                if let Ok(event) = self.queue.try_recv() {
                    self.handle(event);
                } else {
                    break;
                }
            }
            self.worker.receive(&mut self.state, &mut self.session);
            if self.state.enrollment.is_some()
                && self
                    .enrolling_since
                    .is_some_and(|time| time.elapsed() > Duration::from_secs(20))
            {
                self.act(Action::Cancel);
                self.state.issue = Some("录入超时，请确认输入可用".into());
            }
            self.reconcile();
            if self.reset_latch
                && !self.state.demo
                && let Ok(_guard) = latch.try_lock()
                && commands.is_empty()
            {
                native::emergency(
                    !self.policy.state().capture() || self.state.state == RunState::Enroll,
                );
                self.reset_latch = false;
            }
            let show = dirty || Instant::now() >= publish;
            if let Err(e) = self.audio(show) {
                self.state.issue = Some(e.to_string());
                self.boundary();
            }
            if !self.state.demo
                && self.disk.as_ref() != Some(&self.state.prefs)
                && self.save.try_send(self.state.prefs.clone()).is_ok()
            {
                self.disk = Some(self.state.prefs.clone());
            }
            if show {
                if let Ok(mut dest) = latest.try_write() {
                    *dest = self.state.clone();
                }
                publish =
                    Instant::now() + Duration::from_millis(if self.visible { 50 } else { 200 });
            }
            let step = if self.policy.state().capture() {
                10
            } else {
                15
            };
            next += Duration::from_millis(step);
            if next.elapsed() > Duration::from_millis(40) {
                next = Instant::now();
            }
            thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    }
}

#[cfg(test)]
mod tests {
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
}
