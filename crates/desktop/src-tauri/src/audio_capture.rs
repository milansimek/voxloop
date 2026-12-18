//! Native OS microphone capture for desktop Push-to-Talk.
//!
//! On Linux, WebKitGTK 2.52+ unconditionally defers cached-permission `getUserMedia` calls while
//! the GTK window is hidden (`!Page::isViewVisible()`), even when `GetUserMediaRequiresFocus` is
//! disabled. Capturing natively from PipeWire-Pulse / PulseAudio (`libpulse-simple.so.0`, with a
//! `pw-record` / `parec` fallback) eliminates all hidden-window WebKitGTK media restrictions and
//! keeps recording uninterrupted across Pill, Compact, and Full window modes.

use serde::Serialize;
use std::sync::Mutex;
use tauri::AppHandle;

/// Live VU meter + elapsed clock snapshot emitted to `"main"` during native recording.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeAudioLevel {
    pub vu_bars: [f32; 5],
    pub elapsed_ms: u64,
}

#[cfg(target_os = "linux")]
mod platform {
    use super::NativeAudioLevel;
    use crate::tray;
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::io::Read;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Emitter};
    use tracing::{debug, info, warn};
    use voxloop_desktop_core::{
        NATIVE_AUDIO_LEVEL_EVENT, NATIVE_CAPTURE_SAMPLE_RATE, compute_vu_bars, encode_mono_wav_16k,
    };

    const CHUNK_SAMPLES: usize = 640; // 40ms @ 16 kHz mono
    const CHUNK_BYTES: usize = CHUNK_SAMPLES * std::mem::size_of::<f32>();
    const MAX_CAPTURE_SAMPLES: usize = (NATIVE_CAPTURE_SAMPLE_RATE as usize) * 600; // 10 min cap
    const STOP_JOIN_TIMEOUT: Duration = Duration::from_millis(800);

    const RTLD_NOW: c_int = 2;
    const RTLD_LOCAL: c_int = 0;
    const PA_STREAM_RECORD: c_int = 2;
    const PA_SAMPLE_FLOAT32LE: c_int = 5;

    #[repr(C)]
    struct PaSampleSpec {
        format: c_int,
        rate: u32,
        channels: u8,
    }

    #[repr(C)]
    struct PaBufferAttr {
        maxlength: u32,
        tlength: u32,
        prebuf: u32,
        minreq: u32,
        fragsize: u32,
    }

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    type PaSimpleNewFn = unsafe extern "C" fn(
        server: *const c_char,
        name: *const c_char,
        dir: c_int,
        dev: *const c_char,
        stream_name: *const c_char,
        ss: *const PaSampleSpec,
        map: *const c_void,
        attr: *const PaBufferAttr,
        error: *mut c_int,
    ) -> *mut c_void;
    type PaSimpleReadFn = unsafe extern "C" fn(
        s: *mut c_void,
        data: *mut c_void,
        bytes: usize,
        error: *mut c_int,
    ) -> c_int;
    type PaSimpleFreeFn = unsafe extern "C" fn(s: *mut c_void);
    type PaStrerrorFn = unsafe extern "C" fn(error: c_int) -> *const c_char;

    struct PulseSimpleApi {
        new: PaSimpleNewFn,
        read: PaSimpleReadFn,
        free: PaSimpleFreeFn,
        strerror: Option<PaStrerrorFn>,
    }

    unsafe impl Send for PulseSimpleApi {}
    unsafe impl Sync for PulseSimpleApi {}

    static PULSE_API: OnceLock<Option<PulseSimpleApi>> = OnceLock::new();

    fn load_pulse_api() -> Option<&'static PulseSimpleApi> {
        PULSE_API
            .get_or_init(|| unsafe {
                let handle = dlopen(c"libpulse-simple.so.0".as_ptr(), RTLD_NOW | RTLD_LOCAL);
                if handle.is_null() {
                    return None;
                }
                let p_new = dlsym(handle, c"pa_simple_new".as_ptr());
                let p_read = dlsym(handle, c"pa_simple_read".as_ptr());
                let p_free = dlsym(handle, c"pa_simple_free".as_ptr());
                if p_new.is_null() || p_read.is_null() || p_free.is_null() {
                    return None;
                }
                let p_err = dlsym(handle, c"pa_strerror".as_ptr());
                let strerror = if p_err.is_null() {
                    None
                } else {
                    Some(std::mem::transmute::<*mut c_void, PaStrerrorFn>(p_err))
                };
                Some(PulseSimpleApi {
                    new: std::mem::transmute::<*mut c_void, PaSimpleNewFn>(p_new),
                    read: std::mem::transmute::<*mut c_void, PaSimpleReadFn>(p_read),
                    free: std::mem::transmute::<*mut c_void, PaSimpleFreeFn>(p_free),
                    strerror,
                })
            })
            .as_ref()
    }

    fn pulse_error_string(api: &PulseSimpleApi, code: c_int) -> String {
        if let Some(strerror) = api.strerror {
            let ptr = unsafe { strerror(code) };
            if !ptr.is_null() {
                if let Ok(text) = unsafe { CStr::from_ptr(ptr) }.to_str() {
                    return text.to_string();
                }
            }
        }
        format!("PulseAudio error code {code}")
    }

    fn find_cli_recorder() -> Option<(&'static str, &'static [&'static str])> {
        let candidates: &[(&str, &[&str])] = &[
            (
                "pw-record",
                &["--format=f32", "--rate=16000", "--channels=1", "-"],
            ),
            (
                "parec",
                &[
                    "--format=float32le",
                    "--rate=16000",
                    "--channels=1",
                    "--latency-msec=40",
                ],
            ),
        ];
        for &(bin, args) in candidates {
            if Command::new(bin)
                .arg("--version")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok()
            {
                return Some((bin, args));
            }
        }
        None
    }

    struct SendRawStream(*mut c_void);
    unsafe impl Send for SendRawStream {}

    pub struct ActiveCapture {
        stop_flag: Arc<AtomicBool>,
        done: Arc<(Mutex<bool>, Condvar)>,
        samples: Arc<Mutex<Vec<f32>>>,
        started_at: Instant,
        child: Arc<Mutex<Option<Child>>>,
        join_handle: Option<JoinHandle<()>>,
    }

    impl ActiveCapture {
        fn stop_signal(&self) {
            self.stop_flag.store(true, Ordering::Release);
            if let Ok(mut guard) = self.child.lock() {
                if let Some(child) = guard.as_mut() {
                    let _ = child.kill();
                }
            }
        }

        fn finish(mut self, encode: bool) -> (Vec<u8>, u64) {
            self.stop_signal();

            let (lock, cvar) = &*self.done;
            if let Ok(mut finished) = lock.lock() {
                let deadline = Instant::now() + STOP_JOIN_TIMEOUT;
                while !*finished {
                    let now = Instant::now();
                    if now >= deadline {
                        warn!("Native audio capture thread did not exit within timeout; using captured samples so far");
                        break;
                    }
                    let wait = deadline.saturating_duration_since(now);
                    match cvar.wait_timeout(finished, wait) {
                        Ok((next, _)) => finished = next,
                        Err(_) => break,
                    }
                }
            }

            if let Ok(finished) = lock.lock() {
                if *finished {
                    if let Some(handle) = self.join_handle.take() {
                        let _ = handle.join();
                    }
                }
            }

            let elapsed_ms = self.started_at.elapsed().as_millis() as u64;
            let wav = if encode {
                let captured = self
                    .samples
                    .lock()
                    .map(|mut buf| std::mem::take(&mut *buf))
                    .unwrap_or_default();
                encode_mono_wav_16k(&captured, NATIVE_CAPTURE_SAMPLE_RATE)
            } else {
                Vec::new()
            };

            (wav, elapsed_ms)
        }
    }

    pub fn is_supported() -> bool {
        load_pulse_api().is_some() || find_cli_recorder().is_some()
    }

    pub fn start_capture(app: AppHandle) -> Result<ActiveCapture, String> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let samples = Arc::new(Mutex::new(Vec::<f32>::with_capacity(
            NATIVE_CAPTURE_SAMPLE_RATE as usize * 8,
        )));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let started_at = Instant::now();

        if let Some(api) = load_pulse_api() {
            let ss = PaSampleSpec {
                format: PA_SAMPLE_FLOAT32LE,
                rate: NATIVE_CAPTURE_SAMPLE_RATE,
                channels: 1,
            };
            let attr = PaBufferAttr {
                maxlength: u32::MAX,
                tlength: u32::MAX,
                prebuf: u32::MAX,
                minreq: u32::MAX,
                fragsize: CHUNK_BYTES as u32,
            };
            let mut err: c_int = 0;
            let raw = unsafe {
                (api.new)(
                    std::ptr::null(),
                    c"VoxLoop".as_ptr(),
                    PA_STREAM_RECORD,
                    std::ptr::null(),
                    c"Push-to-Talk".as_ptr(),
                    &ss,
                    std::ptr::null(),
                    &attr,
                    &mut err,
                )
            };

            if !raw.is_null() {
                info!("Started native Linux microphone capture via libpulse-simple (16kHz mono)");
                let stream = SendRawStream(raw);
                let stop_t = Arc::clone(&stop_flag);
                let done_t = Arc::clone(&done);
                let samples_t = Arc::clone(&samples);
                let handle = thread::Builder::new()
                    .name("vi-audio-capture".to_string())
                    .spawn(move || {
                        let raw_stream = stream;
                        let mut chunk = [0.0f32; CHUNK_SAMPLES];
                        while !stop_t.load(Ordering::Acquire) {
                            let mut read_err: c_int = 0;
                            let rc = unsafe {
                                (api.read)(
                                    raw_stream.0,
                                    chunk.as_mut_ptr() as *mut c_void,
                                    CHUNK_BYTES,
                                    &mut read_err,
                                )
                            };
                            if rc < 0 {
                                warn!(
                                    error = %pulse_error_string(api, read_err),
                                    "Native libpulse-simple read failed"
                                );
                                break;
                            }
                            if let Ok(mut buf) = samples_t.lock() {
                                if buf.len() + chunk.len() <= MAX_CAPTURE_SAMPLES {
                                    buf.extend_from_slice(&chunk);
                                }
                            }
                            let level = NativeAudioLevel {
                                vu_bars: compute_vu_bars(&chunk),
                                elapsed_ms: started_at.elapsed().as_millis() as u64,
                            };
                            let _ = app.emit_to(
                                tray::MAIN_WINDOW_LABEL,
                                NATIVE_AUDIO_LEVEL_EVENT,
                                level,
                            );
                        }
                        unsafe {
                            (api.free)(raw_stream.0);
                        }
                        let (lock, cvar) = &*done_t;
                        if let Ok(mut finished) = lock.lock() {
                            *finished = true;
                            cvar.notify_all();
                        }
                        debug!("Native libpulse-simple capture thread exited");
                    })
                    .map_err(|e| format!("failed spawning audio capture thread: {e}"))?;

                return Ok(ActiveCapture {
                    stop_flag,
                    done,
                    samples,
                    started_at,
                    child: child_slot,
                    join_handle: Some(handle),
                });
            }

            let detail = pulse_error_string(api, err);
            warn!(
                error = %detail,
                "libpulse-simple failed to open default microphone; trying CLI fallback"
            );
        }

        let Some((bin, args)) = find_cli_recorder() else {
            return Err(
                "Could not open Linux microphone via PulseAudio/PipeWire (libpulse-simple, pw-record, and parec unavailable)."
                    .to_string(),
            );
        };

        let mut child = Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed starting {bin} microphone capture: {e}"))?;

        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("{bin} did not expose stdout pipe"))?;
        if let Ok(mut guard) = child_slot.lock() {
            *guard = Some(child);
        }

        info!(tool = bin, "Started native Linux microphone capture via CLI fallback");
        let stop_t = Arc::clone(&stop_flag);
        let done_t = Arc::clone(&done);
        let samples_t = Arc::clone(&samples);
        let child_t = Arc::clone(&child_slot);
        let handle = thread::Builder::new()
            .name("vi-audio-capture-cli".to_string())
            .spawn(move || {
                let mut raw_buf = [0u8; CHUNK_BYTES];
                let mut chunk = [0.0f32; CHUNK_SAMPLES];
                while !stop_t.load(Ordering::Acquire) {
                    let mut filled = 0usize;
                    while filled < CHUNK_BYTES {
                        match stdout.read(&mut raw_buf[filled..]) {
                            Ok(0) => break,
                            Ok(n) => filled += n,
                            Err(_) => break,
                        }
                    }
                    let complete_samples = filled / 4;
                    if complete_samples == 0 {
                        break;
                    }
                    for i in 0..complete_samples {
                        chunk[i] = f32::from_le_bytes([
                            raw_buf[i * 4],
                            raw_buf[i * 4 + 1],
                            raw_buf[i * 4 + 2],
                            raw_buf[i * 4 + 3],
                        ]);
                    }
                    let slice = &chunk[..complete_samples];
                    if let Ok(mut buf) = samples_t.lock() {
                        if buf.len() + slice.len() <= MAX_CAPTURE_SAMPLES {
                            buf.extend_from_slice(slice);
                        }
                    }
                    let level = NativeAudioLevel {
                        vu_bars: compute_vu_bars(slice),
                        elapsed_ms: started_at.elapsed().as_millis() as u64,
                    };
                    let _ = app.emit_to(tray::MAIN_WINDOW_LABEL, NATIVE_AUDIO_LEVEL_EVENT, level);
                    if filled < CHUNK_BYTES {
                        break;
                    }
                }
                if let Ok(mut guard) = child_t.lock() {
                    if let Some(mut c) = guard.take() {
                        let _ = c.kill();
                        let _ = c.wait();
                    }
                }
                let (lock, cvar) = &*done_t;
                if let Ok(mut finished) = lock.lock() {
                    *finished = true;
                    cvar.notify_all();
                }
            })
            .map_err(|e| format!("failed spawning CLI audio capture thread: {e}"))?;

        Ok(ActiveCapture {
            stop_flag,
            done,
            samples,
            started_at,
            child: child_slot,
            join_handle: Some(handle),
        })
    }

    pub fn stop_capture(active: ActiveCapture) -> (Vec<u8>, u64) {
        active.finish(true)
    }

    pub fn cancel_capture(active: ActiveCapture) {
        let _ = active.finish(false);
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use tauri::AppHandle;

    pub struct ActiveCapture;

    pub fn is_supported() -> bool {
        false
    }

    pub fn start_capture(_app: AppHandle) -> Result<ActiveCapture, String> {
        Err("Native OS microphone capture is not enabled on this platform.".to_string())
    }

    pub fn stop_capture(_active: ActiveCapture) -> (Vec<u8>, u64) {
        (Vec::new(), 0)
    }

    pub fn cancel_capture(_active: ActiveCapture) {}
}

