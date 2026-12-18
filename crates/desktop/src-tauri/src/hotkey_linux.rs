//! Linux Push-to-Talk hotkey backends (`evdev` default + `xdg-desktop-portal` GlobalShortcuts).

use crate::hotkey::{HotkeyBackend, emit_ptt_start, emit_ptt_stop};
use ashpd::desktop::CreateSessionOptions;
use ashpd::desktop::global_shortcuts::{
    BindShortcutsOptions, GlobalShortcuts, NewShortcut, Shortcut,
};
use evdev::{Device, EventSummary, KeyCode};
use futures_util::StreamExt;
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::AppHandle;
use tokio::sync::{mpsc, watch};
use tracing::{debug, info, warn};
use voxloop_desktop_core::{
    EvdevStateMachine, HotkeyConfig, LinuxHotkeyBackend, PttKey, PttTransition,
};

const EVDEV_RESCAN_INTERVAL: Duration = Duration::from_secs(3);
const PORTAL_APP_ID: &str = "dev.voxloop.desktop";
const PORTAL_SHORTCUT_ID: &str = "ptt";

/// Start the selected Linux hotkey backend (`evdev` or `portal`).
pub fn start_backend(
    app: &AppHandle,
    config: &HotkeyConfig,
) -> Result<Box<dyn HotkeyBackend>, String> {
    match config.backend {
        LinuxHotkeyBackend::Evdev => {
            let target_code = config.key.evdev_key_code().ok_or_else(|| {
                format!(
                    "Key '{}' is not a single evdev key; select RightAlt, RightCtrl, Pause, F13, or switch to xdg-desktop-portal.",
                    config.key
                )
            })?;
            let backend = EvdevBackend::start(app.clone(), target_code)?;
            Ok(Box::new(backend))
        }
        LinuxHotkeyBackend::Portal => {
            let backend = PortalBackend::start(app.clone(), config.key);
            Ok(Box::new(backend))
        }
    }
}

/// Probe `/dev/input/event*` up front to verify at least one keyboard supporting `target_code`
/// is readable and surface actionable `input` group permission errors otherwise.
fn probe_evdev_access(target_code: u16) -> Result<(), String> {
    let entries = fs::read_dir("/dev/input").map_err(|err| {
        format!("Cannot inspect /dev/input: {err}. Verify Linux input devices are accessible.")
    })?;

    let target_key = KeyCode::new(target_code);
    let mut saw_event_node = false;
    let mut matched_keyboard = false;
    let mut permission_denied = 0usize;

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("event") {
            continue;
        }
        saw_event_node = true;
        match Device::open(entry.path()) {
            Ok(dev) => {
                if dev
                    .supported_keys()
                    .is_some_and(|keys| keys.contains(target_key))
                {
                    matched_keyboard = true;
                    break;
                }
            }
            Err(err) if err.kind() == ErrorKind::PermissionDenied => {
                permission_denied += 1;
            }
            Err(_) => {}
        }
    }

    if !matched_keyboard && saw_event_node && permission_denied > 0 {
        return Err(format!(
            "Permission denied on {permission_denied} /dev/input/event* devices. Run 'sudo usermod -aG input $USER' and log out/in (or launch with 'sg input -c voxloop-desktop'), or switch to xdg-desktop-portal."
        ));
    }

    Ok(())
}

/// Direct `/dev/input/event*` Push-to-Talk listener with periodic USB/Bluetooth hotplug rescanning.
struct EvdevBackend {
    app: AppHandle,
    shutdown_tx: watch::Sender<bool>,
    state_machine: Arc<Mutex<EvdevStateMachine>>,
    open_paths: Arc<Mutex<HashSet<PathBuf>>>,
}

