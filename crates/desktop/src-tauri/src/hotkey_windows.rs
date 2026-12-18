//! Windows Push-to-Talk hotkey backends:
//! - Single-key hold-to-talk (`RightAlt`, `RightCtrl`, `RightShift`, `Pause`, `F13`, `F8`)
//!   via Win32 `WH_KEYBOARD_LL` (no administrator privileges required).
//! - Multi-key chord (`Ctrl+Shift+Space`) via `tauri-plugin-global-shortcut`.

use crate::hotkey::{HotkeyBackend, emit_ptt_start, emit_ptt_stop};
use std::ffi::c_void;
use std::ptr;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tracing::info;
use voxloop_desktop_core::{HotkeyConfig, PttKey, PttTransition, WinHookStateMachine};

const WH_KEYBOARD_LL: i32 = 13;
const HC_ACTION: i32 = 0;
const WM_KEYDOWN: usize = 0x0100;
const WM_KEYUP: usize = 0x0101;
const WM_SYSKEYDOWN: usize = 0x0104;
const WM_SYSKEYUP: usize = 0x0105;
const WM_QUIT: u32 = 0x0012;
const PM_NOREMOVE: u32 = 0x0000;

type HookProc = unsafe extern "system" fn(code: i32, wparam: usize, lparam: isize) -> isize;

#[repr(C)]
#[allow(dead_code)]
struct KbdLlHookStruct {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
#[allow(dead_code)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[allow(dead_code)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Point,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowsHookExW(
        id_hook: i32,
        lpfn: Option<HookProc>,
        hmod: *mut c_void,
        dw_thread_id: u32,
    ) -> *mut c_void;
    fn UnhookWindowsHookEx(hhk: *mut c_void) -> i32;
    fn CallNextHookEx(hhk: *mut c_void, n_code: i32, wparam: usize, lparam: isize) -> isize;
    fn GetMessageW(
        lp_msg: *mut Msg,
        h_wnd: *mut c_void,
        w_msg_filter_min: u32,
        w_msg_filter_max: u32,
    ) -> i32;
    fn PeekMessageW(
        lp_msg: *mut Msg,
        h_wnd: *mut c_void,
        w_msg_filter_min: u32,
        w_msg_filter_max: u32,
        w_remove_msg: u32,
    ) -> i32;
    fn PostThreadMessageW(id_thread: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn GetLastError() -> u32;
}

struct HookState {
    sm: WinHookStateMachine,
    tx: SyncSender<PttTransition>,
}

static HOOK_STATE: OnceLock<Mutex<Option<HookState>>> = OnceLock::new();

fn hook_state_lock() -> &'static Mutex<Option<HookState>> {
    HOOK_STATE.get_or_init(|| Mutex::new(None))
}

fn clear_hook_state() {
    match hook_state_lock().lock() {
        Ok(mut guard) => {
            *guard = None;
        }
        Err(poisoned) => {
            *poisoned.into_inner() = None;
        }
    }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: usize, lparam: isize) -> isize {
    if code == HC_ACTION && lparam != 0 {
        let is_down = match wparam {
            WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
            WM_KEYUP | WM_SYSKEYUP => Some(false),
            _ => None,
        };

        if let Some(down) = is_down {
            let vk_code = unsafe { (*(lparam as *const KbdLlHookStruct)).vk_code };
            // Non-blocking lock + bounded try_send guarantees the hook callback returns
            // in microseconds and never triggers Windows LowLevelHooksTimeout unhooking.
            if let Ok(mut guard) = hook_state_lock().try_lock() {
                if let Some(state) = guard.as_mut() {
                    if let Some(transition) = state.sm.process_key_event(vk_code, down) {
                        let _ = state.tx.try_send(transition);
                    }
                }
            }
        }
    }

    unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}

/// Start the Windows Push-to-Talk backend for `config.key`.
///
/// Single keys (`RightAlt`, `RightCtrl`, `RightShift`, `Pause`, `F13`, `F8`) use a
/// Win32 `WH_KEYBOARD_LL` hook; `Ctrl+Shift+Space` uses `tauri-plugin-global-shortcut`.
pub fn start_backend(
    app: &AppHandle,
    config: &HotkeyConfig,
) -> Result<Box<dyn HotkeyBackend>, String> {
    if let Some(target_vk) = config.key.windows_vk_code() {
        start_ll_hook_backend(app, config.key, target_vk)
    } else {
        start_global_shortcut_backend(app, config)
    }
}

