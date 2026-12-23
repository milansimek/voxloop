import {
  DEFAULT_UI_ZOOM,
  MAX_UI_ZOOM,
  MIN_UI_ZOOM,
  type DesktopConfig,
  type LinuxHotkeyBackend,
  type MonitorInfo,
  type PlatformKind,
  type PopoverSize,
  type PttKey,
  type RecordingHudAction,
  type RecordingHudState,
  type RecordingIndicatorMode,
  type ScreenshotMode,
  type WindowActionEvent,
  type WindowActionResult,
  type WindowMode,
} from './types';

declare global {
  interface Window {
    __TAURI_INTERNALS__?: Record<string, unknown>;
  }
}

export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export function isNativeAndroidShell(): boolean {
  if (typeof window === 'undefined') return false;
  const win = window as unknown as Record<string, unknown>;
  return Boolean(win.__VOXLOOP_NATIVE_ANDROID__ || win.VoxLoopAndroid);
}

export function setNativeAndroidWebMicActive(active: boolean): void {
  if (typeof window === 'undefined') return;
  try {
    window.VoxLoopAndroid?.setWebMicActive?.(active);
  } catch {
    // Ignore bridge errors on non-Android platforms or detached WebViews
  }
}

export function isRecordingOverlayWindow(): boolean {
  if (typeof window === 'undefined') return false;
  return new URLSearchParams(window.location.search).get('overlay') === '1';
}

export function isScreenshotNoticeWindow(): boolean {
  if (typeof window === 'undefined') return false;
  return new URLSearchParams(window.location.search).get('overlay') === 'screenshot';
}

export function detectPlatform(): PlatformKind {
  if (typeof navigator === 'undefined') return 'web';
  const ua = navigator.userAgent.toLowerCase();
  if (ua.includes('android')) return 'android';
  if (isTauri()) {
    if (ua.includes('windows') || ua.includes('win32') || ua.includes('win64')) {
      return 'windows';
    }
    if (ua.includes('macintosh') || ua.includes('mac os')) {
      return 'macos';
    }
    return 'linux';
  }
  return 'web';
}

export function defaultDeviceLabel(platform: PlatformKind): string {
  switch (platform) {
    case 'linux':
      return 'Linux desktop';
    case 'windows':
      return 'Windows desktop';
    case 'macos':
      return 'macOS desktop';
    case 'android':
      return 'Android PWA';
    case 'web':
      return 'Browser';
  }
}

export async function invokeTauri<T>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T | null> {
  if (!isTauri()) return null;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    return await invoke<T>(cmd, args);
  } catch {
    return null;
  }
}

export async function syncTauriUnreadCount(count: number): Promise<void> {
  await invokeTauri('set_unread_count', { count });
}

export async function syncTauriDnd(enabled: boolean): Promise<void> {
  await invokeTauri('set_dnd', { enabled });
}

export interface TauriPttStatus {
  backend: string;
  key: string;
  active_backend: string | null;
  detail: string | null;
  error: string | null;
}

export async function syncTauriPttConfig(
  backend: LinuxHotkeyBackend,
  key: PttKey,
): Promise<string | null> {
  if (!isTauri()) return null;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('set_ptt_config', { backend, key });
    return null;
  } catch (err) {
    return err instanceof Error ? err.message : String(err);
  }
}

export async function fetchTauriPttStatus(): Promise<TauriPttStatus | null> {
  return invokeTauri<TauriPttStatus>('get_ptt_status');
}

export async function configureTauriPttShortcut(): Promise<string | null> {
  if (!isTauri()) return null;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke<void>('configure_ptt_shortcut');
    return null;
  } catch (err) {
    return err instanceof Error ? err.message : String(err);
  }
}

export async function fetchTauriWindowMode(): Promise<WindowMode | null> {
  const mode = await invokeTauri<string>('get_window_mode');
  return mode === 'popover' || mode === 'floating' ? mode : null;
}

export async function syncTauriWindowMode(mode: WindowMode): Promise<string | null> {
  if (!isTauri()) return null;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke<WindowMode>('set_window_mode', { mode });
    return null;
  } catch (err) {
    return err instanceof Error ? err.message : String(err);
  }
}

export async function listTauriMonitors(): Promise<MonitorInfo[]> {
  const list = await invokeTauri<MonitorInfo[]>('list_monitors');
  return Array.isArray(list) ? list : [];
}

export async function fetchTauriPopoverMonitor(): Promise<string | null> {
  return invokeTauri<string | null>('get_popover_monitor');
}

