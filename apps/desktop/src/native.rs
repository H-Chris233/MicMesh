//! The only Rust FFI boundary in the desktop host.
use anyhow::{Result, ensure};
use micmesh_core::{Frame, HOP, RATE};
use micmesh_engine::policy::Transport;
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction, audioadapter_buffers::direct::InterleavedSlice,
};
use std::{
    ffi::{CString, c_char, c_void},
    ptr::NonNull,
};

unsafe extern "C" {
    fn mm_menu_create(visible: bool, controls: bool);
    fn mm_console_state() -> i32;
    #[cfg(feature = "visual-test")]
    fn mm_menu_test_action(tag: i32) -> bool;
    fn mm_emergency(value: bool);
    fn mm_menu_next() -> i32;
    fn mm_menu_update(
        status: *const c_char,
        detail: *const c_char,
        muted: bool,
        warm: bool,
        enabled: bool,
        live: bool,
    );
    fn mm_access() -> i32;
    fn mm_simulation_only() -> bool;
    fn mm_request();
    fn mm_lifecycle() -> u64;
    fn mm_suspended() -> bool;
    fn mm_transport(uid: *const c_char) -> u32;
    fn mm_demand(generation: *mut u64) -> i64;
    fn mm_headphones() -> u32;
    fn mm_feed_open(headphones: u32, generation: u64, rate: *mut f64) -> *mut c_void;
    fn mm_feed_close(feed: *mut c_void);
    fn mm_deadline_create() -> *mut c_void;
    fn mm_deadline_wait(ptr: *mut c_void, ns: u64) -> bool;
    fn mm_deadline_destroy(ptr: *mut c_void);
    #[cfg(feature = "visual-test")]
    fn mm_memory_feed() -> *mut c_void;
    #[cfg(feature = "visual-test")]
    fn mm_memory_pull(feed: *mut c_void, buffer: *mut f32, count: u32) -> bool;
    fn mm_feed_write(feed: *mut c_void, source: *const f32, samples: u32) -> bool;
    #[cfg(all(not(test), feature = "voice"))]
    fn mm_secret_read(out: *mut u8, len: i32) -> i32;
    #[cfg(not(test))]
    fn mm_secret_write(bytes: *const u8, len: i32) -> bool;
}

fn cstr(s: &str) -> CString {
    CString::new(s).unwrap_or_default()
}

/// Constructed on the GPUI main thread and deliberately not Send.
pub struct Tray(std::marker::PhantomData<std::rc::Rc<()>>);
impl Tray {
    pub fn new(visible: bool, controls: bool) -> Self {
        // SAFETY: the caller is the single AppKit launch handler.
        unsafe { mm_menu_create(visible, controls) };
        Self(Default::default())
    }
    #[cfg(feature = "visual-test")]
    pub fn test_action(&self, tag: i32) -> bool {
        unsafe { mm_menu_test_action(tag) }
    }
    pub fn next(&self) -> i32 {
        unsafe { mm_menu_next() }
    }
    pub fn update(
        &self,
        title: &str,
        detail: &str,
        muted: bool,
        warm: bool,
        enabled: bool,
        live: bool,
    ) {
        // The Objective-C implementation copies both strings synchronously.
        unsafe {
            mm_menu_update(
                cstr(title).as_ptr(),
                cstr(detail).as_ptr(),
                muted,
                warm,
                enabled,
                live,
            )
        }
    }
    pub fn request(&self) {
        unsafe { mm_request() }
    }
}
pub fn simulation_only() -> bool {
    unsafe { mm_simulation_only() }
}
pub fn access() -> i32 {
    unsafe { mm_access() }
}
/// 0 active, 1 screen locked or asleep, 2 no matching console user.
pub fn console_state() -> i32 {
    unsafe { mm_console_state() }
}
pub fn lifecycle() -> (u64, bool) {
    unsafe { (mm_lifecycle(), mm_suspended()) }
}
pub fn demand() -> Option<(usize, u64)> {
    let mut generation = 0;
    let n = unsafe { mm_demand(&mut generation) };
    (n >= 0).then_some((n as usize, generation))
}
pub fn headphones() -> u32 {
    unsafe { mm_headphones() }
}
pub fn transport(uid: &str) -> Transport {
    if matches!(
        uid,
        micmesh_capture::INPUT_UID | micmesh_capture::WRITER_UID
    ) {
        return Transport::Own;
    }
    let code = unsafe { mm_transport(cstr(uid).as_ptr()) };
    match &code.to_be_bytes() {
        b"bltn" => Transport::BuiltIn,
        b"usb " => Transport::Usb,
        b"blue" | b"blea" => Transport::Bluetooth,
        b"ccwd" | b"ccwl" => Transport::Continuity,
        b"virt" => Transport::Virtual,
        b"grup" => Transport::Aggregate,
        _ => Transport::Unknown,
    }
}
#[cfg(all(not(test), feature = "voice"))]
pub fn read_secret() -> Result<Option<Vec<u8>>> {
    let mut data = vec![0u8; 16384];
    let n = unsafe { mm_secret_read(data.as_mut_ptr(), data.len() as i32) };
    ensure!(n >= 0 && n as usize <= data.len(), "无法读取本机钥匙串");
    data.truncate(n as usize);
    Ok((n > 0).then_some(data))
}
#[cfg(test)]
static TEST_SECRET: std::sync::Mutex<Option<Vec<u8>>> = std::sync::Mutex::new(None);
#[cfg(test)]
pub fn read_secret() -> Result<Option<Vec<u8>>> {
    Ok(TEST_SECRET.lock().unwrap().clone())
}
#[cfg(test)]
pub fn store_secret(bytes: &[u8]) -> Result<()> {
    *TEST_SECRET.lock().unwrap() = (!bytes.is_empty()).then(|| bytes.to_vec());
    Ok(())
}
#[cfg(not(test))]
pub fn store_secret(bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() <= 16384 && unsafe { mm_secret_write(bytes.as_ptr(), bytes.len() as i32) },
        "无法更新本机钥匙串"
    );
    Ok(())
}