/// Shared native audio capture controller stored in `AppState`.
pub struct NativeAudioCapture {
    active: Mutex<Option<platform::ActiveCapture>>,
}

impl NativeAudioCapture {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }

    pub fn is_supported(&self) -> bool {
        platform::is_supported()
    }

    pub fn start(&self, app: AppHandle) -> Result<(), String> {
        let prev = self
            .active
            .lock()
            .map_err(|_| "audio capture lock poisoned".to_string())?
            .take();
        if let Some(old) = prev {
            platform::cancel_capture(old);
        }

        let next = platform::start_capture(app)?;
        let mut guard = self
            .active
            .lock()
            .map_err(|_| "audio capture lock poisoned".to_string())?;
        *guard = Some(next);
        Ok(())
    }

    pub fn stop_and_encode_wav(&self) -> Result<Vec<u8>, String> {
        let active = self
            .active
            .lock()
            .map_err(|_| "audio capture lock poisoned".to_string())?
            .take();
        let Some(active) = active else {
            return Ok(Vec::new());
        };
        let (wav, _elapsed_ms) = platform::stop_capture(active);
        Ok(wav)
    }

    pub fn cancel(&self) {
        if let Ok(mut guard) = self.active.lock() {
            if let Some(active) = guard.take() {
                drop(guard);
                platform::cancel_capture(active);
            }
        }
    }
}

impl Default for NativeAudioCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for NativeAudioCapture {
    fn drop(&mut self) {
        self.cancel();
    }
}