export async function setTauriPopoverMonitor(monitor: string | null): Promise<string | null> {
  if (!isTauri()) return null;
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<string | null>('set_popover_monitor', { monitor });
}

export async function fetchTauriPopoverSize(): Promise<PopoverSize | null> {
  const size = await invokeTauri<string>('get_popover_size');
  return size === 'small' || size === 'medium' || size === 'large' ? size : null;
}

export async function setTauriPopoverSize(size: PopoverSize): Promise<PopoverSize> {
  if (!isTauri()) return size;
  const { invoke } = await import('@tauri-apps/api/core');
  const saved = await invoke<string>('set_popover_size', { size });
  return saved === 'small' || saved === 'medium' || saved === 'large' ? saved : size;
}

export async function setTauriRecordingIndicator(
  mode: RecordingIndicatorMode,
): Promise<{ config: DesktopConfig | null; error: string | null }> {
  if (!isTauri()) return { config: null, error: null };
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    const config = await invoke<DesktopConfig>('set_recording_indicator', { mode });
    return { config: config ?? null, error: null };
  } catch (err) {
    return {
      config: null,
      error: err instanceof Error ? err.message : String(err),
    };
  }
}

export function clampUiZoom(zoom: number): number {
  if (!Number.isFinite(zoom)) return DEFAULT_UI_ZOOM;
  const clamped = Math.max(MIN_UI_ZOOM, Math.min(MAX_UI_ZOOM, zoom));
  const stepped = Math.round(clamped * 20) / 20;
  return Math.max(MIN_UI_ZOOM, Math.min(MAX_UI_ZOOM, Math.round(stepped * 100) / 100));
}

export async function fetchTauriUiZoom(): Promise<number | null> {
  const zoom = await invokeTauri<number>('get_ui_zoom');
  return typeof zoom === 'number' && Number.isFinite(zoom) ? clampUiZoom(zoom) : null;
}

export async function setTauriUiZoom(
  zoom: number,
): Promise<{ config: DesktopConfig | null; zoom: number; error: string | null }> {
  const clamped = clampUiZoom(zoom);
  if (!isTauri()) return { config: null, zoom: clamped, error: null };
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    const config = await invoke<DesktopConfig>('set_ui_zoom', { zoom: clamped });
    const savedZoom =
      config && typeof config.ui_zoom === 'number' && Number.isFinite(config.ui_zoom)
        ? clampUiZoom(config.ui_zoom)
        : clamped;
    return { config: config ?? null, zoom: savedZoom, error: null };
  } catch (err) {
    return {
      config: null,
      zoom: clamped,
      error: err instanceof Error ? err.message : String(err),
    };
  }
}

export async function hideRecordingOverlay(): Promise<void> {
  if (!isTauri()) return;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke<void>('hide_recording_overlay');
  } catch {
    // Ignore outside desktop shell or if overlay window is absent
  }
}

export async function expandRecordingOverlayToMain(): Promise<void> {
  if (!isTauri()) return;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke<void>('expand_recording_overlay_to_main');
  } catch {
    // Ignore outside desktop shell
  }
}

export async function syncRecordingHudState(payload: RecordingHudState): Promise<void> {
  if (!isTauri()) return;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke<void>('sync_recording_hud_state', { payload });
  } catch {
    // Ignore outside desktop shell
  }
}

export async function sendRecordingHudAction(action: RecordingHudAction): Promise<void> {
  if (!isTauri()) return;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke<void>('send_recording_hud_action', { action });
  } catch {
    // Ignore outside desktop shell
  }
}

export async function subscribeRecordingHudState(
  onState: (state: RecordingHudState) => void,
): Promise<() => void> {
  if (!isTauri()) return () => {};
  try {
    const { listen } = await import('@tauri-apps/api/event');
    const unlisten = await listen<RecordingHudState>('voxloop:hud-state', (ev) => {
      if (ev.payload && typeof ev.payload === 'object') {
        onState(ev.payload);
      }
    });
    return () => {
      try {
        unlisten();
      } catch {
        // Ignore cleanup errors
      }
    };
  } catch {
    return () => {};
  }
}

export interface NativeAudioLevel {
  vuBars: number[];
  elapsedMs: number;
}

export async function hasNativeAudioCapture(): Promise<boolean> {
  const supported = await invokeTauri<boolean>('has_native_audio_capture');
  return supported === true;
}