pub struct Feed {
    ptr: NonNull<c_void>,
    resampler: Async<f32>,
    converted: Vec<f32>,
}
impl Feed {
    /// Zero opens the dedicated HAL writer, never the default speaker.
    pub fn open(target: u32, generation: u64) -> Result<Self> {
        let mut rate = 0.;
        let ptr = NonNull::new(unsafe { mm_feed_open(target, generation, &mut rate) })
            .ok_or_else(|| anyhow::anyhow!("无法打开指定音频输出"))?;
        Self::with_rate(ptr, rate)
    }
    #[cfg(feature = "visual-test")]
    pub fn memory() -> Result<Self> {
        let ptr = NonNull::new(unsafe { mm_memory_feed() })
            .ok_or_else(|| anyhow::anyhow!("test allocation failed"))?;
        Self::with_rate(ptr, 48000.)
    }
    #[cfg(feature = "visual-test")]
    pub fn pull(&mut self, buffer: &mut [f32; 480]) -> Result<()> {
        // The C test hook rejects any live output unit.
        ensure!(
            unsafe { mm_memory_pull(self.ptr.as_ptr(), buffer.as_mut_ptr(), 480) },
            "not an in-memory feed"
        );
        Ok(())
    }
    fn with_rate(ptr: NonNull<c_void>, rate: f64) -> Result<Self> {
        let params = SincInterpolationParameters {
            sinc_len: 64,
            f_cutoff: None,
            interpolation: SincInterpolationType::Cubic,
            oversampling_factor: 32,
            window: WindowFunction::BlackmanHarris2,
        };
        let resampler =
            match Async::new_sinc(rate / RATE as f64, 1., &params, HOP, 1, FixedAsync::Input) {
                Ok(r) => r,
                Err(e) => {
                    unsafe { mm_feed_close(ptr.as_ptr()) };
                    return Err(e.into());
                }
            };
        let converted = vec![0.; resampler.output_frames_max()];
        Ok(Self {
            ptr,
            resampler,
            converted,
        })
    }
    pub fn send(&mut self, samples: &Frame) -> Result<()> {
        let src = InterleavedSlice::new(samples, 1, HOP)?;
        let len = self.converted.len();
        let mut dst = InterleavedSlice::new_mut(&mut self.converted, 1, len)?;
        let (_, n) = self.resampler.process_into_buffer(&src, &mut dst, None)?;
        // SAFETY: n frames from the current output buffer are copied before
        // returning. The non-null handle is owned exclusively until drop.
        ensure!(
            n <= len
                && unsafe { mm_feed_write(self.ptr.as_ptr(), self.converted.as_ptr(), n as u32) },
            "输出设备已变更"
        );
        Ok(())
    }
}
impl Drop for Feed {
    fn drop(&mut self) {
        unsafe { mm_feed_close(self.ptr.as_ptr()) }
    }
}

pub fn emergency(value: bool) {
    unsafe { mm_emergency(value) }
}
pub fn request_access() {
    unsafe { mm_request() }
}

/// A single owner on the non-real-time scheduling thread. Keep the system
/// timer disarmed outside active sessions. It never runs signal processing.
#[derive(Default)]
pub struct Cadence(Option<NonNull<c_void>>);

impl Cadence {
    fn cancel(&mut self) {
        if let Some(handle) = self.0.take() {
            // SAFETY: create returned a retained object and this consumes
            // the only handle. The event block retains its own semaphore.
            unsafe { mm_deadline_destroy(handle.as_ptr()) };
        }
    }
    pub fn wait_until(&mut self, deadline: std::time::Instant, active: bool) {
        if !active {
            self.cancel();
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return;
        }
        if active {
            if self.0.is_none() {
                self.0 = NonNull::new(unsafe { mm_deadline_create() });
            }
            if let Some(timer) = self.0
                && let Ok(ns) = u64::try_from(remaining.as_nanos())
            {
                // Never reuse an expired timer. A late callback could
                // otherwise satisfy the next wait.
                if unsafe { mm_deadline_wait(timer.as_ptr(), ns) } {
                    return;
                }
                self.cancel();
            }
        }
        std::thread::sleep(deadline.saturating_duration_since(std::time::Instant::now()));
    }
}
impl Drop for Cadence {
    fn drop(&mut self) {
        self.cancel();
    }
}