fn start_ll_hook_backend(
    app: &AppHandle,
    key: PttKey,
    target_vk: u32,
) -> Result<Box<dyn HotkeyBackend>, String> {
    let _ = app.global_shortcut().unregister_all();

    let (tx, rx) = mpsc::sync_channel::<PttTransition>(32);
    {
        let mut guard = hook_state_lock()
            .lock()
            .map_err(|_| "Windows hotkey hook state lock poisoned".to_string())?;
        *guard = Some(HookState {
            sm: WinHookStateMachine::new(target_vk),
            tx,
        });
    }

    let app_dispatch = app.clone();
    let dispatcher_thread = thread::Builder::new()
        .name("voxloop-win-ptt-dispatch".to_string())
        .spawn(move || {
            while let Ok(transition) = rx.recv() {
                match transition {
                    PttTransition::Start => emit_ptt_start(&app_dispatch),
                    PttTransition::Stop => emit_ptt_stop(&app_dispatch),
                }
            }
        })
        .map_err(|err| {
            clear_hook_state();
            format!("Failed to spawn Windows PTT dispatcher thread: {err}")
        })?;

    let (init_tx, init_rx) = mpsc::sync_channel::<Result<u32, u32>>(1);
    let hook_thread = match thread::Builder::new()
        .name("voxloop-win-ll-hook".to_string())
        .spawn(move || {
            // SAFETY: Standard Win32 WH_KEYBOARD_LL thread message loop.
            unsafe {
                let thread_id = GetCurrentThreadId();
                let mut msg = Msg {
                    hwnd: ptr::null_mut(),
                    message: 0,
                    wparam: 0,
                    lparam: 0,
                    time: 0,
                    pt: Point { x: 0, y: 0 },
                };
                // Force creation of this thread's Win32 message queue before exposing thread_id.
                PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);

                let hhook = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(ll_keyboard_proc),
                    ptr::null_mut(),
                    0,
                );
                if hhook.is_null() {
                    let err_code = GetLastError();
                    let _ = init_tx.send(Err(err_code));
                    return;
                }

                let _ = init_tx.send(Ok(thread_id));

                while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {}

                UnhookWindowsHookEx(hhook);
                clear_hook_state();
            }
        }) {
        Ok(handle) => handle,
        Err(err) => {
            clear_hook_state();
            let _ = dispatcher_thread.join();
            return Err(format!(
                "Failed to spawn Windows low-level keyboard hook thread: {err}"
            ));
        }
    };

    match init_rx.recv() {
        Ok(Ok(thread_id)) => {
            info!(
                key = %key,
                vk = format_args!("0x{target_vk:02X}"),
                "Installed Windows WH_KEYBOARD_LL Push-to-Talk hook"
            );
            Ok(Box::new(WindowsLlHookBackend {
                app: app.clone(),
                key,
                thread_id,
                hook_thread: Some(hook_thread),
                dispatcher_thread: Some(dispatcher_thread),
            }))
        }
        Ok(Err(err_code)) => {
            clear_hook_state();
            let _ = hook_thread.join();
            let _ = dispatcher_thread.join();
            Err(format!(
                "Failed to install Windows low-level keyboard hook for '{key}' (Win32 error {err_code})"
            ))
        }
        Err(_) => {
            clear_hook_state();
            let _ = hook_thread.join();
            let _ = dispatcher_thread.join();
            Err(format!(
                "Windows low-level keyboard hook thread exited before initializing for '{key}'"
            ))
        }
    }
}

struct WindowsLlHookBackend {
    app: AppHandle,
    key: PttKey,
    thread_id: u32,
    hook_thread: Option<JoinHandle<()>>,
    dispatcher_thread: Option<JoinHandle<()>>,
}

impl HotkeyBackend for WindowsLlHookBackend {
    fn name(&self) -> &'static str {
        "windows-ll-hook"
    }

    fn detail(&self) -> Option<String> {
        Some(format!("Hold {} (low-level hook)", self.key))
    }

    fn stop(&mut self) {
        if self.thread_id != 0 {
            // SAFETY: `self.thread_id` is a live Win32 thread ID with an initialized message queue.
            unsafe {
                PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
            }
            self.thread_id = 0;
        }
        if let Some(handle) = self.hook_thread.take() {
            let _ = handle.join();
        }
        clear_hook_state();
        if let Some(handle) = self.dispatcher_thread.take() {
            let _ = handle.join();
        }
        emit_ptt_stop(&self.app);
    }
}

fn start_global_shortcut_backend(
    app: &AppHandle,
    config: &HotkeyConfig,
) -> Result<Box<dyn HotkeyBackend>, String> {
    let shortcut_str = config.key.effective_windows_shortcut();
    let manager = app.global_shortcut();

    let _ = manager.unregister_all();
    manager
        .on_shortcut(shortcut_str, |app, _shortcut, event| match event.state() {
            ShortcutState::Pressed => emit_ptt_start(app),
            ShortcutState::Released => emit_ptt_stop(app),
        })
        .map_err(|err| format!("Failed to register Windows global shortcut '{shortcut_str}': {err}"))?;

    info!(
        shortcut = shortcut_str,
        "Registered Windows global Push-to-Talk shortcut"
    );

    Ok(Box::new(WindowsGlobalShortcutBackend {
        app: app.clone(),
        shortcut: shortcut_str,
    }))
}

struct WindowsGlobalShortcutBackend {
    app: AppHandle,
    shortcut: &'static str,
}

impl HotkeyBackend for WindowsGlobalShortcutBackend {
    fn name(&self) -> &'static str {
        "windows-global-shortcut"
    }

    fn detail(&self) -> Option<String> {
        Some(format!("Shortcut: {}", self.shortcut))
    }

    fn stop(&mut self) {
        let _ = self.app.global_shortcut().unregister_all();
        emit_ptt_stop(&self.app);
    }
}