export async function startNativeRecording(): Promise<void> {
  if (!isTauri()) {
    throw new Error('Native audio capture is unavailable outside the desktop app.');
  }
  const { invoke } = await import('@tauri-apps/api/core');
  await invoke<void>('start_native_recording');
}

export async function stopNativeRecording(): Promise<ArrayBuffer> {
  if (!isTauri()) {
    return new ArrayBuffer(0);
  }
  const { invoke } = await import('@tauri-apps/api/core');
  const data = await invoke<ArrayBuffer | Uint8Array | number[]>('stop_native_recording');
  if (data instanceof ArrayBuffer) {
    return data;
  }
  if (ArrayBuffer.isView(data)) {
    const view = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    return view.slice().buffer;
  }
  if (Array.isArray(data)) {
    return new Uint8Array(data).buffer;
  }
  return new ArrayBuffer(0);
}

export async function cancelNativeRecording(): Promise<void> {
  if (!isTauri()) return;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke<void>('cancel_native_recording');
  } catch {
    // Ignore cleanup errors outside desktop shell
  }
}

export async function subscribeNativeAudioLevel(
  onLevel: (level: NativeAudioLevel) => void,
): Promise<() => void> {
  if (!isTauri()) return () => {};
  try {
    const { listen } = await import('@tauri-apps/api/event');
    const unlisten = await listen<NativeAudioLevel>('voxloop:native-audio-level', (ev) => {
      if (ev.payload && typeof ev.payload === 'object' && Array.isArray(ev.payload.vuBars)) {
        onLevel(ev.payload);
      }
    });
    return () => {
      try {
        unlisten();
      } catch {
        // Ignore cleanup errors
      }
    };
  } catch {
    return () => {};
  }
}

export async function subscribeRecordingHudAction(
  onAction: (action: RecordingHudAction) => void,
): Promise<() => void> {
  if (!isTauri()) return () => {};
  try {
    const { listen } = await import('@tauri-apps/api/event');
    const unlisten = await listen<RecordingHudAction>('voxloop:hud-action', (ev) => {
      if (ev.payload && typeof ev.payload === 'object' && 'type' in ev.payload) {
        onAction(ev.payload);
      }
    });
    return () => {
      try {
        unlisten();
      } catch {
        // Ignore cleanup errors
      }
    };
  } catch {
    return () => {};
  }
}

export async function subscribeTauriWindowMode(
  onChange: (mode: WindowMode) => void,
): Promise<() => void> {
  const cleanups: Array<() => void> = [];

  if (isTauri()) {
    try {
      const { listen } = await import('@tauri-apps/api/event');
      const unlisten = await listen<WindowMode>('voxloop:window-mode-changed', (ev) => {
        if (ev.payload === 'popover' || ev.payload === 'floating') {
          onChange(ev.payload);
        }
      });
      cleanups.push(unlisten);
    } catch {
      // Ignore if desktop shell does not expose Tauri event plugin
    }
  }

  return () => {
    for (const fn of cleanups) {
      try {
        fn();
      } catch {
        // Ignore cleanup errors
      }
    }
  };
}

export async function subscribeTauriPtt(handlers: {
  onStart: () => void;
  onStop: () => void;
}): Promise<() => void> {
  const cleanups: Array<() => void> = [];

  if (typeof window !== 'undefined') {
    const onWinStart = () => handlers.onStart();
    const onWinStop = () => handlers.onStop();
    window.addEventListener('voxloop:ptt-start', onWinStart);
    window.addEventListener('voxloop:ptt-stop', onWinStop);
    cleanups.push(() => {
      window.removeEventListener('voxloop:ptt-start', onWinStart);
      window.removeEventListener('voxloop:ptt-stop', onWinStop);
    });
  }

  if (isTauri()) {
    try {
      const { listen } = await import('@tauri-apps/api/event');
      const unlistenStart = await listen('voxloop:ptt-start', () => {
        handlers.onStart();
      });
      const unlistenStop = await listen('voxloop:ptt-stop', () => {
        handlers.onStop();
      });
      cleanups.push(unlistenStart, unlistenStop);
    } catch {
      // Ignore if desktop shell does not expose Tauri event plugin
    }
  }

  return () => {
    for (const fn of cleanups) {
      try {
        fn();
      } catch {
        // Ignore cleanup errors
      }
    }
  };
}

export type WindowResizeDir = 'East' | 'South' | 'SouthEast';