impl EvdevBackend {
    fn start(app: AppHandle, target_code: u16) -> Result<Self, String> {
        probe_evdev_access(target_code)?;

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let state_machine = Arc::new(Mutex::new(EvdevStateMachine::new(target_code)));
        let open_paths: Arc<Mutex<HashSet<PathBuf>>> = Arc::new(Mutex::new(HashSet::new()));

        let app_clone = app.clone();
        let sm_clone = Arc::clone(&state_machine);
        let paths_clone = Arc::clone(&open_paths);

        tauri::async_runtime::spawn(async move {
            let mut interval = tokio::time::interval(EVDEV_RESCAN_INTERVAL);
            loop {
                scan_and_attach_keyboards(
                    &app_clone,
                    target_code,
                    &sm_clone,
                    &paths_clone,
                    &shutdown_rx,
                );

                tokio::select! {
                    _ = interval.tick() => {}
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                }
            }
            debug!("evdev hotkey scanner stopped");
        });

        Ok(Self {
            app,
            shutdown_tx,
            state_machine,
            open_paths,
        })
    }
}

impl HotkeyBackend for EvdevBackend {
    fn name(&self) -> &'static str {
        "evdev"
    }

    fn detail(&self) -> Option<String> {
        let count = self.open_paths.lock().map(|s| s.len()).unwrap_or(0);
        if count == 0 {
            Some("Scanning for keyboard…".to_string())
        } else {
            Some(format!("{count} keyboard device(s) attached"))
        }
    }

    fn stop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Ok(mut sm) = self.state_machine.lock() {
            if matches!(sm.reset(), Some(PttTransition::Stop)) {
                emit_ptt_stop(&self.app);
            }
        }
    }
}

fn scan_and_attach_keyboards(
    app: &AppHandle,
    target_code: u16,
    state_machine: &Arc<Mutex<EvdevStateMachine>>,
    open_paths: &Arc<Mutex<HashSet<PathBuf>>>,
    shutdown_rx: &watch::Receiver<bool>,
) {
    let target_key = KeyCode::new(target_code);
    for (path, device) in evdev::enumerate() {
        let supports_target = device
            .supported_keys()
            .is_some_and(|keys| keys.contains(target_key));
        if !supports_target {
            continue;
        }

        let already_open = open_paths
            .lock()
            .map(|mut set| !set.insert(path.clone()))
            .unwrap_or(true);
        if already_open {
            continue;
        }

        let dev_name = device.name().unwrap_or("keyboard").to_string();
        let stream = match device.into_event_stream() {
            Ok(s) => s,
            Err(err) => {
                warn!("Failed to open evdev stream for {} ({}): {err}", dev_name, path.display());
                if let Ok(mut set) = open_paths.lock() {
                    set.remove(&path);
                }
                continue;
            }
        };

        info!(
            device = %dev_name,
            path = %path.display(),
            key_code = target_code,
            "Attached evdev keyboard for Push-to-Talk"
        );

        let app_task = app.clone();
        let sm_task = Arc::clone(state_machine);
        let paths_task = Arc::clone(open_paths);
        let mut rx_task = shutdown_rx.clone();
        let path_task = path.clone();

        tauri::async_runtime::spawn(async move {
            let mut stream = stream;
            loop {
                tokio::select! {
                    ev = stream.next_event() => {
                        match ev {
                            Ok(event) => {
                                if let EventSummary::Key(_, key_code, value) = event.destructure() {
                                    let transition = sm_task
                                        .lock()
                                        .ok()
                                        .and_then(|mut sm| sm.process_key_event(key_code.code(), value));
                                    match transition {
                                        Some(PttTransition::Start) => emit_ptt_start(&app_task),
                                        Some(PttTransition::Stop) => emit_ptt_stop(&app_task),
                                        None => {}
                                    }
                                }
                            }
                            Err(err) => {
                                debug!("evdev device {} disconnected: {err}", path_task.display());
                                break;
                            }
                        }
                    }
                    changed = rx_task.changed() => {
                        if changed.is_err() || *rx_task.borrow() {
                            break;
                        }
                    }
                }
            }

            if let Ok(mut set) = paths_task.lock() {
                set.remove(&path_task);
            }
        });
    }
}

