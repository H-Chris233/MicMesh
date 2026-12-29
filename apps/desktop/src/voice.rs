//! The model never runs on the device or UI threads.
use crossbeam_channel::{Receiver, Sender, unbounded};
use micmesh_engine::verification::{Request, STRICT_MATCH, Ticket};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

pub const SUPPORTED: bool = cfg!(feature = "voice");

pub enum Job {
    Load,
    Forget,
    Unload,
    Enroll(Vec<f32>),
    Compare(Request),
}
#[cfg_attr(
    not(feature = "voice"),
    expect(dead_code, reason = "only inference produces matches and enrollments")
)]
pub enum Reply {
    Loaded(bool),
    Error(String),
    Matched(Ticket, f32),
    Enrolled,
    Deleted,
}

pub struct Worker {
    tx: Option<Sender<(u64, Job)>>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub rx: Receiver<(u64, Reply)>,
    revision: Arc<AtomicU64>,
}

impl Worker {
    pub fn new() -> Self {
        let (tx, jobs) = unbounded::<(u64, Job)>();
        let (ret, rx) = unbounded();
        let revision = Arc::new(AtomicU64::new(0));
        let active = revision.clone();
        let thread = std::thread::spawn(move || {
            let mut model = Model::default();
            while let Ok((rev, job)) = jobs.recv() {
                // Explicit deletion remains ordered even if another command
                // invalidates outstanding recognition results.
                if !matches!(job, Job::Forget) && active.load(Ordering::Acquire) != rev {
                    continue;
                }
                let result = match job {
                    Job::Unload => {
                        model = Model::default();
                        continue;
                    }
                    Job::Forget => {
                        model = Model::default();
                        crate::native::store_secret(&[]).map(|_| Reply::Deleted)
                    }
                    other => model.execute(other, &active, rev),
                }
                .unwrap_or_else(|e| Reply::Error(e.to_string()));
                if ret.send((rev, result)).is_err() {
                    break;
                }
            }
        });
        Self {
            tx: Some(tx),
            thread: Some(thread),
            rx,
            revision,
        }
    }
    pub fn reset(&self, rev: u64) {
        self.revision.store(rev, Ordering::Release);
    }
    pub fn send(&self, job: Job) -> bool {
        // Keep buffers bounded under a slow model. Control messages carry
        // no audio and an explicit deletion must never be crowded out.
        let Some(tx) = &self.tx else {
            return false;
        };
        if matches!(&job, Job::Compare(_) | Job::Enroll(_)) && tx.len() >= 8 {
            return false;
        }
        tx.send((self.revision.load(Ordering::Acquire), job))
            .is_ok()
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        // Retire buffered observations, drain explicit deletion requests.
        self.reset(u64::MAX);
        self.tx.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(feature = "voice")]
#[derive(Default)]
struct Model {
    encoder: Option<micmesh_speaker::Encoder>,
    saved: Option<micmesh_speaker::Template>,
}

#[cfg(feature = "voice")]
impl Model {
    fn execute(&mut self, job: Job, active: &AtomicU64, rev: u64) -> anyhow::Result<Reply> {
        use crate::native;
        use anyhow::{Context, ensure};
        if self.encoder.is_none() {
            let exe = std::env::current_exe()?;
            let model = exe
                .parent()
                .context("缺少应用资源")?
                .join("../Resources")
                .join(micmesh_speaker::PRIMARY_MODEL);
            self.encoder =
                Some(micmesh_speaker::Encoder::open(&model).context("声纹模型不可用，请检查资源")?);
        }
        let encoder = self.encoder.as_ref().unwrap();
        match job {
            Job::Load => {
                self.saved = None;
                if let Some(secret) = native::read_secret()? {
                    self.saved = Some(encoder.decode(&secret)?);
                }
                Ok(Reply::Loaded(self.saved.is_some()))
            }
            Job::Enroll(pcm) => {
                ensure!(pcm.len() >= 16000 * 4, "录入语音太短");
                let (a, b) = pcm.split_at(pcm.len() / 2);
                let first = encoder.encode(a).context("请在安静环境重新录入")?;
                let second = encoder.encode(b).context("后半段语音不足")?;
                ensure!(
                    first.similarity(&second).is_some_and(|s| s >= 0.43),
                    "两段声音差异过大，请重新录入"
                );
                let t = encoder.encode(&pcm)?;
                ensure!(active.load(Ordering::Acquire) == rev, "录入已取消");
                let previous = native::read_secret()?;
                ensure!(active.load(Ordering::Acquire) == rev, "录入已取消");
                native::store_secret(&t.bytes())?;
                if active.load(Ordering::Acquire) != rev {
                    native::store_secret(previous.as_deref().unwrap_or(&[]))?;
                    anyhow::bail!("录入已取消");
                }
                self.saved = Some(t);
                Ok(Reply::Enrolled)
            }
            Job::Compare(request) => {
                let t = self.saved.as_ref().context("声纹尚未录入")?;
                let score = encoder
                    .encode(&request.samples)
                    .ok()
                    .and_then(|v| v.similarity(t))
                    .unwrap_or(-1.);
                Ok(Reply::Matched(request.ticket, score))
            }
            Job::Forget | Job::Unload => unreachable!(),
        }
    }
}

#[cfg(not(feature = "voice"))]
#[derive(Default)]
struct Model {}
#[cfg(not(feature = "voice"))]
impl Model {
    fn execute(&mut self, job: Job, _: &AtomicU64, _: u64) -> anyhow::Result<Reply> {
        match job {
            Job::Enroll(pcm) => drop(pcm),
            Job::Compare(req) => drop(req),
            _ => {}
        }
        anyhow::bail!("此构建未启用本地声纹")
    }
}

use crate::state::{Status, Voice};
use micmesh_core::{
    Frame, HOP, RATE,
    array::{Id, Mix},
};
use micmesh_engine::{Session, verification::StrictGate};
use std::collections::BTreeMap;

pub const ENROLL_TICKS: usize = 600;
const NATURAL_SAMPLES: usize = RATE as usize * 3 / 2;

#[derive(Default)]
struct Evidence {
    audio: Vec<f32>,
    last_match: u64,
    pending: bool,
}
pub struct VoiceSession {
    worker: Option<Worker>,
    revision: u64,
    epoch: u64,
    tick: u64,
    gate: StrictGate,
    speech: BTreeMap<Id, Evidence>,
    enrollment: Vec<f32>,
    capture_id: Option<Id>,
}
impl Default for VoiceSession {
    fn default() -> Self {
        Self {
            worker: None,
            revision: 0,
            epoch: 0,
            tick: 0,
            gate: StrictGate::new(0),
            speech: BTreeMap::new(),
            enrollment: vec![],
            capture_id: None,
        }
    }
}
impl VoiceSession {
    pub fn flush(&mut self) {
        self.epoch += 1;
        self.gate = StrictGate::new(self.epoch);
        self.speech.clear();
        self.enrollment.clear();
        self.capture_id = None;
    }
    pub fn control(&mut self, job: Option<Job>, state: &mut Status) {
        self.revision += 1;
        self.flush();
        let worker = self.worker.get_or_insert_with(Worker::new);
        worker.reset(self.revision);
        state.verified = false;
        state.voice_ready = false;
        if !worker.send(job.unwrap_or(Job::Unload)) {
            state.issue = Some("声纹任务繁忙，请重试".into());
        }
    }
    pub fn receive(&mut self, status: &mut Status, session: &mut Session) {
        while let Some((revision, r)) = self.worker.as_ref().and_then(|w| w.rx.try_recv().ok()) {
            if revision != self.revision {
                continue;
            }
            match r {
                Reply::Error(e) => {
                    status.issue = Some(e);
                    status.enrollment = None;
                    status.voice_ready = false;
                    self.flush();
                }
                Reply::Loaded(ok) => {
                    status.voice_ready = ok;
                    if !ok {
                        status.issue = Some("请先录入本人的声音".into());
                    }
                }
                Reply::Deleted => {
                    status.voice_ready = false;
                    status.issue = Some("已删除本机声纹".into());
                }
                Reply::Enrolled => {
                    status.enrollment = None;
                    status.voice_ready = true;
                    status.issue = Some("声纹已保存在本机钥匙串".into());
                    if status.prefs.voice == Voice::Off {
                        status.prefs.voice = Voice::Natural;
                    }
                }
                Reply::Matched(key, value) => {
                    if key.revision != self.epoch {
                        continue;
                    }
                    if status.prefs.voice == Voice::Strict && value >= STRICT_MATCH {
                        self.gate.approve(key);
                    } else if status.prefs.voice == Voice::Natural
                        && let Some(e) = self.speech.get_mut(&key.source)
                    {
                        e.pending = false;
                        if self.tick.saturating_sub(key.first_tick) > 220 {
                            continue;
                        }
                        e.last_match = self.tick;
                        session.bias(key.source, ((value - 0.32) * 3.5).clamp(0., 1.));
                    }
                }
            }
        }
    }
    pub fn register(&mut self, output: Mix, status: &mut Status) {
        if status.enrollment == Some(ENROLL_TICKS) {
            return;
        }
        let Some(id) = output.reference else {
            self.enrollment.clear();
            self.capture_id = None;
            status.enrollment = Some(0);
            return;
        };
        if self.capture_id != Some(id) {
            self.capture_id = Some(id);
            self.enrollment.clear();
        }
        self.enrollment.extend_from_slice(&output.samples);
        let n = self.enrollment.len() / HOP;
        status.enrollment = Some(n);
        if n >= ENROLL_TICKS
            && !self
                .worker
                .as_ref()
                .is_some_and(|w| w.send(Job::Enroll(std::mem::take(&mut self.enrollment))))
        {
            status.enrollment = None;
            status.issue = Some("无法提交声纹录入".into());
        }
    }
    pub fn program(&mut self, output: Mix, status: &mut Status, session: &mut Session) -> Frame {
        self.tick += 1;
        match status.prefs.voice {
            Voice::Strict => {
                if !status.voice_ready {
                    status.verified = false;
                    return [0.; HOP];
                }
                let (frame, request, permit) = self.gate.push(output.reference, output.samples);
                if let Some(request) = request
                    && let Some(worker) = &self.worker
                {
                    worker.send(Job::Compare(request));
                }
                status.verified = permit;
                frame
            }
            Voice::Natural if status.voice_ready => {
                for d in &status.devices {
                    if !d.open {
                        continue;
                    }
                    let e = self.speech.entry(d.key).or_default();
                    if self.tick.saturating_sub(e.last_match) > 220 {
                        session.bias(d.key, 0.);
                    }
                    let Some(frame) = session.monitor(d.key) else {
                        e.audio.clear();
                        continue;
                    };
                    e.audio.extend_from_slice(frame);
                    if e.audio.len() >= NATURAL_SAMPLES {
                        if !e.pending {
                            let ticket = Ticket {
                                revision: self.epoch,
                                source: d.key,
                                first_tick: self.tick - 149,
                            };
                            e.pending = self.worker.as_ref().is_some_and(|w| {
                                w.send(Job::Compare(Request {
                                    ticket,
                                    samples: std::mem::replace(
                                        &mut e.audio,
                                        Vec::with_capacity(NATURAL_SAMPLES),
                                    ),
                                }))
                            });
                        }
                        e.audio.clear();
                    }
                }
                output.samples
            }
            _ => output.samples,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native;
    fn sound() -> Mix {
        Mix {
            samples: [0.24; HOP],
            reference: Some(2),
            contributors: 1,
        }
    }

    #[test]
    fn a_pending_delete_survives_cancellation_and_shutdown() {
        native::store_secret(b"test memory only").unwrap();
        assert!(native::read_secret().unwrap().is_some());
        let worker = Worker::new();
        assert!(worker.send(Job::Forget));
        worker.reset(20);
        drop(worker);
        assert!(native::read_secret().unwrap().is_none());
    }

    #[test]
    fn unavailable_model_never_falls_back_to_open_audio_in_strict_mode() {
        let mut voice = VoiceSession::default();
        let mut status = Status::default();
        let mut inputs = Session::default();
        assert!(voice.worker.is_none());
        assert_eq!(
            voice.program(sound(), &mut status, &mut inputs),
            [0.24; HOP]
        );
        status.prefs.voice = Voice::Natural;
        assert_eq!(
            voice.program(sound(), &mut status, &mut inputs),
            [0.24; HOP]
        );
        status.prefs.voice = Voice::Strict;
        for _ in 0..250 {
            assert_eq!(voice.program(sound(), &mut status, &mut inputs), [0.; HOP]);
            assert!(!status.verified);
        }
        assert!(voice.worker.is_none());
    }

    #[test]
    fn enrollment_resets_on_gaps_and_never_splices_two_references() {
        let mut voice = VoiceSession::default();
        let mut status = Status {
            enrollment: Some(0),
            ..Default::default()
        };
        for _ in 0..42 {
            voice.register(sound(), &mut status);
        }
        assert_eq!(status.enrollment, Some(42));
        voice.register(
            Mix {
                reference: Some(7),
                ..sound()
            },
            &mut status,
        );
        assert_eq!(status.enrollment, Some(1));
        voice.register(
            Mix {
                reference: None,
                ..sound()
            },
            &mut status,
        );
        assert_eq!(status.enrollment, Some(0));
        assert!(voice.enrollment.is_empty());
    }
}