export async function startTauriWindowDrag(): Promise<void> {
  if (!isTauri()) return;
  try {
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    await getCurrentWindow().startDragging();
  } catch {
    // Ignore outside desktop shell
  }
}

export async function setTauriWindowSize(width: number, height: number): Promise<void> {
  if (!isTauri()) return;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('set_window_size', {
      width: Math.round(width),
      height: Math.round(height),
    });
  } catch {
    // Ignore outside desktop shell
  }
}

export async function startTauriWindowResize(direction: WindowResizeDir): Promise<void> {
  if (!isTauri()) return;
  try {
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    await getCurrentWindow().startResizeDragging(direction);
  } catch {
    // Ignore outside desktop shell
  }
}

export async function minimizeTauriWindow(): Promise<void> {
  if (!isTauri()) return;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    await invoke<void>('minimize_window');
  } catch {
    // Ignore outside desktop shell
  }
}

export async function toggleMaximizeTauriWindow(): Promise<boolean> {
  if (!isTauri()) return false;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    const maximized = await invoke<boolean>('toggle_maximize_window');
    return maximized === true;
  } catch {
    return false;
  }
}

export async function isTauriWindowMaximized(): Promise<boolean> {
  const maximized = await invokeTauri<boolean>('is_window_maximized');
  return maximized === true;
}

export interface ScreenshotResponse {
  data_base64: string;
  mime: string;
  width: number | null;
  height: number | null;
  bytes: number;
  mode: string;
}

export function base64ToBlob(base64: string, mime = 'image/png'): Blob {
  const clean = base64.replace(/^data:[^;]+;base64,/, '').replace(/\s+/g, '');
  const binary = window.atob(clean);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return new Blob([bytes], { type: mime || 'image/png' });
}

export async function captureDesktopScreenshot(mode: ScreenshotMode): Promise<Blob> {
  if (!isTauri()) {
    throw new Error('Desktop screenshot capture is unavailable outside the desktop app.');
  }
  const { invoke } = await import('@tauri-apps/api/core');
  try {
    const resp = await invoke<ScreenshotResponse>('capture_screenshot', { mode });
    if (!resp || typeof resp.data_base64 !== 'string' || !resp.data_base64) {
      throw new Error('Screenshot capture returned empty image data.');
    }
    return base64ToBlob(resp.data_base64, resp.mime || 'image/png');
  } catch (err) {
    if (err instanceof Error) throw err;
    throw new Error(typeof err === 'string' && err.trim() ? err.trim() : 'Screenshot capture failed.');
  }
}

export function isSafeExternalUrl(url: string): boolean {
  const trimmed = url.trim();
  if (!trimmed || trimmed.length > 4096) return false;
  if (/[\s\u0000-\u001f\u007f]/.test(trimmed)) return false;
  if (!/^https?:\/\//i.test(trimmed)) return false;
  try {
    const parsed = new URL(trimmed);
    return (parsed.protocol === 'http:' || parsed.protocol === 'https:') && Boolean(parsed.hostname);
  } catch {
    return false;
  }
}

export async function openExternalUrl(url: string): Promise<boolean> {
  const trimmed = url.trim();
  if (!isSafeExternalUrl(trimmed)) return false;
  if (isTauri()) {
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('open_external_url', { url: trimmed });
      return true;
    } catch {
      return false;
    }
  }
  if (typeof window !== 'undefined') {
    const opened = window.open(trimmed, '_blank', 'noopener,noreferrer');
    return opened !== null;
  }
  return false;
}

export async function executeWindowAction(
  event: WindowActionEvent & { from_label?: string | null },
): Promise<WindowActionResult> {
  if (!isTauri()) {
    return {
      id: event.id,
      ok: false,
      message: 'Remote window control is unavailable outside the desktop app.',
    };
  }
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<WindowActionResult>('execute_window_action', {
    event: {
      id: event.id,
      action: event.action,
      target_device: event.target_device,
      query: event.query ?? null,
      from_peer: event.from_peer ?? null,
      from_label: event.from_label ?? null,
      created_at: event.created_at,
    },
  });
}

export async function getRemoteWindowControl(): Promise<boolean | null> {
  const enabled = await invokeTauri<boolean>('get_remote_window_control');
  return typeof enabled === 'boolean' ? enabled : null;
}

export async function setRemoteWindowControl(enabled: boolean): Promise<boolean> {
  if (!isTauri()) return enabled;
  const { invoke } = await import('@tauri-apps/api/core');
  const saved = await invoke<boolean>('set_remote_window_control', { enabled });
  return saved === true;
}