/// D-Bus `org.freedesktop.portal.GlobalShortcuts` Push-to-Talk listener via `ashpd`.
struct PortalBackend {
    app: AppHandle,
    shutdown_tx: watch::Sender<bool>,
    configure_tx: mpsc::UnboundedSender<()>,
    status_detail: Arc<Mutex<String>>,
}

impl PortalBackend {
    fn start(app: AppHandle, key: PttKey) -> Self {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (configure_tx, configure_rx) = mpsc::unbounded_channel();
        let status_detail = Arc::new(Mutex::new("Connecting to xdg-desktop-portal…".to_string()));
        let app_clone = app.clone();
        let detail_clone = Arc::clone(&status_detail);

        tauri::async_runtime::spawn(async move {
            if let Err(err) = run_portal_loop(
                app_clone,
                key,
                shutdown_rx,
                configure_rx,
                Arc::clone(&detail_clone),
            )
            .await
            {
                let msg = format!("Portal error: {err}");
                warn!("xdg-desktop-portal GlobalShortcuts backend stopped: {err}");
                set_status_detail(&detail_clone, msg);
            }
        });

        Self {
            app,
            shutdown_tx,
            configure_tx,
            status_detail,
        }
    }
}

impl HotkeyBackend for PortalBackend {
    fn name(&self) -> &'static str {
        "portal"
    }

    fn detail(&self) -> Option<String> {
        self.status_detail.lock().ok().map(|s| s.clone())
    }

    fn configure(&self) -> Result<(), String> {
        self.configure_tx
            .send(())
            .map_err(|_| "xdg-desktop-portal GlobalShortcuts session is not running.".to_string())
    }

    fn stop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        emit_ptt_stop(&self.app);
    }
}

fn set_status_detail(status_detail: &Arc<Mutex<String>>, text: String) {
    if let Ok(mut d) = status_detail.lock() {
        *d = text;
    }
}

fn format_portal_status(shortcuts: &[Shortcut]) -> (bool, String) {
    let trigger = shortcuts
        .iter()
        .find(|s| s.id() == PORTAL_SHORTCUT_ID)
        .map(|s| s.trigger_description().trim())
        .unwrap_or("");
    if !trigger.is_empty() {
        (true, format!("Bound: {trigger}"))
    } else {
        (false, "Unbound — click Configure shortcut".to_string())
    }
}

