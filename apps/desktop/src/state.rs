use anyhow::{Context, Result, ensure};
use micmesh_core::{
    Frame, HOP,
    array::{Id, Meter, Settings},
};
use micmesh_engine::policy::{Choice, RunState, Transport};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Voice {
    #[default]
    Off,
    Natural,
    Strict,
}
impl Voice {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::Natural => "自然跟随",
            Self::Strict => "严格本人优先",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DevicePref {
    pub include: Option<bool>,
    pub preferred: bool,
    pub gain: i8,
    pub area: u32,
}
impl DevicePref {
    pub fn settings(self) -> Settings {
        Settings {
            prefer: self.preferred,
            gain_db: self.gain.clamp(-18, 6) as f32,
            area: self.area,
        }
    }
    pub fn allowed(self, kind: Transport) -> bool {
        kind.enabled(match self.include {
            None => Choice::Auto,
            Some(true) => Choice::Include,
            Some(false) => Choice::Exclude,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub enabled: bool,
    pub muted: bool,
    /// Continue listening to eligible inputs but route only one at a time.
    pub single_source: bool,
    pub warm: bool,
    pub voice: Voice,
    pub devices: BTreeMap<String, DevicePref>,
    pub locked: Option<u32>,
}
const SCHEMA: u32 = 1;
#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    schema: u32,
    #[serde(flatten)]
    prefs: Prefs,
}

impl Prefs {
    pub fn path() -> Result<PathBuf> {
        let home = std::env::var_os("HOME").context("无法定位用户设置")?;
        Ok(PathBuf::from(home).join("Library/Application Support/MicMesh/settings-v1.json"))
    }
    pub fn load() -> Result<Self> {
        Self::load_from(&Self::path()?)
    }
    fn load_from(path: &Path) -> Result<Self> {
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        let meta = std::fs::symlink_metadata(path)?;
        ensure!(meta.is_file(), "设置路径不是普通文件");
        let data: Stored = serde_json::from_slice(&std::fs::read(path)?)?;
        // The unversioned prototype uses the same fields. Preserve its
        // exclusions, lock, mute and strict policy when upgrading.
        ensure!(data.schema <= SCHEMA, "设置来自较新版本，保留原文件");
        Ok(data.prefs)
    }
    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::path()?)
    }
    fn save_to(&self, path: &Path) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::create_dir_all(path.parent().unwrap())?;
        if std::fs::symlink_metadata(path).is_ok() {
            ensure!(!path.is_symlink(), "设置路径为符号链接");
            Self::load_from(path)?;
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let temp = path.with_extension(format!("{}-{nonce}.tmp", std::process::id()));
        let mut out = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        let result = (|| -> Result<()> {
            out.write_all(&serde_json::to_vec_pretty(&Stored {
                schema: SCHEMA,
                prefs: self.clone(),
            })?)?;
            out.sync_all()?;
            std::fs::rename(&temp, path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result
    }
}

pub enum Action {
    Enable(bool),
    Mute(bool),
    Warm(bool),
    SingleSource(bool),
    Change(Id, DevicePref),
    Lock(Option<u32>),
    Listen(Option<Id>),
    Voice(Voice),
    Enroll,
    Cancel,
    Forget,
    ResetError,
    Window(bool),
    Quit,
}

impl Action {
    pub fn interrupts_audio(&self) -> bool {
        matches!(
            self,
            Self::Mute(true)
                | Self::Quit
                | Self::Enable(false)
                | Self::Enroll
                | Self::Forget
                | Self::Voice(Voice::Strict)
                | Self::Lock(_)
        )
    }
}

#[derive(Debug, Clone)]
pub struct Device {
    pub key: Id,
    pub id: String,
    pub uid: String,
    pub name: String,
    pub kind: Transport,
    pub config: DevicePref,
    pub meter: Meter,
    pub bins: [f32; 32],
    pub ppm: f64,
    pub open: bool,
    pub failed: bool,
}
impl Device {
    pub fn allowed(&self) -> bool {
        self.config.allowed(self.kind)
    }
    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            Transport::BuiltIn => "内置",
            Transport::Usb => "USB",
            Transport::Virtual => "虚拟",
            Transport::Bluetooth => "蓝牙",
            Transport::Aggregate => "聚合",
            Transport::Own => "MicMesh",
            Transport::Continuity => "接力",
            Transport::Unknown => "待确认",
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Status {
    pub prefs: Prefs,
    pub devices: Vec<Device>,
    pub state: RunState,
    pub consumers: usize,
    pub driver: bool,
    pub access: i32,
    pub monitor: Option<Id>,
    pub phones: bool,
    pub connected: bool,
    pub peak: f32,
    pub enrollment: Option<usize>,
    pub voice_ready: bool,
    pub verified: bool,
    pub issue: Option<String>,
    pub demo: bool,
    #[cfg(feature = "visual-test")]
    pub program_ticks: u64,
}
impl Status {
    pub fn capturing(&self) -> usize {
        self.devices.iter().filter(|d| d.open).count()
    }
    pub fn contributors(&self) -> usize {
        self.devices
            .iter()
            .filter(|d| d.meter.weight > 0.0001)
            .count()
    }
    pub fn headline(&self) -> &'static str {
        if self.prefs.muted {
            return "已全局静音";
        }
        if self.enrollment.is_some() {
            return "正在录入声纹";
        }
        if !self.prefs.enabled {
            return "未启用";
        }
        if self.access != 1 {
            return "需要麦克风权限";
        }
        if self.state == RunState::Off {
            return "已暂停";
        }
        if self.state == RunState::Warm {
            return if self.capturing() > 0 {
                "持续预热中"
            } else {
                "等待输入"
            };
        }
        if self.state == RunState::Monitor {
            return "本机试听中";
        }
        if !self.driver {
            return "等待虚拟设备";
        }
        if self.consumers == 0 {
            return "已就绪";
        }
        if self.capturing() == 0 {
            return "等待可用麦克风";
        }
        if !self.connected {
            return "输出未连接";
        }
        if self.state == RunState::Strict && !self.verified {
            return "确认中 · 未传音";
        }
        if self.contributors() == 0 {
            return "无有效输入";
        }
        if self.demo {
            "模拟收音"
        } else {
            "正在收音"
        }
    }
    pub fn detail(&self) -> String {
        if let Some(issue) = &self.issue {
            return issue.clone();
        }
        if self.prefs.muted {
            return "所有应用接收静音".into();
        }
        if !self.prefs.enabled {
            return "点击启用，授权后按需收音".into();
        }
        if self.access != 1 {
            return "请在系统设置中允许麦克风".into();
        }
        if !self.driver {
            return "请检查 MicMesh 虚拟输入插件".into();
        }
        if self.state == RunState::Standby {
            return "等待应用使用 MicMesh".into();
        }
        if let Some(area) = self.prefs.locked
            && !self.devices.iter().any(|d| d.open && d.config.area == area)
        {
            return "已锁定区域没有可用输入，恢复跟随后可切换".into();
        }
        if self.capturing() == 0 {
            return "接入 USB 设备或手动加入麦克风".into();
        }
        if self.prefs.single_source {
            return format!("{} 支采集 · 单麦择优输出", self.capturing());
        }
        format!(
            "{} 支采集 · {} 支参与融合",
            self.capturing(),
            self.contributors()
        )
    }
}

/// Spectrum with log-spaced bands. Called only at the visible UI's meter rate.
pub struct Spectrum {
    fft: std::sync::Arc<dyn rustfft::Fft<f32>>,
    bins: [rustfft::num_complex::Complex32; 256],
    scratch: Vec<rustfft::num_complex::Complex32>,
}
impl Spectrum {
    pub fn new() -> Self {
        let fft = rustfft::FftPlanner::new().plan_fft_forward(256);
        let scratch = vec![Default::default(); fft.get_inplace_scratch_len()];
        Self {
            fft,
            bins: [Default::default(); 256],
            scratch,
        }
    }
    pub fn measure(&mut self, pcm: &Frame) -> [f32; 32] {
        self.bins.fill(Default::default());
        for (i, x) in pcm.iter().enumerate() {
            self.bins[i].re = x
                * (std::f32::consts::PI * i as f32 / (HOP - 1) as f32)
                    .sin()
                    .powi(2);
        }
        self.fft
            .process_with_scratch(&mut self.bins, &mut self.scratch);
        std::array::from_fn(|j| {
            let low = (128f32.powf(j as f32 / 32.) as usize).clamp(1, 127);
            let high = (128f32.powf((j + 1) as f32 / 32.) as usize).clamp(low + 1, 128);
            let mag = self.bins[low..high]
                .iter()
                .map(|x| x.norm())
                .fold(0f32, f32::max)
                / 40.;
            (1. + 20. * mag.max(1e-6).log10() / 72.).clamp(0., 1.)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    #[test]
    fn migration_preserves_privacy_and_never_overwrites_unknown_settings() {
        let base = std::env::temp_dir().join(format!(
            "micmesh-settings-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&base).unwrap();
        let path = base.join("prefs.json");
        let fresh = Prefs::load_from(&path).unwrap();
        assert!(!fresh.enabled && !fresh.warm && fresh.voice == Voice::Off);
        let old =
            br#"{"muted":true, "voice":"Strict","locked":4,"devices":{"usb":{"include":false}}}"#;
        std::fs::write(&path, old).unwrap();
        let upgraded = Prefs::load_from(&path).unwrap();
        assert!(upgraded.muted && upgraded.voice == Voice::Strict);
        assert_eq!(upgraded.locked, Some(4));
        assert!(!upgraded.devices["usb"].allowed(Transport::Usb));
        upgraded.save_to(&path).unwrap();
        assert_eq!(upgraded, Prefs::load_from(&path).unwrap());
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        for raw in [
            r#"{"schema":991,"enabled":true}"#,
            r#"{"muted":"no"}"#,
            r#"{"voice":"Invalid"}"#,
            "{",
        ] {
            std::fs::write(&path, raw).unwrap();
            assert!(Prefs::load_from(&path).is_err());
            assert!(fresh.save_to(&path).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        }
        let alias = base.join("link.json");
        symlink(&path, &alias).unwrap();
        assert!(fresh.save_to(&alias).is_err());
        std::fs::remove_dir_all(base).unwrap();
    }
}