async fn run_portal_loop(
    app: AppHandle,
    key: PttKey,
    mut shutdown_rx: watch::Receiver<bool>,
    mut configure_rx: mpsc::UnboundedReceiver<()>,
    status_detail: Arc<Mutex<String>>,
) -> Result<(), ashpd::Error> {
    match ashpd::AppID::try_from(PORTAL_APP_ID) {
        Ok(app_id) => match ashpd::register_host_app(app_id).await {
            Ok(()) => {
                info!(
                    app_id = PORTAL_APP_ID,
                    "Registered host app id with xdg-desktop-portal"
                );
            }
            Err(err) => {
                debug!(
                    app_id = PORTAL_APP_ID,
                    error = %err,
                    "xdg-desktop-portal host app registration returned non-fatal status; continuing"
                );
            }
        },
        Err(err) => {
            warn!(app_id = PORTAL_APP_ID, error = %err, "Invalid portal app id");
        }
    }

    let proxy = GlobalShortcuts::new().await?;
    let mut session = proxy
        .create_session(CreateSessionOptions::default())
        .await?;

    let trigger = key.portal_preferred_trigger();
    let shortcuts = [
        NewShortcut::new(PORTAL_SHORTCUT_ID, "VoxLoop Push-to-Talk").preferred_trigger(trigger),
    ];

    let existing = proxy
        .list_shortcuts(&session, Default::default())
        .await
        .ok()
        .and_then(|req| req.response().ok());

    let (is_bound, initial_status) = match existing.as_ref() {
        Some(list) => format_portal_status(list.shortcuts()),
        None => format_portal_status(&[]),
    };
    set_status_detail(&status_detail, initial_status);

    if !is_bound {
        match proxy
            .bind_shortcuts(&session, &shortcuts, None, BindShortcutsOptions::default())
            .await
            .and_then(|req| req.response())
        {
            Ok(bound) => {
                let (_, status) = format_portal_status(bound.shortcuts());
                set_status_detail(&status_detail, status);
            }
            Err(err) => {
                warn!("xdg-desktop-portal BindShortcuts did not complete: {err}");
                if let Ok(req) = proxy.list_shortcuts(&session, Default::default()).await {
                    if let Ok(list) = req.response() {
                        let (_, status) = format_portal_status(list.shortcuts());
                        set_status_detail(&status_detail, status);
                    }
                }
            }
        }
        // Drain any configure clicks queued while initial BindShortcuts was running
        while configure_rx.try_recv().is_ok() {}
    }

    let current_status = status_detail.lock().ok().map(|s| s.clone());
    info!(
        shortcut_id = PORTAL_SHORTCUT_ID,
        preferred_trigger = trigger,
        portal_version = proxy.version(),
        was_bound = is_bound,
        status = current_status.as_deref().unwrap_or("unknown"),
        "xdg-desktop-portal GlobalShortcuts Push-to-Talk ready"
    );

    let activated_stream = proxy.receive_activated().await?;
    let deactivated_stream = proxy.receive_deactivated().await?;
    let shortcuts_changed_stream = proxy.receive_shortcuts_changed().await?;
    futures_util::pin_mut!(activated_stream, deactivated_stream, shortcuts_changed_stream);

    loop {
        tokio::select! {
            maybe_act = activated_stream.next() => {
                match maybe_act {
                    Some(activated) if activated.shortcut_id() == PORTAL_SHORTCUT_ID => {
                        emit_ptt_start(&app);
                    }
                    Some(_) => {}
                    None => break,
                }
            }
            maybe_deact = deactivated_stream.next() => {
                match maybe_deact {
                    Some(deactivated) if deactivated.shortcut_id() == PORTAL_SHORTCUT_ID => {
                        emit_ptt_stop(&app);
                    }
                    Some(_) => {}
                    None => break,
                }
            }
            maybe_changed = shortcuts_changed_stream.next() => {
                match maybe_changed {
                    Some(changed) => {
                        let (_, status) = format_portal_status(changed.shortcuts());
                        info!(status = %status, "xdg-desktop-portal shortcut binding updated");
                        set_status_detail(&status_detail, status);
                    }
                    None => break,
                }
            }
            maybe_configure = configure_rx.recv() => {
                match maybe_configure {
                    Some(()) => {
                        let mut opened_v2 = false;
                        if proxy.version() >= 2 {
                            match proxy
                                .configure_shortcuts(&session, None, Default::default())
                                .await
                            {
                                Ok(()) => {
                                    info!("Opened xdg-desktop-portal ConfigureShortcuts dialog");
                                    opened_v2 = true;
                                }
                                Err(err) => {
                                    warn!("xdg-desktop-portal ConfigureShortcuts failed ({err}); falling back to BindShortcuts on a fresh session");
                                }
                            }
                        }

                        if !opened_v2 {
                            let _ = session.close().await;
                            session = proxy
                                .create_session(CreateSessionOptions::default())
                                .await?;
                            match proxy
                                .bind_shortcuts(&session, &shortcuts, None, BindShortcutsOptions::default())
                                .await
                                .and_then(|req| req.response())
                            {
                                Ok(bound) => {
                                    let (_, status) = format_portal_status(bound.shortcuts());
                                    info!(status = %status, "Re-bound xdg-desktop-portal shortcut");
                                    set_status_detail(&status_detail, status);
                                }
                                Err(err) => {
                                    warn!("xdg-desktop-portal BindShortcuts did not complete: {err}");
                                    if let Ok(req) = proxy.list_shortcuts(&session, Default::default()).await {
                                        if let Ok(list) = req.response() {
                                            let (_, status) = format_portal_status(list.shortcuts());
                                            set_status_detail(&status_detail, status);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    None => break,
                }
            }
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
        }
    }

    let _ = session.close().await;
    Ok(())
}
