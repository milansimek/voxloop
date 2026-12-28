import webPkg from '../../package.json';
import {
  clearAndroidNativePinnedTarget,
  normalizeAndroidBargeInMode,
  readAndroidNativeLiveTargetPreview,
  readAndroidNativeState,
  selectAndroidNativeLiveTargetOverride,
  setAndroidNativePinnedTarget,
  writeAndroidNativeLiveTargetPreview,
  type AndroidBargeInMode,
} from './androidBridge';
import {
  ApiError,
  apiUrl,
  arrayBufferToBase64Url,
  claimActiveSpeaker,
  clearSpeakerProfile,
  dismissMessage,
  enrollSpeakerSample,
  fetchConfig,
  fetchDictionary,
  fetchDispatchConfig,
  fetchSessions,
  fetchSpeakerStatus,
  fetchVoicesCatalog,
  markAllMessagesRead,
  matchDispatchTarget,
  normalizeBaseUrl,
  postWindowActionResult,
  registerDevice,
  sendDispatch,
  sendReply,
  setDeviceDnd,
  subscribeWebPush,
  transcribeAudio,
  updateDictionary,
  updateDispatchConfig,
  updateSpeakerSettings,
  updateVoiceConfig,
  uploadAttachment,
  urlBase64ToUint8Array,
  verifySpeakerSample,
} from './api';
import {
  buildSessionHistoryOptions,
  sanitizeSessionOrder,
  sortChatSessionOptions,
} from './conversation';
import {
  detectDesktopScreenshotCommand,
  screenshotModeLabel,
} from './screenshotTrigger';
import {
  formatSwitchChatMatchQuery,
  isBareSessionAddress,
  isCancelVoiceCommand,
  isUnpinVoiceCommand,
  parseSwitchChatCommand,
  resolveMatchedSwitchSession,
} from './voiceCommands';
import {
  base64ToBlob,
  captureDesktopScreenshot,
  configureTauriPttShortcut,
  defaultDeviceLabel,
  detectPlatform,
  executeWindowAction,
  fetchTauriPopoverMonitor,
  fetchTauriPopoverSize,
  fetchTauriPttStatus,
  fetchTauriWindowMode,
  getRemoteWindowControl,
  hideRecordingOverlay,
  isNativeAndroidShell,
  isSafeExternalUrl,
  isTauri,
  listTauriMonitors,
  openExternalUrl,
  setRemoteWindowControl,
  setTauriPopoverMonitor,
  setTauriPopoverSize,
  setTauriRecordingIndicator,
  syncTauriPttConfig,
  syncTauriUnreadCount,
  syncTauriWindowMode,
  type TauriPttStatus,
} from './tauri';
import {
  BLUETOOTH_WAKE_OPTIONS,
  DEFAULT_BLUETOOTH_WAKE_MS,
  DEFAULT_HANDS_FREE_SENSITIVITY,
  DEFAULT_HANDS_FREE_SILENCE_MS,
  DEFAULT_PAUSE_PRESET,
  DEFAULT_PLAYBACK_RATE,
  DEFAULT_PREVIEW_SECS,
  DEFAULT_VOICE_PROVIDER_PREFERENCE,
  DEFAULT_VOLUME,
  HANDS_FREE_SILENCE_OPTIONS,
  MAX_ATTACHMENT_BYTES,
  MAX_PENDING_ATTACHMENTS,
  MAX_TTS_SPEED,
  MIN_TTS_SPEED,
  PAUSE_PRESETS,
  PLAYBACK_RATES,
  STICKY_TARGET_TTL_MS,
  VOICE_PROVIDER_PREFERENCES,
  VOICE_SPEED_STEPS,
  isAutoPinSupersededBySticky,
  isImageAttachment,
  isNotifyFreshForAutoReply,
  normalizeHandsFreeSensitivity,
  shouldStickyOverrideNotify,
  type AppSettings,
  type AttachmentRef,
  type BluetoothWakeMs,
  type ChatSessionSortMode,
  type ComposerMode,
  type ConnectionState,
  type DeviceInfo,
  type DictionaryConfig,
  type DictionaryEntry,
  type DictionaryResponse,
  type DispatchConfigResponse,
  type DispatchMatchResponse,
  type HandsFreeSensitivity,
  type HandsFreeSilenceMs,
  type LinuxHotkeyBackend,
  type LockedReplyMessageSnapshot,
  type MonitorInfo,
  type OpenUrlEvent,
  type PausePreset,
  type PlatformKind,
  type PlaybackRate,
  type PopoverSize,
  type PreviewSecs,
  type PttKey,
  type RecordingIndicatorMode,
  type ReplyVia,
  type RoutableSession,
  type ScreenshotMode,
  type SentDispatchItem,
  type ServerConfigInfo,
  type SessionSource,
  type SpeakerProfileStatus,
  type SpeakerVerifyResponse,
  type StickyTarget,
  type StreamEvent,
  type ThemeMode,
  type TtsModelInfo,
  type UpdateDictionaryRequest,
  type UpdateSpeakerSettingsRequest,
  type UpdateVoiceConfigRequest,
  type VoiceCaptureSnapshot,
  type VoiceMessage,
  type VoicePreset,
  type VoiceProviderPreference,
  type VoicesCatalogResponse,
  type ViewMode,
  type WindowActionEvent,
  type WindowActionResult,
  type WindowMode,
} from './types';

const STORAGE_DEVICE_ID = 'voxloop.device_id';
const STORAGE_SETTINGS = 'voxloop.settings';
const STORAGE_LAST_INTRO_VOICE = 'vi_last_intro_voice';
const STORAGE_VIEW_MODE = 'voxloop.viewMode';
const STORAGE_SESSION_ORDER = 'voxloop.sessionOrder';
export const STORAGE_CHAT_SESSION_SORT_MODE = 'voxloop.chatSessionSortMode';
const STORAGE_KEEP_SCREEN_ON = 'voxloop.keepScreenOn';
const STORAGE_BARGE_IN_ENABLED = 'voxloop_barge_in_enabled';
const STORAGE_SELECTED_TV_DEVICE_ID = 'voxloop.selectedTvDeviceId';
const STORAGE_HARD_PIN_TARGET = 'voxloop_hard_pin_target';
const DEFAULT_INTRO_VOICE = 'us_warm_female';
const SPLIT_VIEW_MIN_WIDTH = 580;
const PENDING_FOLLOW_TIMEOUT_MS = 10_000;

const VALID_PTT_KEYS: readonly PttKey[] = [
  'RightAlt',
  'RightCtrl',
  'RightShift',
  'Pause',
  'F13',
  'F8',
  'Ctrl+Shift+Space',
];

function isValidPttKey(value: unknown): value is PttKey {
  return typeof value === 'string' && (VALID_PTT_KEYS as readonly string[]).includes(value);
}

const STREAM_EVENT_TYPES = [
  'queue_snapshot',
  'message_created',
  'message_audio_ready',
  'message_replied',
  'message_dismissed',
  'dispatch_sent',
  'dispatch_delivered',
  'speaker_changed',
  'dnd_changed',
  'session_order_updated',
  'open_url',
  'window_action',
] as const;

function randomId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID().slice(0, 12);
  }
  return Math.random().toString(36).slice(2, 14);
}

function loadDeviceId(platform: PlatformKind): string {
  try {
    const existing = localStorage.getItem(STORAGE_DEVICE_ID);
    if (existing && existing.trim()) return existing;
    const fresh = `${platform}-${randomId()}`;
    localStorage.setItem(STORAGE_DEVICE_ID, fresh);
    return fresh;
  } catch {
    return `${platform}-${randomId()}`;
  }
}

function clampVolume(value: unknown, fallback = DEFAULT_VOLUME): number {
  if (typeof value !== 'number' && typeof value !== 'string') return fallback;
  const num = Number(value);
  if (!Number.isFinite(num)) return fallback;
  return Math.max(0, Math.min(1, Math.round(num * 100) / 100));
}

function loadLastIntroVoice(): string {
  try {
    const raw = localStorage.getItem(STORAGE_LAST_INTRO_VOICE)?.trim();
    if (raw && raw.toLowerCase() !== 'none') {
      return raw;
    }
  } catch {
    // Ignore storage read errors
  }
  return DEFAULT_INTRO_VOICE;
}

function saveLastIntroVoice(voiceId: string): void {
  const trimmed = voiceId.trim();
  if (!trimmed || trimmed.toLowerCase() === 'none') return;
  try {
    localStorage.setItem(STORAGE_LAST_INTRO_VOICE, trimmed);
  } catch {
    // Ignore storage write errors
  }
}

function loadViewMode(): ViewMode {
  try {
    const raw = localStorage.getItem(STORAGE_VIEW_MODE);
    return raw === 'chat' ? 'chat' : 'inbox';
  } catch {
    return 'inbox';
  }
}

function saveViewMode(mode: ViewMode): void {
  try {
    localStorage.setItem(STORAGE_VIEW_MODE, mode);
  } catch {
    // Ignore storage write errors
  }
}

function loadSessionOrder(): string[] {
  try {
    const raw = localStorage.getItem(STORAGE_SESSION_ORDER);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return sanitizeSessionOrder(parsed.filter((item): item is string => typeof item === 'string'));
  } catch {
    return [];
  }
}

function saveSessionOrder(order: readonly string[]): void {
  try {
    localStorage.setItem(STORAGE_SESSION_ORDER, JSON.stringify(order));
  } catch {
    // Ignore storage write errors
  }
}

function parseChatSessionSortMode(raw: unknown): ChatSessionSortMode | null {
  if (raw === 'recent' || raw === 'custom') return raw;
  return null;
}

function loadChatSessionSortMode(savedSessionOrder: readonly string[]): {
  mode: ChatSessionSortMode;
  hasSavedPreference: boolean;
} {
  try {
    const parsed = parseChatSessionSortMode(localStorage.getItem(STORAGE_CHAT_SESSION_SORT_MODE));
    if (parsed !== null) {
      return { mode: parsed, hasSavedPreference: true };
    }
  } catch {
    // Ignore storage read errors
  }
  return {
    mode: savedSessionOrder.length > 0 ? 'custom' : 'recent',
    hasSavedPreference: false,
  };
}

function saveChatSessionSortMode(mode: ChatSessionSortMode): void {
  try {
    localStorage.setItem(STORAGE_CHAT_SESSION_SORT_MODE, mode);
  } catch {
    // Ignore storage write errors
  }
}

function saveKeepScreenOn(enabled: boolean): void {
  try {
    localStorage.setItem(STORAGE_KEEP_SCREEN_ON, enabled ? 'true' : 'false');
  } catch {
    // Ignore storage write errors
  }
}

function loadKeepScreenOn(): boolean {
  if (typeof window !== 'undefined') {
    const bridge = window.VoxLoopAndroid;
    if (bridge && typeof bridge.getKeepScreenOn === 'function') {
      try {
        const nativeEnabled = Boolean(bridge.getKeepScreenOn());
        saveKeepScreenOn(nativeEnabled);
        return nativeEnabled;
      } catch {
        // Fall through to localStorage
      }
    }
  }
  try {
    return localStorage.getItem(STORAGE_KEEP_SCREEN_ON) === 'true';
  } catch {
    return false;
  }
}

function loadBargeInEnabled(): boolean {
  try {
    const raw = localStorage.getItem(STORAGE_BARGE_IN_ENABLED);
    if (raw === 'false' || raw === '0') return false;
    if (raw === 'true' || raw === '1') return true;
  } catch {
    // Ignore storage read errors
  }
  return true;
}

function saveBargeInEnabled(enabled: boolean): void {
  try {
    localStorage.setItem(STORAGE_BARGE_IN_ENABLED, enabled ? 'true' : 'false');
  } catch {
    // Ignore storage write errors
  }
}

function loadAndroidBargeInMode(): AndroidBargeInMode {
  if (typeof window !== 'undefined') {
    const bridge = window.VoxLoopAndroid;
    if (bridge && typeof bridge.getBargeInMode === 'function') {
      try {
        const parsed = normalizeAndroidBargeInMode(bridge.getBargeInMode());
        if (parsed) return parsed;
      } catch {
        // Fall through to default
      }
    }
  }
  return 'headphones';
}

function loadSelectedTvDeviceId(): string | null {
  try {
    const raw = localStorage.getItem(STORAGE_SELECTED_TV_DEVICE_ID)?.trim();
    return raw || null;
  } catch {
    return null;
  }
}

function saveSelectedTvDeviceId(deviceId: string): void {
  const clean = deviceId.trim();
  if (!clean) return;
  try {
    localStorage.setItem(STORAGE_SELECTED_TV_DEVICE_ID, clean);
  } catch {
    // Ignore storage write errors
  }
}

interface PersistedHardPin {
  peer: string;
  source: SessionSource;
  label: string;
}

function normalizeSessionSource(raw: unknown): SessionSource {
  return raw === 'agent-bus' ? 'agent-bus' : 'voxloop';
}

function loadHardPinnedTarget(): PersistedHardPin | null {
  try {
    const raw = localStorage.getItem(STORAGE_HARD_PIN_TARGET);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<PersistedHardPin>;
    const peer = typeof parsed.peer === 'string' ? parsed.peer.trim() : '';
    if (!peer) return null;
    const source = normalizeSessionSource(parsed.source);
    const label =
      typeof parsed.label === 'string' && parsed.label.trim() ? parsed.label.trim() : peer;
    return { peer, source, label };
  } catch {
    return null;
  }
}

function saveHardPinnedTarget(pin: PersistedHardPin | null): void {
  try {
    if (!pin) {
      localStorage.removeItem(STORAGE_HARD_PIN_TARGET);
      return;
    }
    localStorage.setItem(STORAGE_HARD_PIN_TARGET, JSON.stringify(pin));
  } catch {
    // Ignore storage write errors
  }
}

function defaultSettings(platform: PlatformKind): AppSettings {
  return {
    previewSecs: DEFAULT_PREVIEW_SECS,
    stripFillers: true,
    playbackRate: DEFAULT_PLAYBACK_RATE,
    volume: DEFAULT_VOLUME,
    bluetoothWakeMs:
      platform === 'linux' || platform === 'windows' || platform === 'macos'
        ? DEFAULT_BLUETOOTH_WAKE_MS
        : 0,
    theme: 'system',
    serverUrl: '',
    linuxHotkeyBackend: 'evdev',
    pttKey: platform === 'macos' ? 'Ctrl+Shift+Space' : 'RightAlt',
    windowMode: 'popover',
    recordingIndicator: 'full',
    speechCaptionBalloon: true,
    allowRemoteOpen: true,
    handsFreeSilenceMs: DEFAULT_HANDS_FREE_SILENCE_MS,
    handsFreeSensitivity: DEFAULT_HANDS_FREE_SENSITIVITY,
    liveTargetPreview: true,
    chatFollowOutgoing: true,
    chatFollowIncoming: false,
  };
}

function normalizePlaybackRate(value: unknown): PlaybackRate | null {
  if (typeof value !== 'number' && typeof value !== 'string') return null;
  if (typeof value === 'string' && !value.trim()) return null;
  const parsed = Number(value);
  if (!Number.isFinite(parsed)) return null;
  const rounded = Math.round(parsed * 100) / 100;
  if (Math.abs(parsed - rounded) > 1e-4) return null;
  return (PLAYBACK_RATES as readonly number[]).includes(rounded) ? (rounded as PlaybackRate) : null;
}

function syncNativePlaybackRate(rate: PlaybackRate): void {
  if (typeof window === 'undefined') return;
  const bridge = window.VoxLoopAndroid;
  if (!bridge || typeof bridge.setPlaybackRate !== 'function') return;
  try {
    bridge.setPlaybackRate(rate);
  } catch {
    // Ignore bridge errors
  }
}

function loadSettings(platform: PlatformKind): {
  settings: AppSettings;
  hasSavedPlaybackRate: boolean;
} {
  const defaults = defaultSettings(platform);
  try {
    const raw = localStorage.getItem(STORAGE_SETTINGS);
    if (!raw) return { settings: defaults, hasSavedPlaybackRate: false };
    const parsed = JSON.parse(raw) as Partial<AppSettings>;
    const validPreview = [0, 2, 5, 10, -1].includes(Number(parsed.previewSecs))
      ? (Number(parsed.previewSecs) as PreviewSecs)
      : defaults.previewSecs;
    const parsedPlaybackRate = normalizePlaybackRate(parsed.playbackRate);
    const validRate = parsedPlaybackRate ?? defaults.playbackRate;
    const parsedWake =
      parsed.bluetoothWakeMs !== undefined && parsed.bluetoothWakeMs !== null
        ? Number(parsed.bluetoothWakeMs)
        : Number.NaN;
    const validWake: BluetoothWakeMs = (BLUETOOTH_WAKE_OPTIONS as readonly number[]).includes(
      parsedWake,
    )
      ? (parsedWake as BluetoothWakeMs)
      : defaults.bluetoothWakeMs;
    const validTheme: ThemeMode =
      parsed.theme === 'light' || parsed.theme === 'dark' || parsed.theme === 'system'
        ? parsed.theme
        : defaults.theme;
    const validBackend: LinuxHotkeyBackend =
      parsed.linuxHotkeyBackend === 'portal' || parsed.linuxHotkeyBackend === 'evdev'
        ? parsed.linuxHotkeyBackend
        : defaults.linuxHotkeyBackend;
    const validKey: PttKey = isValidPttKey(parsed.pttKey) ? parsed.pttKey : defaults.pttKey;
    const validWindowMode: WindowMode =
      parsed.windowMode === 'popover' || parsed.windowMode === 'floating'
        ? parsed.windowMode
        : defaults.windowMode;
    const validRecordingIndicator: RecordingIndicatorMode =
      parsed.recordingIndicator === 'full' ||
      parsed.recordingIndicator === 'compact' ||
      parsed.recordingIndicator === 'pill'
        ? parsed.recordingIndicator
        : defaults.recordingIndicator;
    const rawSilenceMs = Number(parsed.handsFreeSilenceMs);
    // Existing browsers may have 1500ms persisted in localStorage; map to 2000ms.
    const parsedSilenceMs = rawSilenceMs === 1500 ? 2000 : rawSilenceMs;
    const validSilenceMs: HandsFreeSilenceMs = (
      HANDS_FREE_SILENCE_OPTIONS as readonly number[]
    ).includes(parsedSilenceMs)
      ? (parsedSilenceMs as HandsFreeSilenceMs)
      : defaults.handsFreeSilenceMs;
    const validSensitivity: HandsFreeSensitivity =
      normalizeHandsFreeSensitivity(parsed.handsFreeSensitivity) ?? defaults.handsFreeSensitivity;

    return {
      settings: {
        previewSecs: validPreview,
        stripFillers:
          typeof parsed.stripFillers === 'boolean' ? parsed.stripFillers : defaults.stripFillers,
        playbackRate: validRate,
        volume: clampVolume(parsed.volume, defaults.volume),
        bluetoothWakeMs: validWake,
        theme: validTheme,
        serverUrl: typeof parsed.serverUrl === 'string' ? parsed.serverUrl : defaults.serverUrl,
        linuxHotkeyBackend: validBackend,
        pttKey: validKey,
        windowMode: validWindowMode,
        recordingIndicator: validRecordingIndicator,
        speechCaptionBalloon:
          typeof parsed.speechCaptionBalloon === 'boolean'
            ? parsed.speechCaptionBalloon
            : defaults.speechCaptionBalloon,
        allowRemoteOpen:
          typeof parsed.allowRemoteOpen === 'boolean'
            ? parsed.allowRemoteOpen
            : defaults.allowRemoteOpen,
        handsFreeSilenceMs: validSilenceMs,
        handsFreeSensitivity: validSensitivity,
        liveTargetPreview:
          typeof parsed.liveTargetPreview === 'boolean'
            ? parsed.liveTargetPreview
            : defaults.liveTargetPreview,
        chatFollowOutgoing:
          typeof parsed.chatFollowOutgoing === 'boolean'
            ? parsed.chatFollowOutgoing
            : defaults.chatFollowOutgoing,
        chatFollowIncoming:
          typeof parsed.chatFollowIncoming === 'boolean'
            ? parsed.chatFollowIncoming
            : defaults.chatFollowIncoming,
      },
      hasSavedPlaybackRate: parsedPlaybackRate !== null,
    };
  } catch {
    return { settings: defaults, hasSavedPlaybackRate: false };
  }
}

function saveSettings(settings: AppSettings): void {
  try {
    localStorage.setItem(STORAGE_SETTINGS, JSON.stringify(settings));
  } catch {
    // Ignore private browsing storage errors
  }
}

export function applyTheme(theme: ThemeMode): void {
  if (typeof document === 'undefined') return;
  const root = document.documentElement;
  if (theme === 'system') {
    delete root.dataset.theme;
  } else {
    root.dataset.theme = theme;
  }
}

function normalizeVoiceSetting(
  raw: string | null | undefined,
  emptySentinel: 'auto' | 'none',
): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed || trimmed.toLowerCase() === emptySentinel) return null;
  return trimmed;
}

function normalizePausePreset(raw: unknown): PausePreset | null {
  if (typeof raw !== 'string') return null;
  const norm = raw.trim().toLowerCase();
  return (PAUSE_PRESETS as readonly string[]).includes(norm) ? (norm as PausePreset) : null;
}

function normalizeVoiceProviderPreference(raw: unknown): VoiceProviderPreference | null {
  if (typeof raw !== 'string') return null;
  const norm = raw.trim().toLowerCase();
  return (VOICE_PROVIDER_PREFERENCES as readonly string[]).includes(norm)
    ? (norm as VoiceProviderPreference)
    : null;
}

function stripVoicePrefix(id: string): string {
  return id.replace(/^[a-z]{2}_/, '');
}

function computeMessageAgeSecs(createdAt: string, nowMs = Date.now()): number | null {
  const ts = Date.parse(createdAt);
  if (Number.isNaN(ts)) return null;
  return Math.max(0, Math.floor((nowMs - ts) / 1000));
}

export function compareCreatedDesc(aIso: string, bIso: string): number {
  const aTs = Date.parse(aIso);
  const bTs = Date.parse(bIso);
  if (!Number.isNaN(aTs) && !Number.isNaN(bTs) && aTs !== bTs) {
    return bTs - aTs;
  }
  return bIso.localeCompare(aIso);
}

export function formatVoiceSpeed(speed: number): string {
  const hundredths = Math.round(speed * 100);
  const value = hundredths / 100;
  return `${hundredths % 10 === 0 ? value.toFixed(1) : value.toFixed(2)}×`;
}

export function findVoicePreset(
  presets: VoicePreset[],
  voiceId: string | null | undefined,
): VoicePreset | undefined {
  if (!voiceId) return undefined;
  const norm = voiceId.trim().toLowerCase();
  if (!norm) return undefined;
  const exact = presets.find((preset) => preset.id.toLowerCase() === norm);
  if (exact) return exact;
  const stripped = stripVoicePrefix(norm);
  return presets.find((preset) => {
    const candidate = preset.id.toLowerCase();
    return candidate === stripped || stripVoicePrefix(candidate) === stripped;
  });
}

function describeAttachmentCount(attachments: AttachmentRef[]): string {
  const n = attachments.length;
  if (n === 0) return '';
  const allImages = attachments.every((att) => isImageAttachment(att));
  if (allImages) return n === 1 ? '1 image' : `${n} images`;
  const anyImages = attachments.some((att) => isImageAttachment(att));
  if (!anyImages) return n === 1 ? '1 file' : `${n} files`;
  return n === 1 ? '1 attachment' : `${n} attachments`;
}

function parseTimestampMs(iso: string | null | undefined): number {
  if (!iso) return Number.NaN;
  const ts = Date.parse(iso);
  return Number.isFinite(ts) ? ts : Number.NaN;
}

export function selectRecentQuickPickSessions(
  sessions: readonly RoutableSession[],
  messages: readonly VoiceMessage[],
  dispatches: readonly SentDispatchItem[],
  activePeer: string | null | undefined,
  nicknames: Readonly<Record<string, string>> = {},
  limit = 3,
): RoutableSession[] {
  if (limit <= 0 || sessions.length === 0) return [];

  const mergeLastInteractionAt = (
    winner: RoutableSession,
    other: RoutableSession,
  ): RoutableSession => {
    const winTs = parseTimestampMs(winner.last_interaction_at);
    const otherTs = parseTimestampMs(other.last_interaction_at);
    if (!Number.isNaN(otherTs) && (Number.isNaN(winTs) || otherTs > winTs)) {
      return { ...winner, last_interaction_at: other.last_interaction_at };
    }
    return winner;
  };

  const deduped = new Map<string, RoutableSession>();
  for (const session of sessions) {
    const peer = session.peer.trim();
    if (!peer) continue;
    const prev = deduped.get(peer);
    if (!prev) {
      deduped.set(peer, session);
      continue;
    }
    let winner = prev;
    let other = session;
    if (session.listening !== prev.listening) {
      if (session.listening) {
        winner = session;
        other = prev;
      }
    } else if (compareCreatedDesc(session.last_seen_at, prev.last_seen_at) < 0) {
      winner = session;
      other = prev;
    }
    deduped.set(peer, mergeLastInteractionAt(winner, other));
  }

  const withNickname = (session: RoutableSession): RoutableSession => {
    const existing = session.nickname?.trim();
    if (existing) return session;
    const mapped = nicknames[session.peer]?.trim();
    return mapped ? { ...session, nickname: mapped } : session;
  };

  const interactionTs = new Map<string, number>();
  const bumpInteraction = (peer: string | null | undefined, iso: string | null | undefined) => {
    const cleanPeer = peer?.trim();
    if (!cleanPeer) return;
    const ts = parseTimestampMs(iso);
    if (Number.isNaN(ts)) return;
    const prev = interactionTs.get(cleanPeer);
    if (prev === undefined || ts > prev) {
      interactionTs.set(cleanPeer, ts);
    }
  };

  for (const session of deduped.values()) {
    bumpInteraction(session.peer, session.last_interaction_at);
  }
  for (const msg of messages) {
    bumpInteraction(msg.agent_peer, msg.replied_at);
    bumpInteraction(msg.agent_peer, msg.created_at);
  }
  for (const disp of dispatches) {
    bumpInteraction(disp.peer, disp.delivered_at);
    bumpInteraction(disp.peer, disp.created_at);
  }

  const sorted = Array.from(deduped.values()).sort((a, b) => {
    const aInt = interactionTs.get(a.peer.trim()) ?? -1;
    const bInt = interactionTs.get(b.peer.trim()) ?? -1;
    if (aInt !== bInt) return bInt - aInt;
    if (a.listening !== b.listening) return a.listening ? -1 : 1;
    const seenCmp = compareCreatedDesc(a.last_seen_at, b.last_seen_at);
    if (seenCmp !== 0) return seenCmp;
    return a.peer.localeCompare(b.peer);
  });

  const result = sorted.slice(0, limit);
  const cleanActivePeer = activePeer?.trim() || null;
  if (cleanActivePeer) {
    const activeSession = deduped.get(cleanActivePeer);
    if (activeSession && !result.some((s) => s.peer.trim() === cleanActivePeer)) {
      if (result.length >= limit) {
        result.pop();
      }
      result.unshift(activeSession);
    }
  }

  return result.map(withNickname);
}

export class VoxLoopStore {
  readonly platform: PlatformKind;
  readonly deviceId: string;
  readonly deviceLabel: string;
  readonly desktopRuntime: boolean;

  get nativeAndroidRuntime(): boolean {
    return isNativeAndroidShell();
  }

  settings = $state<AppSettings>({
    previewSecs: DEFAULT_PREVIEW_SECS,
    stripFillers: true,
    playbackRate: DEFAULT_PLAYBACK_RATE,
    volume: DEFAULT_VOLUME,
    bluetoothWakeMs: DEFAULT_BLUETOOTH_WAKE_MS,
    theme: 'system',
    serverUrl: '',
    linuxHotkeyBackend: 'evdev',
    pttKey: 'RightAlt',
    windowMode: 'popover',
    recordingIndicator: 'full',
    speechCaptionBalloon: true,
    allowRemoteOpen: true,
    handsFreeSilenceMs: DEFAULT_HANDS_FREE_SILENCE_MS,
    handsFreeSensitivity: DEFAULT_HANDS_FREE_SENSITIVITY,
    liveTargetPreview: true,
    chatFollowOutgoing: true,
    chatFollowIncoming: false,
  });

  messages = $state<VoiceMessage[]>([]);
  dispatches = $state<SentDispatchItem[]>([]);
  sessions = $state<RoutableSession[]>([]);
  sessionsLoading = $state(false);
  composerModePreference = $state<ComposerMode>('reply');
  hardPinnedSession = $state<RoutableSession | null>(null);
  pinnedDispatchTarget = $state<RoutableSession | null>(null);
  stickyTarget = $state<StickyTarget | null>(null);
  defaultDispatchTarget = $state<string | null>(null);
  defaultDispatchSaving = $state(false);
  friendlyNamesEnabled = $state(false);
  sessionNicknames = $state<Record<string, string>>({});
  friendlyNamesSaving = $state(false);
  devices = $state<DeviceInfo[]>([]);
  activeSpeakerDeviceId = $state<string | null>(null);
  unreadCount = $state(0);
  selectedMessageId = $state<string | null>(null);
  selectedDispatchId = $state<string | null>(null);
  activeThreadPeer = $state<string | null>(null);
  viewMode = $state<ViewMode>('inbox');
  keepScreenOn = $state(false);
  bargeInEnabled = $state(true);
  androidBargeInMode = $state<AndroidBargeInMode>('headphones');
  sessionOrder = $state<string[]>([]);
  chatSessionSortMode = $state<ChatSessionSortMode>('recent');
  connectionState = $state<ConnectionState>('connecting');
  serverConfig = $state<ServerConfigInfo | null>(null);
  configError = $state<string | null>(null);
  activeTab = $state<'queue' | 'sessions'>('queue');
  voicePresets = $state<VoicePreset[]>([]);
  activeDefaultVoice = $state<string | null>(null);
  activeIntroVoice = $state<string | null>(null);
  lastIntroVoice = $state<string>(DEFAULT_INTRO_VOICE);
  voiceSpeeds = $state<Record<string, number>>({});
  sessionVoices = $state<Record<string, string>>({});
  sessionSpeeds = $state<Record<string, number>>({});
  activeVoiceModel = $state<string | null>(null);
  voiceModels = $state<TtsModelInfo[]>([]);
  activePausePreset = $state<PausePreset>(DEFAULT_PAUSE_PRESET);
  preferredVoiceProvider = $state<VoiceProviderPreference>(DEFAULT_VOICE_PROVIDER_PREFERENCE);
  voiceTtsProvider = $state<string | null>(null);
  pausePresetAvailable = $state(false);
  voiceModelSwitching = $state(false);
  voicesLoading = $state(false);
  voicesSaving = $state(false);
  voicesError = $state<string | null>(null);
  pttStatus = $state<TauriPttStatus | null>(null);
  pttConfiguring = $state(false);
  recordingIndicatorSaving = $state(false);
  monitors = $state<MonitorInfo[]>([]);
  popoverMonitor = $state<string | null>(null);
  monitorsLoading = $state(false);
  monitorsSaving = $state(false);
  popoverSize = $state<PopoverSize>('medium');
  popoverSizeSaving = $state(false);
  remoteWindowControl = $state(true);
  remoteWindowControlSaving = $state(false);

  settingsOpen = $state(false);
  tvRemoteOpen = $state(false);
  private preferredTvDeviceId = $state<string | null>(null);
  replyBusy = $state(false);
  markingAllRead = $state(false);
  toast = $state<{ text: string; tone: 'info' | 'ok' | 'error' } | null>(null);
  pendingOpenUrl = $state<OpenUrlEvent | null>(null);
  pendingAttachments = $state<AttachmentRef[]>([]);
  capturingScreenshot = $state(false);
  uploadingAttachment = $state(false);
  lightboxAttachment = $state<AttachmentRef | null>(null);

  pushSupported = $state(false);
  pushSubscribed = $state(false);
  pushBusy = $state(false);
  pushError = $state<string | null>(null);

  handsFreePhase = $state<'idle' | 'transcribing' | 'sending'>('idle');
  handsFreePendingTranscript = $state('');
  handsFreeLockedCapture = $state<VoiceCaptureSnapshot | null>(null);
  liveTargetPeer = $state<string | null>(null);
  liveTargetLabel = $state<string | null>(null);
  liveTargetSource = $state<'baseline' | 'probe' | 'manual' | null>(null);
  liveTargetOverrideSession = $state<RoutableSession | null>(null);
  lastHandsFreeSent = $state<{
    seq: number;
    text: string;
    targetLabel: string | null;
  } | null>(null);
  handsFreeNotice = $state<{ text: string; tone: 'info' | 'warn' | 'ok' | 'error' } | null>(null);
  speakerRecordingActive = $state(false);
  speakerStatus = $state<SpeakerProfileStatus | null>(null);
  speakerLoading = $state(false);
  speakerSaving = $state(false);
  speakerUnavailable = $state(false);
  speakerError = $state<string | null>(null);
  dictionaryConfig = $state<DictionaryConfig | null>(null);
  dictionaryBuiltinEntries = $state<DictionaryEntry[]>([]);
  dictionaryLoading = $state(false);
  dictionarySaving = $state(false);
  dictionaryUnavailable = $state(false);
  dictionaryError = $state<string | null>(null);

  private eventSource: EventSource | null = null;
  private reconnectTimer: number | null = null;
  private reconnectAttempt = 0;
  private lastStreamActivityAt = 0;
  private streamWatchdogTimer: number | null = null;
  private toastTimer: number | null = null;
  private stickyTargetTimer: number | null = null;
  private handsFreeNoticeTimer: number | null = null;
  private handsFreeSpeakingSnapshot: VoiceCaptureSnapshot | null = null;
  private handsFreeQueue: Array<{ wavBlob: Blob; snapshot: VoiceCaptureSnapshot }> = [];
  private handsFreeDraining = false;
  private handsFreeSentSeq = 0;
  private handsFreeCancelGen = 0;
  private handsFreeSpeechGen = 0;
  private handsFreeAbortController: AbortController | null = null;
  private liveTargetProbeAbortController: AbortController | null = null;
  private externalVoiceCaptureProvider: (() => VoiceCaptureSnapshot | null) | null = null;
  private externalAudioPlaybackProvider: (() => ReadonlySet<string>) | null = null;
  private externalPlaybackActive = false;
  private activePlaybackMessageId: string | null = null;
  private pendingFollowMessageId: string | null = null;
  private pendingFollowTimer: number | null = null;
  private lastPlaybackFollowMessageId: string | null = null;
  private pttPollTimers: number[] = [];
  private recentOpenUrls = new Map<string, number>();
  private pendingDeepLinkId: string | null = null;
  private messageCreatedListener: ((msg: VoiceMessage) => void) | null = null;
  private messageRemovedListener: ((id: string) => void) | null = null;
  private messageAudioReadyListener:
    | ((
        id: string,
        audioUrl: string | null,
        durationMs: number | null,
        error?: string | null,
      ) => void)
    | null = null;
  private disposed = false;
  private sharedAttachmentBound = false;
  private threadAutoPinnedPeer: string | null = null;
  private threadAutoPinnedAt: number | null = null;
  private sessionOrderMutationSeq = 0;
  private hasSavedChatSessionSortMode = false;
  private wakeLockSentinel: WakeLockSentinel | null = null;
  private wakeLockRequestSeq = 0;
  private wakeLockRequesting = false;
  private keepScreenOnVisibilityBound = false;
  private keepScreenOnSyncedOnStartup = false;

  private readonly handleKeepScreenOnVisibilityChange = (): void => {
    if (this.disposed || !this.keepScreenOn) return;
    if (typeof document !== 'undefined' && document.visibilityState === 'visible') {
      this.syncKeepScreenOn();
    }
  };

  private readonly handleSharedAttachmentEvent = (ev: Event): void => {
    if (this.disposed) return;
    const detail = (ev as CustomEvent<unknown>).detail;
    if (!detail || typeof detail !== 'object') return;

    const record = detail as Record<string, unknown>;

    const tryPushRef = (candidate: unknown): boolean => {
      if (!candidate || typeof candidate !== 'object') return false;
      const obj = candidate as Record<string, unknown>;
      if (typeof obj.id !== 'string' || !obj.id.trim() || typeof obj.url !== 'string' || !obj.url.trim()) {
        return false;
      }
      const hasDimensions =
        typeof obj.width === 'number' &&
        Number.isFinite(obj.width) &&
        typeof obj.height === 'number' &&
        Number.isFinite(obj.height);
      const ref: AttachmentRef = {
        id: obj.id.trim(),
        url: obj.url.trim(),
        mime:
          typeof obj.mime === 'string' && obj.mime.trim()
            ? obj.mime.trim()
            : hasDimensions
              ? 'image/png'
              : 'application/octet-stream',
        ...(typeof obj.filename === 'string' && obj.filename.trim()
          ? { filename: obj.filename.trim() }
          : {}),
        ...(typeof obj.width === 'number' && Number.isFinite(obj.width) ? { width: obj.width } : {}),
        ...(typeof obj.height === 'number' && Number.isFinite(obj.height) ? { height: obj.height } : {}),
        bytes: typeof obj.bytes === 'number' && Number.isFinite(obj.bytes) ? obj.bytes : 0,
        ...(typeof obj.local_path === 'string' && obj.local_path.trim()
          ? { local_path: obj.local_path.trim() }
          : {}),
      };
      return this.addPendingAttachment(ref);
    };

    if (Array.isArray(record.attachments)) {
      let added = 0;
      for (const item of record.attachments) {
        if (tryPushRef(item)) added += 1;
      }
      if (added > 0) {
        this.showToast(
          added === 1 ? 'Shared attachment added.' : `Added ${added} shared attachments.`,
          'ok',
        );
      }
      return;
    }

    if (record.attachment && tryPushRef(record.attachment)) {
      this.showToast('Shared attachment added.', 'ok');
      return;
    }

    if (tryPushRef(record)) {
      this.showToast('Shared attachment added.', 'ok');
      return;
    }

    const base64 =
      typeof record.data_base64 === 'string'
        ? record.data_base64
        : typeof record.base64 === 'string'
          ? record.base64
          : null;
    if (base64 && base64.trim()) {
      const mime =
        typeof record.mime === 'string' && record.mime.trim()
          ? record.mime.trim()
          : 'application/octet-stream';
      const filename =
        typeof record.filename === 'string' && record.filename.trim()
          ? record.filename.trim()
          : undefined;
      try {
        const blob = base64ToBlob(base64, mime);
        void this.addAttachmentFromBlob(blob, filename);
      } catch {
        this.showToast('Could not read shared attachment.', 'error');
      }
    }
  };

  constructor() {
    this.desktopRuntime = isTauri();
    this.platform = detectPlatform();
    this.deviceId = loadDeviceId(this.platform);
    this.deviceLabel = defaultDeviceLabel(this.platform);
    const loadedSettings = loadSettings(this.platform);
    this.settings = loadedSettings.settings;
    if (this.nativeAndroidRuntime) {
      const nativePreview = readAndroidNativeLiveTargetPreview();
      if (nativePreview !== null && nativePreview !== this.settings.liveTargetPreview) {
        this.settings = { ...this.settings, liveTargetPreview: nativePreview };
        saveSettings(this.settings);
      }
    }
    this.syncInitialAndroidPlaybackRate(loadedSettings.hasSavedPlaybackRate);
    this.lastIntroVoice = loadLastIntroVoice();
    this.viewMode = loadViewMode();
    this.sessionOrder = loadSessionOrder();
    const initialChatSort = loadChatSessionSortMode(this.sessionOrder);
    this.chatSessionSortMode = initialChatSort.mode;
    this.hasSavedChatSessionSortMode = initialChatSort.hasSavedPreference;
    this.keepScreenOn = loadKeepScreenOn();
    this.bargeInEnabled = loadBargeInEnabled();
    this.androidBargeInMode = loadAndroidBargeInMode();
    this.preferredTvDeviceId = loadSelectedTvDeviceId();
    const initialNativeState = this.nativeAndroidRuntime ? readAndroidNativeState() : null;
    if (initialNativeState) {
      this.syncHardPinFromNative(
        initialNativeState.pinnedPeer ?? null,
        initialNativeState.pinnedLabel ?? null,
        initialNativeState.pinnedSource ?? null,
      );
    } else {
      const savedHardPin = loadHardPinnedTarget();
      if (savedHardPin) {
        this.hardPinnedSession = this.resolveSessionForPeer(
          savedHardPin.peer,
          savedHardPin.source,
          savedHardPin.label,
        );
      }
    }
    applyTheme(this.settings.theme);

    if (this.keepScreenOn) {
      this.syncKeepScreenOn();
      this.keepScreenOnSyncedOnStartup = true;
    }

    if (typeof window !== 'undefined') {
      const params = new URLSearchParams(window.location.search);
      const msgParam = params.get('msg');
      if (msgParam) {
        this.pendingDeepLinkId = msgParam;
      }
      this.pushSupported =
        !this.desktopRuntime &&
        'serviceWorker' in navigator &&
        'PushManager' in window &&
        'Notification' in window;
    }
  }

  get baseUrl(): string {
    return normalizeBaseUrl(this.settings.serverUrl);
  }

  get isActiveSpeaker(): boolean {
    return this.activeSpeakerDeviceId === this.deviceId;
  }

  get myDevice(): DeviceInfo | undefined {
    return this.devices.find((d) => d.device_id === this.deviceId);
  }

  get connectedDevices(): DeviceInfo[] {
    return this.devices
      .filter((d) => d.online === true)
      .sort((a, b) => {
        const aActive = this.activeSpeakerDeviceId
          ? a.device_id === this.activeSpeakerDeviceId
          : a.is_active_speaker;
        const bActive = this.activeSpeakerDeviceId
          ? b.device_id === this.activeSpeakerDeviceId
          : b.is_active_speaker;
        if (aActive !== bActive) return aActive ? -1 : 1;
        return compareCreatedDesc(a.last_seen_at, b.last_seen_at);
      });
  }

  get tvDevices(): DeviceInfo[] {
    return this.devices
      .filter((d) => d.platform === 'tv')
      .sort((a, b) => {
        const aOnline = a.online === true;
        const bOnline = b.online === true;
        if (aOnline !== bOnline) return aOnline ? -1 : 1;
        return compareCreatedDesc(a.last_seen_at, b.last_seen_at);
      });
  }

  get selectedTvDeviceId(): string | null {
    const tvs = this.tvDevices;
    if (tvs.length === 0) return null;
    if (this.preferredTvDeviceId) {
      const matched = tvs.find((d) => d.device_id === this.preferredTvDeviceId);
      if (matched) return matched.device_id;
    }
    return tvs[0].device_id;
  }

  get selectedTvDevice(): DeviceInfo | undefined {
    const id = this.selectedTvDeviceId;
    if (!id) return undefined;
    return this.tvDevices.find((d) => d.device_id === id);
  }

  selectTvDevice(deviceId: string): void {
    const clean = deviceId.trim();
    if (!clean) return;
    this.preferredTvDeviceId = clean;
    saveSelectedTvDeviceId(clean);
  }

  openTvRemote(deviceId?: string): void {
    if (deviceId) {
      this.selectTvDevice(deviceId);
    }
    this.tvRemoteOpen = true;
  }

  closeTvRemote(): void {
    this.tvRemoteOpen = false;
  }

  toggleTvRemote(): void {
    this.tvRemoteOpen = !this.tvRemoteOpen;
  }

  get isDnd(): boolean {
    return this.myDevice?.dnd_enabled ?? false;
  }

  get waitingMessages(): VoiceMessage[] {
    return this.messages.filter((m) => m.status === 'waiting');
  }

  get waitingAskMessages(): VoiceMessage[] {
    return this.messages.filter((m) => m.status === 'waiting' && m.mode === 'ask');
  }

  get resolvedMessages(): VoiceMessage[] {
    return this.messages.filter((m) => m.status !== 'waiting');
  }

  get activeDispatch(): SentDispatchItem | undefined {
    if (!this.selectedDispatchId) return undefined;
    return this.dispatches.find((d) => d.id === this.selectedDispatchId);
  }

  get activeMessage(): VoiceMessage | undefined {
    if (this.selectedMessageId) {
      const found = this.messages.find((m) => m.id === this.selectedMessageId);
      if (found) return found;
    }
    return this.waitingAskMessages[0] ?? this.messages[0];
  }

  get canReplyToActive(): boolean {
    if (this.activeThreadPeer) {
      return Boolean(
        !this.activeDispatch &&
          this.activeMessage &&
          this.activeMessage.agent_peer === this.activeThreadPeer &&
          this.activeMessage.status === 'waiting',
      );
    }
    return Boolean(!this.activeDispatch && this.activeMessage && this.activeMessage.status === 'waiting');
  }

  get composerMode(): ComposerMode {
    return this.canReplyToActive ? this.composerModePreference : 'dispatch';
  }

  get canCompose(): boolean {
    return !this.desktopRuntime || Boolean(this.baseUrl);
  }

  get listeningSessionsCount(): number {
    return this.sessions.filter((s) => s.listening).length;
  }

  get hardPinnedLabel(): string | null {
    if (!this.hardPinnedSession) return null;
    return this.formatHandsFreeSessionLabel(this.hardPinnedSession);
  }

  get isIntroMuted(): boolean {
    return this.activeIntroVoice === null;
  }

  get rememberedIntroVoice(): string {
    return this.activeIntroVoice ?? this.lastIntroVoice;
  }

  get showPausePresetControl(): boolean {
    const provider = (this.voiceTtsProvider ?? this.serverConfig?.tts_provider ?? '')
      .trim()
      .toLowerCase();
    return (
      this.pausePresetAvailable ||
      provider === 'openai_compat' ||
      provider === 'qwen3_tts' ||
      provider === 'qwen3-tts'
    );
  }

  setLifecycleListeners(listeners: {
    onMessageCreated?: (msg: VoiceMessage) => void;
    onMessageResolved?: (id: string) => void;
    onMessageAudioReady?: (
      id: string,
      audioUrl: string | null,
      durationMs: number | null,
      error?: string | null,
    ) => void;
  }): void {
    this.messageCreatedListener = listeners.onMessageCreated ?? null;
    this.messageRemovedListener = listeners.onMessageResolved ?? null;
    this.messageAudioReadyListener = listeners.onMessageAudioReady ?? null;
  }

  setExternalVoiceCaptureProvider(provider: (() => VoiceCaptureSnapshot | null) | null): void {
    this.externalVoiceCaptureProvider = provider;
  }

  setExternalAudioPlaybackProvider(provider: (() => ReadonlySet<string>) | null): void {
    this.externalAudioPlaybackProvider = provider;
  }

  private clearPendingFollow(): void {
    this.pendingFollowMessageId = null;
    if (this.pendingFollowTimer !== null) {
      window.clearTimeout(this.pendingFollowTimer);
      this.pendingFollowTimer = null;
    }
  }

  private setPendingFollow(messageId: string): void {
    this.clearPendingFollow();
    this.pendingFollowMessageId = messageId;
    if (typeof window !== 'undefined' && typeof window.setTimeout === 'function') {
      this.pendingFollowTimer = window.setTimeout(() => {
        this.pendingFollowTimer = null;
        if (this.pendingFollowMessageId === messageId) {
          this.pendingFollowMessageId = null;
        }
      }, PENDING_FOLLOW_TIMEOUT_MS);
    }
  }

  private hasActivePendingFollow(): boolean {
    if (!this.pendingFollowMessageId) return false;
    const msg = this.getMessageById(this.pendingFollowMessageId);
    if (!msg || msg.status !== 'waiting') {
      this.clearPendingFollow();
      return false;
    }
    return true;
  }

  private isPlaybackBusyForAutoFollow(): boolean {
    if (!this.isActiveSpeaker || this.isDnd) {
      return false;
    }
    if (this.externalPlaybackActive) {
      return true;
    }
    const pendingIds = this.externalAudioPlaybackProvider?.();
    if (pendingIds && pendingIds.size > 0) {
      return true;
    }
    return this.hasActivePendingFollow();
  }

  private canAutoFollowIncomingChat(): boolean {
    return Boolean(
      this.viewMode === 'chat' &&
        !this.settingsOpen &&
        !this.hardPinnedSession &&
        this.settings.chatFollowIncoming &&
        !this.isVoiceCaptureLocked(),
    );
  }

  private maybeFollowPlaybackMessage(messageId: string): void {
    if (this.lastPlaybackFollowMessageId === messageId) {
      return;
    }
    const msg = this.getMessageById(messageId);
    if (!msg) {
      return;
    }
    this.lastPlaybackFollowMessageId = messageId;
    if (!this.canAutoFollowIncomingChat()) {
      return;
    }
    const peer = msg.agent_peer?.trim();
    if (peer && peer !== this.activeThreadPeer) {
      this.selectChatSession(peer);
    }
  }

  syncPlaybackState(
    playingMessageId: string | null,
    isPlaybackBusy = Boolean(playingMessageId),
  ): void {
    const cleanId = playingMessageId?.trim() || null;
    this.externalPlaybackActive = Boolean(isPlaybackBusy || cleanId);
    this.activePlaybackMessageId = cleanId;

    if (cleanId) {
      if (this.pendingFollowMessageId) {
        this.clearPendingFollow();
      }
      this.maybeFollowPlaybackMessage(cleanId);
    }
  }

  isVoiceCaptureLocked(): boolean {
    return Boolean(
      this.externalVoiceCaptureProvider?.() ||
        this.handsFreeSpeakingSnapshot ||
        this.handsFreeLockedCapture ||
        this.handsFreeQueue.length > 0 ||
        this.handsFreeDraining,
    );
  }

  getLockedReplyMessageIds(): Set<string> {
    const ids = new Set<string>();
    const add = (snap: VoiceCaptureSnapshot | null | undefined) => {
      if (snap?.replyMessage?.id) {
        ids.add(snap.replyMessage.id);
      }
    };
    add(this.externalVoiceCaptureProvider?.());
    add(this.handsFreeSpeakingSnapshot);
    add(this.handsFreeLockedCapture);
    for (const item of this.handsFreeQueue) {
      add(item.snapshot);
    }
    return ids;
  }

  captureVoiceTarget(): VoiceCaptureSnapshot {
    const activeMsg = this.canReplyToActive ? this.activeMessage : undefined;
    const composerMode: ComposerMode = activeMsg ? this.composerMode : 'dispatch';
    const replyMessage: LockedReplyMessageSnapshot | null =
      composerMode === 'reply' && activeMsg
        ? {
            id: activeMsg.id,
            mode: activeMsg.mode,
            agent_peer: activeMsg.agent_peer,
            label: this.formatMessageTargetLabel(activeMsg),
            source: this.resolveSessionSourceForPeer(activeMsg.agent_peer),
            created_at: activeMsg.created_at,
          }
        : null;
    const stickyTarget = this.getActiveStickyTarget();
    const stickySession = stickyTarget ? this.resolveStickySession(stickyTarget) : null;
    const pinnedIsAuto = Boolean(
      this.pinnedDispatchTarget && this.threadAutoPinnedPeer === this.pinnedDispatchTarget.peer,
    );
    const pinnedSetAt = pinnedIsAuto ? this.threadAutoPinnedAt : null;
    const effectivePinned =
      this.pinnedDispatchTarget &&
      !isAutoPinSupersededBySticky(
        this.pinnedDispatchTarget,
        pinnedIsAuto,
        pinnedSetAt,
        stickyTarget,
      )
        ? { ...this.pinnedDispatchTarget }
        : null;
    return {
      composerMode,
      replyMessage,
      hardPinnedSession: this.hardPinnedSession ? { ...this.hardPinnedSession } : null,
      pinnedDispatchTarget: effectivePinned,
      pinnedDispatchTargetIsAuto: effectivePinned ? pinnedIsAuto : false,
      pinnedDispatchTargetSetAt: effectivePinned ? pinnedSetAt : null,
      stickyTarget: stickyTarget ? { ...stickyTarget } : null,
      stickySession: stickySession ? { ...stickySession } : null,
      capturedAt: Date.now(),
    };
  }

  canCommitLockedReply(locked: LockedReplyMessageSnapshot | null | undefined): boolean {
    if (!locked) return false;
    const live = this.getMessageById(locked.id);
    if (live) {
      if (live.status === 'waiting') return true;
      // A notify card auto-dismissed mid-recording (e.g. when a newer notify arrived
      // on another active-speaker device) still routes cleanly as a dispatch to locked.agent_peer.
      return locked.mode === 'notify' && live.status === 'dismissed';
    }
    return locked.mode === 'notify';
  }

  start(): void {
    this.disposed = false;
    if (this.keepScreenOn && !this.keepScreenOnSyncedOnStartup) {
      this.syncKeepScreenOn();
      this.keepScreenOnSyncedOnStartup = true;
    }
    if (typeof window !== 'undefined' && !this.sharedAttachmentBound) {
      window.addEventListener('voxloop:shared-attachment', this.handleSharedAttachmentEvent);
      this.sharedAttachmentBound = true;
    }
    if (this.desktopRuntime) {
      void this.syncInitialWindowMode();
      void this.syncInitialRecordingIndicator();
      void this.refreshMonitors();
      void this.refreshRemoteWindowControl();
      if (this.platform === 'linux') {
        void this.syncDesktopHotkeys();
      } else {
        void this.syncInitialNativePttStatus();
      }
    }
    if (this.desktopRuntime && !this.baseUrl) {
      this.connectionState = 'offline';
      this.configError = 'Enter your VoxLoop Server URL above and click Apply.';
      this.settingsOpen = true;
      return;
    }
    void this.loadConfig();
    void this.registerSelf();
    void this.refreshSessions();
    this.connectStream();
    void this.checkPushSubscription();
  }

  destroy(): void {
    this.disposed = true;
    this.keepScreenOnSyncedOnStartup = false;
    this.unbindKeepScreenOnVisibility();
    this.releaseBrowserWakeLock();
    if (typeof window !== 'undefined' && this.sharedAttachmentBound) {
      window.removeEventListener('voxloop:shared-attachment', this.handleSharedAttachmentEvent);
      this.sharedAttachmentBound = false;
    }
    this.closeStream();
    this.clearStickyTarget();
    this.clearPendingFollow();
    if (this.toastTimer !== null) {
      window.clearTimeout(this.toastTimer);
    }
    if (this.handsFreeNoticeTimer !== null) {
      window.clearTimeout(this.handsFreeNoticeTimer);
      this.handsFreeNoticeTimer = null;
    }
    this.handsFreeCancelGen += 1;
    this.handsFreeSpeechGen += 1;
    this.abortLiveTargetProbe();
    this.clearLiveTargetState();
    if (this.handsFreeAbortController) {
      this.handsFreeAbortController.abort();
      this.handsFreeAbortController = null;
    }
    this.handsFreeSpeakingSnapshot = null;
    this.handsFreeLockedCapture = null;
    this.handsFreeQueue = [];
    for (const timer of this.pttPollTimers) {
      window.clearTimeout(timer);
    }
    this.pttPollTimers = [];
  }

  selectMessage(id: string): void {
    this.clearThreadViewState();
    this.selectedDispatchId = null;
    this.selectedMessageId = id;
    this.settingsOpen = false;
    this.activeTab = 'queue';
    const msg = this.messages.find((m) => m.id === id);
    if (msg && msg.status === 'waiting') {
      this.composerModePreference = 'reply';
    } else {
      void this.refreshSessions();
    }
  }

  selectDispatch(id: string): void {
    this.clearThreadViewState();
    this.selectedDispatchId = id;
    this.settingsOpen = false;
    this.activeTab = 'queue';
    void this.refreshSessions();
  }

  openSessionThread(peer: string): void {
    const cleanPeer = peer.trim();
    if (!cleanPeer) return;
    this.activeTab = 'queue';
    this.bindSessionThread(cleanPeer);
  }

  private bindSessionThread(cleanPeer: string): void {
    this.activeThreadPeer = cleanPeer;
    this.selectedDispatchId = null;
    this.settingsOpen = false;

    const peerMessages = this.messages.filter((m) => m.agent_peer === cleanPeer);
    const waitingAsk = peerMessages.find((m) => m.status === 'waiting' && m.mode === 'ask');
    const waitingAny = waitingAsk ?? peerMessages.find((m) => m.status === 'waiting');
    if (waitingAny) {
      this.selectedMessageId = waitingAny.id;
      this.composerModePreference = 'reply';
    } else if (peerMessages[0]) {
      this.selectedMessageId = peerMessages[0].id;
    }

    const latestMsg = peerMessages[0];
    const latestDisp = this.dispatches.find((d) => d.peer === cleanPeer);
    const preferredSource = this.resolveSessionSourceForPeer(cleanPeer);
    const preferredLabel =
      this.getSessionNickname(cleanPeer) ??
      latestMsg?.session_title ??
      latestDisp?.title ??
      undefined;
    const baseSession = this.resolveSessionForPeer(cleanPeer, preferredSource, preferredLabel);
    const targetSession: RoutableSession = {
      ...baseSession,
      project: baseSession.project || latestMsg?.project || latestDisp?.project || '',
      host: baseSession.host || latestMsg?.host || '',
      harness:
        baseSession.harness !== 'other' ? baseSession.harness : (latestMsg?.harness ?? 'other'),
    };
    this.pinnedDispatchTarget = targetSession;
    this.threadAutoPinnedPeer = cleanPeer;
    this.threadAutoPinnedAt = Date.now();
    if (this.stickyTarget && this.stickyTarget.peer !== cleanPeer) {
      this.clearStickyTarget();
    }
    void this.refreshSessions();
  }

  closeSessionThread(): void {
    this.clearThreadViewState();
  }

  setKeepScreenOn(enabled: boolean): void {
    const next = Boolean(enabled);
    this.keepScreenOn = next;
    saveKeepScreenOn(next);
    this.keepScreenOnSyncedOnStartup = true;
    this.syncKeepScreenOn();
  }

  toggleKeepScreenOn(): void {
    this.setKeepScreenOn(!this.keepScreenOn);
  }

  setBargeInEnabled(enabled: boolean): void {
    const next = Boolean(enabled);
    this.bargeInEnabled = next;
    saveBargeInEnabled(next);
  }

  setAndroidBargeInMode(mode: AndroidBargeInMode): void {
    const normalized = normalizeAndroidBargeInMode(mode) ?? 'headphones';
    this.androidBargeInMode = normalized;
    if (
      typeof window !== 'undefined' &&
      typeof window.VoxLoopAndroid?.setBargeInMode === 'function'
    ) {
      try {
        window.VoxLoopAndroid.setBargeInMode(normalized);
      } catch {
        // Ignore bridge errors
      }
    }
  }

  refreshAndroidBargeInMode(): void {
    if (
      typeof window !== 'undefined' &&
      typeof window.VoxLoopAndroid?.getBargeInMode === 'function'
    ) {
      try {
        const parsed = normalizeAndroidBargeInMode(window.VoxLoopAndroid.getBargeInMode());
        if (parsed) {
          this.androidBargeInMode = parsed;
        }
      } catch {
        // Ignore bridge errors
      }
    }
  }

  private bindKeepScreenOnVisibility(): void {
    if (this.keepScreenOnVisibilityBound) return;
    if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {
      document.addEventListener('visibilitychange', this.handleKeepScreenOnVisibilityChange);
      this.keepScreenOnVisibilityBound = true;
    }
  }

  private unbindKeepScreenOnVisibility(): void {
    if (!this.keepScreenOnVisibilityBound) return;
    if (typeof document !== 'undefined' && typeof document.removeEventListener === 'function') {
      document.removeEventListener('visibilitychange', this.handleKeepScreenOnVisibilityChange);
    }
    this.keepScreenOnVisibilityBound = false;
  }

  private releaseBrowserWakeLock(): void {
    this.wakeLockRequestSeq += 1;
    this.wakeLockRequesting = false;
    const sentinel = this.wakeLockSentinel;
    this.wakeLockSentinel = null;
    if (sentinel) {
      try {
        void Promise.resolve(sentinel.release()).catch(() => {
          // Ignore release errors
        });
      } catch {
        // Ignore synchronous release errors
      }
    }
  }

  private syncKeepScreenOn(): void {
    if (this.disposed) return;

    if (
      typeof window !== 'undefined' &&
      typeof window.VoxLoopAndroid?.setKeepScreenOn === 'function'
    ) {
      this.unbindKeepScreenOnVisibility();
      this.releaseBrowserWakeLock();
      try {
        window.VoxLoopAndroid.setKeepScreenOn(this.keepScreenOn);
      } catch {
        // Ignore bridge errors
      }
      return;
    }

    if (!this.keepScreenOn) {
      this.unbindKeepScreenOnVisibility();
      this.releaseBrowserWakeLock();
      return;
    }

    this.bindKeepScreenOnVisibility();

    if (
      typeof document === 'undefined' ||
      document.visibilityState !== 'visible' ||
      typeof navigator === 'undefined' ||
      !navigator.wakeLock ||
      typeof navigator.wakeLock.request !== 'function'
    ) {
      return;
    }

    if (this.wakeLockRequesting) return;
    if (this.wakeLockSentinel && !this.wakeLockSentinel.released) return;

    const seq = ++this.wakeLockRequestSeq;
    this.wakeLockRequesting = true;
    void navigator.wakeLock
      .request('screen')
      .then((sentinel) => {
        if (seq !== this.wakeLockRequestSeq || this.disposed || !this.keepScreenOn) {
          try {
            void Promise.resolve(sentinel.release()).catch(() => {
              // Ignore release errors
            });
          } catch {
            // Ignore synchronous release errors
          }
          return;
        }
        this.wakeLockRequesting = false;
        this.wakeLockSentinel = sentinel;
        if (typeof sentinel.addEventListener === 'function') {
          sentinel.addEventListener('release', () => {
            if (this.wakeLockSentinel === sentinel) {
              this.wakeLockSentinel = null;
            }
          });
        }
      })
      .catch(() => {
        if (seq === this.wakeLockRequestSeq) {
          this.wakeLockRequesting = false;
        }
      });
  }

  setViewMode(mode: ViewMode): void {
    if (mode === 'chat') {
      this.openChatView();
      return;
    }
    this.viewMode = 'inbox';
    saveViewMode('inbox');
    this.settingsOpen = false;
    this.closeSessionThread();
  }

  openChatView(peer?: string): void {
    this.viewMode = 'chat';
    saveViewMode('chat');
    this.settingsOpen = false;

    const explicitPeer = peer?.trim();
    if (explicitPeer) {
      this.selectChatSession(explicitPeer);
      return;
    }

    const isSplitViewport =
      typeof window === 'undefined' ||
      typeof window.innerWidth !== 'number' ||
      window.innerWidth >= SPLIT_VIEW_MIN_WIDTH;

    if (isSplitViewport) {
      const ordered = sortChatSessionOptions(
        buildSessionHistoryOptions(
          this.sessions,
          this.messages,
          this.dispatches,
          this.sessionNicknames,
        ),
        this.chatSessionSortMode,
        this.sessionOrder,
      );
      const fallbackPeer =
        this.activeThreadPeer ||
        this.activeMessage?.agent_peer ||
        ordered[0]?.peer ||
        null;
      if (fallbackPeer) {
        this.selectChatSession(fallbackPeer);
        return;
      }
    } else if (this.activeThreadPeer) {
      this.selectChatSession(this.activeThreadPeer);
      return;
    }

    void this.refreshSessions();
  }

  selectChatSession(peer: string | null): void {
    if (!peer || !peer.trim()) {
      this.clearThreadViewState();
      return;
    }
    this.bindSessionThread(peer.trim());
  }

  switchChatToSession(session: RoutableSession): void {
    const label = this.formatHandsFreeSessionLabel(session);
    this.openChatView(session.peer);
    this.pinnedDispatchTarget = session;
    this.threadAutoPinnedPeer = session.peer;
    this.threadAutoPinnedAt = Date.now();
    this.setStickyTarget(session.peer, session.source, label);
    this.showToast(`Switched chat to ${label}`, 'info');
  }

  private maybeFollowOutgoingChat(
    peer: string | null | undefined,
    fromVoiceCommit = false,
  ): void {
    if (this.hardPinnedSession) return;
    const cleanPeer = peer?.trim();
    if (!cleanPeer) return;
    if (!this.settings.chatFollowOutgoing) return;
    if (this.viewMode !== 'chat' || this.settingsOpen) return;
    if (fromVoiceCommit) {
      if (this.handsFreeSpeakingSnapshot || this.handsFreeQueue.length > 0) return;
    } else if (this.isVoiceCaptureLocked()) {
      return;
    }
    if (cleanPeer !== this.activeThreadPeer) {
      this.selectChatSession(cleanPeer);
    }
  }

  setChatSessionSortMode(mode: ChatSessionSortMode): void {
    const normalized = parseChatSessionSortMode(mode);
    if (!normalized) return;
    this.hasSavedChatSessionSortMode = true;
    this.chatSessionSortMode = normalized;
    saveChatSessionSortMode(normalized);
  }

  async setSessionOrder(order: string[]): Promise<void> {
    const next = sanitizeSessionOrder(order);
    this.sessionOrder = next;
    saveSessionOrder(next);
    if (!this.canCompose) return;
    const seq = ++this.sessionOrderMutationSeq;
    try {
      const res = await updateDispatchConfig(this.baseUrl, { session_order: next });
      if (seq === this.sessionOrderMutationSeq) {
        this.applyDispatchConfig(res);
      }
    } catch (err) {
      if (seq === this.sessionOrderMutationSeq) {
        this.showToast(
          err instanceof Error ? err.message : 'Could not sync session order.',
          'error',
        );
      }
    }
  }

  private clearThreadViewState(): void {
    const prevAutoPeer = this.threadAutoPinnedPeer;
    this.activeThreadPeer = null;
    this.threadAutoPinnedPeer = null;
    this.threadAutoPinnedAt = null;
    if (prevAutoPeer && this.pinnedDispatchTarget?.peer === prevAutoPeer) {
      this.pinnedDispatchTarget = null;
    }
  }

  setActiveTab(tab: 'queue' | 'sessions'): void {
    if (tab === 'queue' && this.activeTab === 'queue' && this.activeThreadPeer) {
      this.closeSessionThread();
      return;
    }
    this.activeTab = tab;
    if (tab === 'sessions') {
      void this.refreshSessions();
      if (this.voicePresets.length === 0 && !this.voicesLoading) {
        void this.loadVoicesCatalog();
      }
    }
  }

  setComposerMode(mode: ComposerMode): void {
    this.composerModePreference = mode;
    if (mode === 'dispatch') {
      void this.refreshSessions();
    }
  }

  setPinnedDispatchTarget(session: RoutableSession | null): void {
    this.pinnedDispatchTarget = session;
    this.threadAutoPinnedPeer = null;
    this.threadAutoPinnedAt = null;
  }

  pinSession(session: RoutableSession): void {
    const cleanPeer = session.peer.trim();
    if (!cleanPeer) return;
    this.abortLiveTargetProbe();
    const live =
      this.sessions.find((s) => s.peer === cleanPeer && s.source === session.source) ??
      this.sessions.find((s) => s.peer === cleanPeer);
    const resolved: RoutableSession = live ? { ...live } : { ...session, peer: cleanPeer };
    const label = this.formatHandsFreeSessionLabel(resolved);
    this.hardPinnedSession = resolved;
    saveHardPinnedTarget({
      peer: resolved.peer,
      source: resolved.source,
      label,
    });
    if (this.nativeAndroidRuntime) {
      setAndroidNativePinnedTarget(resolved.peer, label, resolved.source);
    }
  }

  unpinSession(): void {
    this.hardPinnedSession = null;
    saveHardPinnedTarget(null);
    if (this.nativeAndroidRuntime) {
      clearAndroidNativePinnedTarget();
    }
  }

  togglePinSession(session: RoutableSession): void {
    const cleanPeer = session.peer.trim();
    if (!cleanPeer) return;
    if (this.hardPinnedSession?.peer === cleanPeer) {
      this.unpinSession();
    } else {
      this.pinSession(session);
    }
  }

  getRoutableSessionForPeer(peer: string): RoutableSession {
    const cleanPeer = peer.trim();
    const peerMessages = this.messages.filter((m) => m.agent_peer === cleanPeer);
    const latestMsg = peerMessages[0];
    const latestDisp = this.dispatches.find((d) => d.peer === cleanPeer);
    const preferredSource =
      latestDisp?.source ?? this.resolveSessionSourceForPeer(cleanPeer);
    const preferredLabel =
      this.getSessionNickname(cleanPeer) ??
      latestMsg?.session_title ??
      latestDisp?.title ??
      undefined;
    const baseSession = this.resolveSessionForPeer(cleanPeer, preferredSource, preferredLabel);
    return {
      ...baseSession,
      project: baseSession.project || latestMsg?.project || latestDisp?.project || '',
      host: baseSession.host || latestMsg?.host || '',
      harness:
        baseSession.harness !== 'other' ? baseSession.harness : (latestMsg?.harness ?? 'other'),
    };
  }

  syncHardPinFromNative(
    peer: string | null,
    label: string | null,
    source: string | null,
  ): void {
    const cleanPeer = peer?.trim() || null;
    if (!cleanPeer) {
      if (this.hardPinnedSession !== null) {
        this.hardPinnedSession = null;
      }
      saveHardPinnedTarget(null);
      return;
    }

    const cleanSource = normalizeSessionSource(source);
    const cleanLabel = label?.trim() || undefined;
    const resolved = this.resolveSessionForPeer(cleanPeer, cleanSource, cleanLabel);
    const session: RoutableSession = { ...resolved };
    const persistedLabel = cleanLabel ?? this.formatHandsFreeSessionLabel(session);
    this.hardPinnedSession = session;
    saveHardPinnedTarget({
      peer: session.peer,
      source: session.source,
      label: persistedLabel,
    });
  }

  setStickyTarget(
    peer: string,
    source: SessionSource,
    label?: string | null,
    setAtMs?: number,
  ): void {
    const cleanPeer = peer.trim();
    if (!cleanPeer) return;
    if (this.stickyTargetTimer !== null) {
      window.clearTimeout(this.stickyTargetTimer);
      this.stickyTargetTimer = null;
    }
    const resolvedLabel = this.resolveDisplayLabelForPeer(cleanPeer, label);
    const setAt = typeof setAtMs === 'number' && Number.isFinite(setAtMs) ? setAtMs : Date.now();
    const expiresAt = setAt + STICKY_TARGET_TTL_MS;
    this.stickyTarget = {
      peer: cleanPeer,
      source,
      label: resolvedLabel,
      setAt,
      expiresAt,
    };
    if (typeof window !== 'undefined' && !this.disposed) {
      const remainingMs = Math.max(0, expiresAt - Date.now());
      this.stickyTargetTimer = window.setTimeout(() => {
        this.stickyTargetTimer = null;
        if (this.stickyTarget && Date.now() >= this.stickyTarget.expiresAt) {
          this.stickyTarget = null;
        }
      }, remainingMs);
    }
  }

  clearStickyTarget(): void {
    if (this.stickyTargetTimer !== null) {
      window.clearTimeout(this.stickyTargetTimer);
      this.stickyTargetTimer = null;
    }
    this.stickyTarget = null;
  }

  getActiveStickyTarget(): StickyTarget | null {
    const current = this.stickyTarget;
    if (!current) return null;
    if (Date.now() < current.expiresAt) {
      return current;
    }
    this.clearStickyTarget();
    return null;
  }

  getActiveStickySession(): RoutableSession | null {
    const sticky = this.getActiveStickyTarget();
    if (!sticky) return null;
    return this.resolveStickySession(sticky);
  }

  private resolveStickySession(sticky: StickyTarget): RoutableSession {
    return this.resolveSessionForPeer(sticky.peer, sticky.source, sticky.label);
  }

  private resolveSessionForPeer(
    peer: string,
    preferredSource?: SessionSource,
    preferredLabel?: string,
  ): RoutableSession {
    const live =
      (preferredSource
        ? this.sessions.find((s) => s.peer === peer && s.source === preferredSource)
        : undefined) ?? this.sessions.find((s) => s.peer === peer);
    if (live) return live;
    const source = preferredSource ?? 'voxloop';
    const label = preferredLabel?.trim();
    return {
      id: `${source}:${peer}`,
      peer,
      harness: 'other',
      host: '',
      project: '',
      title: label && label !== peer ? label : undefined,
      source,
      listening: true,
      last_seen_at: new Date().toISOString(),
    };
  }

  private resolveSessionSourceForPeer(peer: string): SessionSource {
    const live = this.sessions.find((s) => s.peer === peer);
    return live?.source ?? 'voxloop';
  }

  private resolveDisplayLabelForPeer(peer: string, preferredLabel?: string | null): string {
    const explicit = preferredLabel?.trim();
    if (explicit) return explicit;
    const nick = this.getSessionNickname(peer);
    if (nick) return nick;
    const live = this.sessions.find((s) => s.peer === peer);
    if (live) return this.formatHandsFreeSessionLabel(live);
    return peer;
  }

  private formatMessageTargetLabel(msg: VoiceMessage): string {
    return (
      msg.sender_nickname?.trim() ||
      this.getSessionNickname(msg.agent_peer) ||
      msg.session_title?.trim() ||
      msg.agent_peer
    );
  }

  cyclePlaybackRate(): PlaybackRate {
    const idx = PLAYBACK_RATES.indexOf(this.settings.playbackRate);
    const next = PLAYBACK_RATES[(idx + 1) % PLAYBACK_RATES.length] ?? DEFAULT_PLAYBACK_RATE;
    this.updateSettings({ playbackRate: next });
    return next;
  }

  async refreshSessions(): Promise<RoutableSession[]> {
    if (!this.canCompose) {
      this.sessions = [];
      return [];
    }
    this.sessionsLoading = true;
    try {
      const [list, dispatchCfg] = await Promise.all([
        fetchSessions(this.baseUrl),
        fetchDispatchConfig(this.baseUrl).catch(() => null),
      ]);
      this.sessions = list;
      if (dispatchCfg) {
        this.applyDispatchConfig(dispatchCfg);
      }
      if (this.hardPinnedSession) {
        const prev = this.hardPinnedSession;
        const prevLabel = this.formatHandsFreeSessionLabel(prev);
        const refreshed =
          list.find((s) => s.peer === prev.peer && s.source === prev.source) ??
          list.find((s) => s.peer === prev.peer);
        if (refreshed) {
          this.hardPinnedSession = { ...refreshed };
          const nextLabel = this.formatHandsFreeSessionLabel(refreshed);
          if (nextLabel !== prevLabel || refreshed.source !== prev.source) {
            saveHardPinnedTarget({
              peer: refreshed.peer,
              source: refreshed.source,
              label: nextLabel,
            });
            if (this.nativeAndroidRuntime) {
              setAndroidNativePinnedTarget(refreshed.peer, nextLabel, refreshed.source);
            }
          }
        }
      }
      if (this.pinnedDispatchTarget) {
        const refreshed =
          list.find(
            (s) =>
              s.peer === this.pinnedDispatchTarget?.peer &&
              s.source === this.pinnedDispatchTarget?.source,
          ) ?? list.find((s) => s.peer === this.pinnedDispatchTarget?.peer);
        if (refreshed) {
          this.pinnedDispatchTarget = refreshed;
        }
      }
      if (this.stickyTarget) {
        if (Date.now() >= this.stickyTarget.expiresAt) {
          this.clearStickyTarget();
        } else {
          const refreshed =
            list.find(
              (s) =>
                s.peer === this.stickyTarget?.peer && s.source === this.stickyTarget?.source,
            ) ?? list.find((s) => s.peer === this.stickyTarget?.peer);
          if (refreshed) {
            const refreshedLabel = this.formatHandsFreeSessionLabel(refreshed);
            if (
              refreshed.source !== this.stickyTarget.source ||
              refreshedLabel !== this.stickyTarget.label
            ) {
              this.stickyTarget = {
                ...this.stickyTarget,
                source: refreshed.source,
                label: refreshedLabel,
              };
            }
          }
        }
      }
      return list;
    } catch {
      return this.sessions;
    } finally {
      this.sessionsLoading = false;
    }
  }

  getSessionNickname(peer: string | null | undefined): string | null {
    if (!peer) return null;
    const live = this.sessions.find((s) => s.peer === peer);
    const liveNick = live?.nickname?.trim();
    if (liveNick) return liveNick;
    const overrideNick = this.sessionNicknames[peer]?.trim();
    return overrideNick || null;
  }

  focusDeepLink(id: string): void {
    const found = this.messages.find((m) => m.id === id);
    if (found) {
      this.selectedDispatchId = null;
      this.settingsOpen = false;
      this.pendingDeepLinkId = null;
      if (this.viewMode === 'chat') {
        this.selectChatSession(found.agent_peer);
        this.selectedMessageId = found.id;
      } else {
        this.selectedMessageId = found.id;
        this.activeTab = 'queue';
      }
    } else {
      this.pendingDeepLinkId = id;
    }
  }

  getMessageById(id: string): VoiceMessage | undefined {
    return this.messages.find((m) => m.id === id);
  }

  showToast(text: string, tone: 'info' | 'ok' | 'error' = 'info'): void {
    this.toast = { text, tone };
    if (this.toastTimer !== null) {
      window.clearTimeout(this.toastTimer);
    }
    if (this.handsFreeNoticeTimer !== null) {
      window.clearTimeout(this.handsFreeNoticeTimer);
      this.handsFreeNoticeTimer = null;
    }
    this.toastTimer = window.setTimeout(() => {
      this.toast = null;
    }, 3600);
  }

  private syncInitialAndroidPlaybackRate(hasSavedPlaybackRate: boolean): void {
    if (typeof window === 'undefined') return;
    const bridge = window.VoxLoopAndroid;
    if (!bridge) return;

    if (hasSavedPlaybackRate) {
      syncNativePlaybackRate(this.settings.playbackRate);
      return;
    }

    if (typeof bridge.getPlaybackRate === 'function') {
      try {
        const nativeRate = normalizePlaybackRate(bridge.getPlaybackRate());
        if (nativeRate !== null) {
          this.settings = { ...this.settings, playbackRate: nativeRate };
          return;
        }
      } catch {
        // Ignore bridge errors and fall through to syncing current setting
      }
    }

    syncNativePlaybackRate(this.settings.playbackRate);
  }

  updateSettings(patch: Partial<AppSettings>): void {
    const prevBase = this.baseUrl;
    const prevBackend = this.settings.linuxHotkeyBackend;
    const prevKey = this.settings.pttKey;
    const prevPlaybackRate = this.settings.playbackRate;
    const prevLiveTargetPreview = this.settings.liveTargetPreview;
    const normalizedPatch: Partial<AppSettings> = { ...patch };
    if (patch.volume !== undefined) {
      normalizedPatch.volume = clampVolume(patch.volume, this.settings.volume);
    }
    if (patch.playbackRate !== undefined) {
      const validRate = normalizePlaybackRate(patch.playbackRate);
      if (validRate !== null) {
        normalizedPatch.playbackRate = validRate;
      } else {
        delete normalizedPatch.playbackRate;
      }
    }
    if (patch.handsFreeSensitivity !== undefined) {
      const validSensitivity = normalizeHandsFreeSensitivity(patch.handsFreeSensitivity);
      if (validSensitivity !== null) {
        normalizedPatch.handsFreeSensitivity = validSensitivity;
      } else {
        delete normalizedPatch.handsFreeSensitivity;
      }
    }

    this.settings = { ...this.settings, ...normalizedPatch };
    saveSettings(this.settings);
    applyTheme(this.settings.theme);

    if (this.settings.playbackRate !== prevPlaybackRate) {
      syncNativePlaybackRate(this.settings.playbackRate);
    }

    if (this.settings.liveTargetPreview !== prevLiveTargetPreview) {
      if (this.nativeAndroidRuntime) {
        writeAndroidNativeLiveTargetPreview(this.settings.liveTargetPreview);
      }
      if (!this.settings.liveTargetPreview) {
        this.abortLiveTargetProbe();
      }
    }

    if (this.baseUrl !== prevBase) {
      this.reconnectAttempt = 0;
      this.clearStickyTarget();
      this.unpinSession();
      if (this.desktopRuntime && !this.baseUrl) {
        this.closeStream();
        this.serverConfig = null;
        this.defaultDispatchTarget = null;
        this.friendlyNamesEnabled = false;
        this.sessionNicknames = {};
        this.voicePresets = [];
        this.activeDefaultVoice = null;
        this.activeIntroVoice = null;
        this.voiceSpeeds = {};
        this.sessionVoices = {};
        this.sessionSpeeds = {};
        this.activeVoiceModel = null;
        this.voiceModels = [];
        this.activePausePreset = DEFAULT_PAUSE_PRESET;
        this.preferredVoiceProvider = DEFAULT_VOICE_PROVIDER_PREFERENCE;
        this.voiceTtsProvider = null;
        this.pausePresetAvailable = false;
        this.voicesError = null;
        this.speakerStatus = null;
        this.speakerUnavailable = false;
        this.speakerError = null;
        this.connectionState = 'offline';
        this.configError = 'Enter your VoxLoop Server URL above and click Apply.';
      } else {
        void this.loadConfig();
        void this.registerSelf();
        void this.refreshSessions();
        this.connectStream();
        this.showToast('Reconnecting to updated server URL.', 'info');
      }
    }

    if (
      this.desktopRuntime &&
      (this.settings.linuxHotkeyBackend !== prevBackend || this.settings.pttKey !== prevKey)
    ) {
      void this.syncDesktopHotkeys();
    }
  }

  async refreshPttStatus(): Promise<void> {
    if (!this.desktopRuntime || this.disposed) return;
    this.pttStatus = await fetchTauriPttStatus();
  }

  private async syncInitialNativePttStatus(): Promise<void> {
    const status = await fetchTauriPttStatus();
    if (this.disposed) return;
    this.pttStatus = status;
    if (status && isValidPttKey(status.key) && status.key !== this.settings.pttKey) {
      this.settings = { ...this.settings, pttKey: status.key };
      saveSettings(this.settings);
    }
  }

  async refreshMonitors(): Promise<void> {
    if (!this.desktopRuntime || this.disposed) return;
    this.monitorsLoading = true;
    try {
      const [monitors, active, size] = await Promise.all([
        listTauriMonitors(),
        fetchTauriPopoverMonitor(),
        fetchTauriPopoverSize(),
      ]);
      if (this.disposed) return;
      this.monitors = monitors;
      this.popoverMonitor = active;
      if (size) {
        this.popoverSize = size;
      }
    } finally {
      this.monitorsLoading = false;
    }
  }

  async setPopoverSize(size: PopoverSize): Promise<void> {
    if (!this.desktopRuntime || this.popoverSizeSaving) return;
    this.popoverSizeSaving = true;
    try {
      const saved = await setTauriPopoverSize(size);
      if (this.disposed) return;
      this.popoverSize = saved;
      const label = saved === 'small' ? 'Small' : saved === 'large' ? 'Large' : 'Medium';
      this.showToast(`Popover size set to ${label}.`, 'ok');
    } catch (err) {
      this.showToast(
        err instanceof Error
          ? err.message
          : typeof err === 'string' && err.trim()
            ? err
            : 'Could not update popover size.',
        'error',
      );
    } finally {
      this.popoverSizeSaving = false;
    }
  }

  async setPopoverMonitor(monitor: string | null): Promise<void> {
    if (!this.desktopRuntime || this.monitorsSaving) return;
    this.monitorsSaving = true;
    try {
      const saved = await setTauriPopoverMonitor(monitor);
      if (this.disposed) return;
      this.popoverMonitor = saved;
      this.showToast(
        saved ? `Popover pinned to ${saved}.` : 'Popover set to Auto (primary monitor).',
        'ok',
      );
    } catch (err) {
      this.showToast(
        err instanceof Error
          ? err.message
          : typeof err === 'string' && err.trim()
            ? err
            : 'Could not update popover monitor.',
        'error',
      );
    } finally {
      this.monitorsSaving = false;
    }
  }

  async refreshRemoteWindowControl(): Promise<void> {
    if (!this.desktopRuntime || this.disposed) return;
    const enabled = await getRemoteWindowControl();
    if (this.disposed || enabled === null) return;
    this.remoteWindowControl = enabled;
  }

  async setRemoteWindowControl(enabled: boolean): Promise<void> {
    if (!this.desktopRuntime || this.remoteWindowControlSaving) return;
    this.remoteWindowControlSaving = true;
    try {
      const saved = await setRemoteWindowControl(enabled);
      if (this.disposed) return;
      this.remoteWindowControl = saved;
      this.showToast(
        saved ? 'Remote window control enabled.' : 'Remote window control disabled.',
        'ok',
      );
    } catch (err) {
      this.showToast(
        err instanceof Error
          ? err.message
          : typeof err === 'string' && err.trim()
            ? err
            : 'Could not update remote window control setting.',
        'error',
      );
    } finally {
      this.remoteWindowControlSaving = false;
    }
  }

  async setWindowMode(mode: WindowMode): Promise<void> {
    const prev = this.settings.windowMode;
    this.settings = { ...this.settings, windowMode: mode };
    saveSettings(this.settings);
    if (!this.desktopRuntime) return;
    const err = await syncTauriWindowMode(mode);
    if (err) {
      this.settings = { ...this.settings, windowMode: prev };
      saveSettings(this.settings);
      this.showToast(err, 'error');
      return;
    }
    this.showToast(
      mode === 'floating' ? 'Switched to floating window.' : 'Switched to tray popover.',
      'info',
    );
  }

  applyExternalWindowMode(mode: WindowMode): void {
    if (this.settings.windowMode === mode) return;
    this.settings = { ...this.settings, windowMode: mode };
    saveSettings(this.settings);
  }

  async setRecordingIndicator(mode: RecordingIndicatorMode): Promise<void> {
    if (this.recordingIndicatorSaving) return;
    const prev = this.settings.recordingIndicator;
    this.settings = { ...this.settings, recordingIndicator: mode };
    saveSettings(this.settings);
    if (!this.desktopRuntime) return;

    this.recordingIndicatorSaving = true;
    try {
      const { config, error } = await setTauriRecordingIndicator(mode);
      if (this.disposed) return;
      if (error) {
        this.settings = { ...this.settings, recordingIndicator: prev };
        saveSettings(this.settings);
        this.showToast(error, 'error');
        return;
      }
      const saved = config?.recording_indicator;
      if (saved === 'full' || saved === 'compact' || saved === 'pill') {
        this.settings = { ...this.settings, recordingIndicator: saved };
        saveSettings(this.settings);
      }
      if (this.settings.recordingIndicator === 'full') {
        void hideRecordingOverlay();
      }
      const label =
        this.settings.recordingIndicator === 'pill'
          ? 'Tiny pill'
          : this.settings.recordingIndicator === 'compact'
            ? 'Compact bar'
            : 'Full window';
      this.showToast(`Recording indicator set to ${label}.`, 'ok');
    } finally {
      this.recordingIndicatorSaving = false;
    }
  }

  private async syncInitialRecordingIndicator(): Promise<void> {
    const { config } = await setTauriRecordingIndicator(this.settings.recordingIndicator);
    if (this.disposed) return;
    const saved = config?.recording_indicator;
    if (
      (saved === 'full' || saved === 'compact' || saved === 'pill') &&
      saved !== this.settings.recordingIndicator
    ) {
      this.settings = { ...this.settings, recordingIndicator: saved };
      saveSettings(this.settings);
    }
  }

  async configurePttShortcut(): Promise<void> {
    if (!this.desktopRuntime || this.pttConfiguring) return;
    this.pttConfiguring = true;
    try {
      const err = await configureTauriPttShortcut();
      if (err) {
        this.showToast(err, 'error');
      }
      await this.refreshPttStatus();
      this.schedulePttStatusRefresh(1500);
      this.schedulePttStatusRefresh(4000);
    } finally {
      this.pttConfiguring = false;
    }
  }

  private schedulePttStatusRefresh(delayMs: number): void {
    const timer = window.setTimeout(() => {
      this.pttPollTimers = this.pttPollTimers.filter((id) => id !== timer);
      void this.refreshPttStatus();
    }, delayMs);
    this.pttPollTimers.push(timer);
  }

  private async syncInitialWindowMode(): Promise<void> {
    const nativeMode = await fetchTauriWindowMode();
    if (this.disposed) return;
    if (nativeMode) {
      if (this.settings.windowMode !== nativeMode) {
        this.settings = { ...this.settings, windowMode: nativeMode };
        saveSettings(this.settings);
      }
    } else if (this.settings.windowMode !== 'popover') {
      await syncTauriWindowMode(this.settings.windowMode);
    }
  }

  private async syncDesktopHotkeys(): Promise<void> {
    const err = await syncTauriPttConfig(
      this.settings.linuxHotkeyBackend,
      this.settings.pttKey,
    );
    const status = await fetchTauriPttStatus();
    if (status) {
      this.pttStatus = err && !status.error ? { ...status, error: err } : status;
    } else if (err) {
      this.pttStatus = {
        backend: this.settings.linuxHotkeyBackend,
        key: this.settings.pttKey,
        active_backend: null,
        detail: null,
        error: err,
      };
    }
    // Re-poll after 800ms so async evdev keyboard attach / portal bind status appears
    this.schedulePttStatusRefresh(800);
  }

  async toggleActiveSpeaker(): Promise<void> {
    if (this.isActiveSpeaker) {
      this.showToast('This device already owns audio playback.', 'info');
      return;
    }
    try {
      await claimActiveSpeaker(this.baseUrl, {
        device_id: this.deviceId,
        label: this.deviceLabel,
        platform: this.platform,
      });
      this.activeSpeakerDeviceId = this.deviceId;
      this.devices = this.devices.map((d) => ({
        ...d,
        is_active_speaker: d.device_id === this.deviceId,
      }));
      this.showToast('Speaking on this device.', 'ok');
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : 'Could not claim active speaker.',
        'error',
      );
    }
  }

  async setActiveSpeakerDevice(device: DeviceInfo): Promise<void> {
    if (device.device_id === this.activeSpeakerDeviceId) {
      return;
    }
    try {
      await claimActiveSpeaker(this.baseUrl, {
        device_id: device.device_id,
        label: device.label,
        platform: device.platform,
      });
      this.activeSpeakerDeviceId = device.device_id;
      this.devices = this.devices.map((d) => ({
        ...d,
        is_active_speaker: d.device_id === device.device_id,
      }));
      this.showToast(
        device.device_id === this.deviceId
          ? 'Speaking on this device.'
          : `Speaking on ${device.label}.`,
        'ok',
      );
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : 'Could not switch active speaker.',
        'error',
      );
    }
  }

  async toggleDnd(): Promise<void> {
    const next = !this.isDnd;
    try {
      await setDeviceDnd(this.baseUrl, {
        device_id: this.deviceId,
        enabled: next,
      });
      this.updateLocalDnd(this.deviceId, next);
      this.showToast(next ? 'Do Not Disturb enabled.' : 'Do Not Disturb off.', 'info');
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : 'Could not update Do Not Disturb.',
        'error',
      );
    }
  }

  openLightbox(att: AttachmentRef): void {
    if (!isImageAttachment(att)) return;
    this.lightboxAttachment = att;
  }

  closeLightbox(): void {
    this.lightboxAttachment = null;
  }

  addPendingAttachment(att: AttachmentRef): boolean {
    if (this.pendingAttachments.some((existing) => existing.id === att.id)) {
      return false;
    }
    if (this.pendingAttachments.length >= MAX_PENDING_ATTACHMENTS) {
      this.showToast(`Up to ${MAX_PENDING_ATTACHMENTS} attachments can be added at once.`, 'info');
      return false;
    }
    this.pendingAttachments = [...this.pendingAttachments, att];
    return true;
  }

  removePendingAttachment(id: string): void {
    this.pendingAttachments = this.pendingAttachments.filter((a) => a.id !== id);
    if (this.lightboxAttachment?.id === id) {
      this.lightboxAttachment = null;
    }
  }

  clearPendingAttachments(): void {
    this.pendingAttachments = [];
  }

  private pruneConsumedPendingAttachments(attachments: AttachmentRef[] | undefined): void {
    if (!attachments || attachments.length === 0 || this.pendingAttachments.length === 0) {
      return;
    }
    const sentIds = new Set(attachments.map((a) => a.id));
    const next = this.pendingAttachments.filter((a) => !sentIds.has(a.id));
    if (next.length !== this.pendingAttachments.length) {
      this.pendingAttachments = next;
    }
  }

  async addAttachmentFromBlob(blob: Blob, filename?: string): Promise<AttachmentRef | null> {
    if (!this.canCompose) {
      this.showToast('Configure server URL before attaching files.', 'error');
      return null;
    }
    if (this.pendingAttachments.length >= MAX_PENDING_ATTACHMENTS) {
      this.showToast(`Up to ${MAX_PENDING_ATTACHMENTS} attachments can be added at once.`, 'info');
      return null;
    }
    if (blob.size === 0) {
      this.showToast('File is empty.', 'error');
      return null;
    }
    if (blob.size > MAX_ATTACHMENT_BYTES) {
      const maxMb = Math.round(MAX_ATTACHMENT_BYTES / (1024 * 1024));
      this.showToast(`File must be ${maxMb} MB or smaller.`, 'error');
      return null;
    }

    this.uploadingAttachment = true;
    try {
      const uploaded = await uploadAttachment(this.baseUrl, blob, filename);
      if (this.disposed) return null;
      this.addPendingAttachment(uploaded);
      return uploaded;
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : 'Could not upload attachment.',
        'error',
      );
      return null;
    } finally {
      this.uploadingAttachment = false;
    }
  }

  async captureAndAttachDesktopScreenshot(mode: ScreenshotMode): Promise<AttachmentRef | null> {
    if (!this.desktopRuntime) return null;
    if (!this.canCompose) {
      this.showToast('Configure server URL before capturing screenshots.', 'error');
      return null;
    }
    if (this.pendingAttachments.length >= MAX_PENDING_ATTACHMENTS) {
      this.showToast(`Up to ${MAX_PENDING_ATTACHMENTS} attachments can be added at once.`, 'info');
      return null;
    }
    if (this.capturingScreenshot) return null;

    this.capturingScreenshot = true;
    try {
      const blob = await captureDesktopScreenshot(mode);
      if (this.disposed) return null;
      const uploaded = await uploadAttachment(this.baseUrl, blob, `screenshot-${mode}.png`);
      if (this.disposed) return null;
      this.addPendingAttachment(uploaded);
      this.showToast(`Attached ${screenshotModeLabel(mode).toLowerCase()} screenshot.`, 'ok');
      return uploaded;
    } catch (err) {
      if (!this.disposed) {
        const msg =
          err instanceof Error && err.message.trim()
            ? err.message.trim()
            : `Could not capture ${screenshotModeLabel(mode).toLowerCase()}.`;
        this.showToast(msg, 'info');
      }
      return null;
    } finally {
      this.capturingScreenshot = false;
    }
  }

  private async maybeAutoCaptureScreenshot(text: string): Promise<string | null> {
    if (!this.desktopRuntime || this.pendingAttachments.length > 0 || !text) {
      return null;
    }
    const mode = detectDesktopScreenshotCommand(text);
    if (!mode) return null;

    const label = screenshotModeLabel(mode).toLowerCase();
    this.showToast(`Capturing ${label}…`, 'info');
    this.capturingScreenshot = true;
    try {
      const blob = await captureDesktopScreenshot(mode);
      if (this.disposed) return null;
      const uploaded = await uploadAttachment(this.baseUrl, blob, `screenshot-${mode}.png`);
      if (this.disposed) return null;
      this.addPendingAttachment(uploaded);
      return null;
    } catch (err) {
      const reason =
        err instanceof Error && err.message.trim() ? err.message.trim() : `${label} unavailable`;
      return `Screenshot skipped (${reason})`;
    } finally {
      this.capturingScreenshot = false;
    }
  }

  async replyToActive(
    text: string,
    via: ReplyVia,
    opts?: { silentToast?: boolean; fromVoiceCommit?: boolean },
  ): Promise<boolean> {
    const target = this.activeMessage;
    if (!target || target.status !== 'waiting') return false;
    return this.replyToMessage(target.id, text, via, opts);
  }

  async replyToLockedMessage(
    locked: LockedReplyMessageSnapshot,
    text: string,
    via: ReplyVia,
    opts?: { silentToast?: boolean; fromVoiceCommit?: boolean },
  ): Promise<boolean> {
    const live = this.getMessageById(locked.id);
    if (live && live.status === 'waiting') {
      return this.replyToMessage(locked.id, text, via, opts);
    }
    if (locked.mode === 'notify' && (!live || live.status === 'dismissed')) {
      const targetSession = this.resolveSessionForPeer(
        locked.agent_peer,
        locked.source,
        locked.label,
      );
      return this.dispatchToSession(targetSession, text, {
        silentToast: opts?.silentToast,
        preserveSelection: this.waitingMessages.length > 0,
        fromVoiceCommit: opts?.fromVoiceCommit,
      });
    }
    return false;
  }

  async replyToMessage(
    messageId: string,
    text: string,
    via: ReplyVia,
    opts?: { silentToast?: boolean; fromVoiceCommit?: boolean },
  ): Promise<boolean> {
    const target = this.getMessageById(messageId);
    if (!target || target.status !== 'waiting') return false;
    const trimmed = text.trim();
    if (!trimmed && this.pendingAttachments.length === 0) return false;

    this.replyBusy = true;
    try {
      const captureWarning =
        via === 'choice' ? null : await this.maybeAutoCaptureScreenshot(trimmed);
      const attachmentsToSend = [...this.pendingAttachments];
      const attachmentIds = attachmentsToSend.map((a) => a.id);
      const resp = await sendReply(
        this.baseUrl,
        target.id,
        {
          text: trimmed,
          via,
          device_id: this.deviceId,
        },
        attachmentIds.length > 0 ? attachmentIds : undefined,
      );
      this.clearPendingAttachments();
      this.upsertMessage(resp.message);
      this.messageRemovedListener?.(resp.message.id);
      this.recomputeUnread();
      this.advanceSelectionAfterResolve(resp.message.id);
      this.setStickyTarget(
        target.agent_peer,
        this.resolveSessionSourceForPeer(target.agent_peer),
        this.formatMessageTargetLabel(target),
      );
      this.maybeFollowOutgoingChat(target.agent_peer, Boolean(opts?.fromVoiceCommit));
      if (!this.sessions.some((s) => s.peer === target.agent_peer)) {
        void this.refreshSessions();
      }
      if (captureWarning) {
        this.showToast(`Reply sent to ${target.agent_peer} · ${captureWarning}.`, 'info');
      } else if (!opts?.silentToast) {
        const suffix =
          attachmentsToSend.length > 0 ? ` with ${describeAttachmentCount(attachmentsToSend)}` : '';
        this.showToast(`Reply sent to ${target.agent_peer}${suffix}.`, 'ok');
      }
      return true;
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : 'Could not send reply.',
        'error',
      );
      return false;
    } finally {
      this.replyBusy = false;
    }
  }

  async dispatchToSession(
    target: RoutableSession,
    text: string,
    opts?: {
      routingNote?: string;
      silentToast?: boolean;
      preserveSelection?: boolean;
      fromVoiceCommit?: boolean;
    },
  ): Promise<boolean> {
    const trimmed = text.trim();
    if (!trimmed && this.pendingAttachments.length === 0) return false;

    const wasDispatchMode = this.composerMode === 'dispatch';
    this.replyBusy = true;
    try {
      const captureWarning = await this.maybeAutoCaptureScreenshot(trimmed);
      const attachmentsToSend = [...this.pendingAttachments];
      const attachmentIds = attachmentsToSend.map((a) => a.id);
      const resp = await sendDispatch(
        this.baseUrl,
        {
          peer: target.peer,
          source: target.source,
          text: trimmed,
          device_id: this.deviceId,
        },
        attachmentIds.length > 0 ? attachmentIds : undefined,
      );
      this.clearPendingAttachments();
      const delivered = resp.recipient_listening || target.source === 'agent-bus';
      const now = new Date().toISOString();
      const targetPeer = resp.peer || target.peer;
      this.upsertDispatch({
        id: resp.id,
        peer: targetPeer,
        source: target.source,
        project: target.project,
        title: target.title ?? null,
        text: trimmed,
        from_device: this.deviceId,
        delivered,
        created_at: now,
        delivered_at: delivered ? now : null,
        ...(attachmentsToSend.length > 0 ? { attachments: attachmentsToSend } : {}),
      });
      this.setStickyTarget(
        targetPeer,
        target.source,
        this.formatHandsFreeSessionLabel(target),
      );
      this.maybeFollowOutgoingChat(targetPeer, Boolean(opts?.fromVoiceCommit));
      if (
        !this.activeThreadPeer &&
        !opts?.preserveSelection &&
        (this.waitingMessages.length === 0 || wasDispatchMode)
      ) {
        this.selectDispatch(resp.id);
      } else {
        void this.refreshSessions();
      }
      const nick = target.nickname?.trim();
      const baseTitle = target.title?.trim();
      const targetName = nick
        ? baseTitle && baseTitle.toLowerCase() !== nick.toLowerCase()
          ? `${nick} (${baseTitle})`
          : nick
        : baseTitle || resp.peer || target.peer;
      if (captureWarning) {
        this.showToast(`Sent to ${nick || resp.peer || target.peer} · ${captureWarning}.`, 'info');
      } else if (!opts?.silentToast) {
        const suffix =
          attachmentsToSend.length > 0 ? ` · ${describeAttachmentCount(attachmentsToSend)}` : '';
        if (opts?.routingNote) {
          this.showToast(`Routed → ${targetName} · ${opts.routingNote}${suffix}`, 'ok');
        } else {
          this.showToast(`Sent to ${nick || resp.peer || target.peer}${suffix}`, 'ok');
        }
      }
      return true;
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : `Could not send to ${target.peer}.`,
        'error',
      );
      return false;
    } finally {
      this.replyBusy = false;
    }
  }

  setHandsFreeNotice(
    text: string,
    tone: 'info' | 'warn' | 'ok' | 'error' = 'info',
    durationMs = 3000,
  ): void {
    this.handsFreeNotice = { text, tone };
    if (this.handsFreeNoticeTimer !== null) {
      window.clearTimeout(this.handsFreeNoticeTimer);
    }
    this.handsFreeNoticeTimer = window.setTimeout(() => {
      this.handsFreeNotice = null;
      this.handsFreeNoticeTimer = null;
    }, durationMs);
  }

  clearHandsFreeNotice(): void {
    if (this.handsFreeNoticeTimer !== null) {
      window.clearTimeout(this.handsFreeNoticeTimer);
      this.handsFreeNoticeTimer = null;
    }
    this.handsFreeNotice = null;
  }

  private abortLiveTargetProbe(): void {
    if (this.liveTargetProbeAbortController) {
      this.liveTargetProbeAbortController.abort();
      this.liveTargetProbeAbortController = null;
    }
  }

  clearLiveTargetState(): void {
    this.liveTargetPeer = null;
    this.liveTargetLabel = null;
    this.liveTargetSource = null;
    this.liveTargetOverrideSession = null;
  }

  private resolveBaselineLiveTarget(
    snapshot: VoiceCaptureSnapshot,
  ): { peer: string; label: string; source: 'baseline' | 'manual' } | null {
    if (snapshot.hardPinnedSession) {
      return {
        peer: snapshot.hardPinnedSession.peer,
        label: this.formatHandsFreeSessionLabel(snapshot.hardPinnedSession),
        source: 'manual',
      };
    }

    const captureNow = snapshot.capturedAt;
    const lockedReply = snapshot.replyMessage;
    const isReplyMode = snapshot.composerMode === 'reply' && Boolean(lockedReply);
    const isWaitingAsk = Boolean(isReplyMode && lockedReply && lockedReply.mode === 'ask');
    const isWaitingNotify = Boolean(isReplyMode && lockedReply && lockedReply.mode === 'notify');
    const isFreshNotify = Boolean(
      isWaitingNotify && lockedReply && isNotifyFreshForAutoReply(lockedReply, captureNow),
    );

    const sticky = snapshot.stickyTarget;
    const effectivePinned =
      snapshot.pinnedDispatchTarget &&
      !isAutoPinSupersededBySticky(
        snapshot.pinnedDispatchTarget,
        snapshot.pinnedDispatchTargetIsAuto,
        snapshot.pinnedDispatchTargetSetAt,
        sticky,
      )
        ? snapshot.pinnedDispatchTarget
        : null;

    if (!isReplyMode && effectivePinned) {
      return {
        peer: effectivePinned.peer,
        label: this.formatHandsFreeSessionLabel(effectivePinned),
        source: 'baseline',
      };
    }

    if (isWaitingAsk && lockedReply) {
      return {
        peer: lockedReply.agent_peer,
        label: lockedReply.label,
        source: 'baseline',
      };
    }

    const newerNotifyBeatsSticky = Boolean(
      isWaitingNotify &&
        lockedReply &&
        sticky &&
        lockedReply.agent_peer !== sticky.peer &&
        !shouldStickyOverrideNotify(sticky, lockedReply, captureNow),
    );
    if (sticky && !newerNotifyBeatsSticky) {
      return {
        peer: sticky.peer,
        label: sticky.label,
        source: 'baseline',
      };
    }

    if (isFreshNotify && lockedReply) {
      return {
        peer: lockedReply.agent_peer,
        label: lockedReply.label,
        source: 'baseline',
      };
    }

    if (effectivePinned) {
      return {
        peer: effectivePinned.peer,
        label: this.formatHandsFreeSessionLabel(effectivePinned),
        source: 'baseline',
      };
    }

    const defaultTarget = this.defaultDispatchTarget?.trim();
    if (defaultTarget) {
      const matchedSession = this.sessions.find((s) => s.peer === defaultTarget);
      return {
        peer: defaultTarget,
        label: matchedSession
          ? this.formatHandsFreeSessionLabel(matchedSession)
          : this.getSessionNickname(defaultTarget) || defaultTarget,
        source: 'baseline',
      };
    }

    return null;
  }

  beginHandsFreeSpeech(): VoiceCaptureSnapshot {
    this.handsFreeSpeechGen += 1;
    this.abortLiveTargetProbe();
    this.liveTargetOverrideSession = null;

    const snapshot = this.captureVoiceTarget();
    this.handsFreeSpeakingSnapshot = snapshot;
    if (!this.handsFreeDraining) {
      this.handsFreeLockedCapture = snapshot;
    }

    const baseline = this.resolveBaselineLiveTarget(snapshot);
    if (baseline) {
      this.liveTargetPeer = baseline.peer;
      this.liveTargetLabel = baseline.label;
      this.liveTargetSource = baseline.source;
    } else {
      this.liveTargetPeer = null;
      this.liveTargetLabel = null;
      this.liveTargetSource = null;
    }
    return snapshot;
  }

  async handleHandsFreeEarlySample(wavBlob: Blob): Promise<void> {
    if (
      this.disposed ||
      !this.canCompose ||
      !this.settings.liveTargetPreview ||
      this.hardPinnedSession ||
      this.liveTargetOverrideSession
    ) {
      return;
    }

    this.abortLiveTargetProbe();
    const probeGen = this.handsFreeSpeechGen;
    const probeController = new AbortController();
    this.liveTargetProbeAbortController = probeController;
    const probeSignal = probeController.signal;
    const isStale = () =>
      this.disposed ||
      probeGen !== this.handsFreeSpeechGen ||
      probeSignal.aborted ||
      !this.settings.liveTargetPreview ||
      Boolean(this.hardPinnedSession) ||
      Boolean(this.liveTargetOverrideSession);

    try {
      const res = await transcribeAudio(
        this.baseUrl,
        wavBlob,
        'probe.wav',
        false,
        false,
        false,
        probeSignal,
      );
      if (isStale()) return;

      const trimmed = res.text.trim();
      if (!trimmed) return;

      const match = await matchDispatchTarget(this.baseUrl, trimmed, { signal: probeSignal });
      if (isStale()) return;

      if (match.explicit_address && match.matched) {
        const matchedSession = match.matched.session;
        this.liveTargetPeer = matchedSession.peer;
        this.liveTargetLabel = this.formatHandsFreeSessionLabel(matchedSession);
        this.liveTargetSource = 'probe';
      }
    } catch {
      // Silently ignore background probe errors and aborts
    } finally {
      if (this.liveTargetProbeAbortController === probeController) {
        this.liveTargetProbeAbortController = null;
      }
    }
  }

  setLiveTargetOverride(session: RoutableSession): void {
    const copy: RoutableSession = { ...session };
    this.abortLiveTargetProbe();
    this.liveTargetOverrideSession = copy;
    this.liveTargetPeer = copy.peer;
    this.liveTargetLabel = this.formatHandsFreeSessionLabel(copy);
    this.liveTargetSource = 'manual';
    if (this.handsFreeSpeakingSnapshot) {
      this.handsFreeSpeakingSnapshot.liveTargetOverrideSession = copy;
    } else if (this.handsFreeLockedCapture) {
      this.handsFreeLockedCapture.liveTargetOverrideSession = copy;
    }
    if (this.nativeAndroidRuntime) {
      selectAndroidNativeLiveTargetOverride(copy.peer);
    }
  }

  cancelHandsFreeSpeech(): void {
    this.handsFreeSpeakingSnapshot = null;
    this.handsFreeSpeechGen += 1;
    this.abortLiveTargetProbe();
    if (!this.handsFreeDraining) {
      this.handsFreeLockedCapture = null;
      this.clearLiveTargetState();
    }
  }

  cancelHandsFreeUtterance(): boolean {
    const hadWork = Boolean(
      this.handsFreeSpeakingSnapshot ||
        this.handsFreeLockedCapture ||
        this.handsFreeQueue.length > 0 ||
        this.handsFreeDraining ||
        this.handsFreePhase !== 'idle' ||
        this.handsFreeAbortController ||
        this.liveTargetProbeAbortController,
    );
    this.handsFreeCancelGen += 1;
    this.handsFreeSpeechGen += 1;
    this.abortLiveTargetProbe();
    if (this.handsFreeAbortController) {
      this.handsFreeAbortController.abort();
      this.handsFreeAbortController = null;
    }
    this.handsFreeQueue = [];
    this.handsFreeSpeakingSnapshot = null;
    this.handsFreeLockedCapture = null;
    this.handsFreePendingTranscript = '';
    this.handsFreePhase = 'idle';
    this.clearLiveTargetState();
    if (hadWork && !this.disposed) {
      this.setHandsFreeNotice('Cancelled', 'info', 1800);
    }
    return hadWork;
  }

  enqueueHandsFreeUtterance(wavBlob: Blob, snapshot?: VoiceCaptureSnapshot): void {
    this.handsFreeSpeechGen += 1;
    this.abortLiveTargetProbe();
    const baseSnapshot = snapshot ?? this.handsFreeSpeakingSnapshot ?? this.captureVoiceTarget();
    const override =
      baseSnapshot.liveTargetOverrideSession ??
      (this.liveTargetOverrideSession ? { ...this.liveTargetOverrideSession } : null);
    const captured: VoiceCaptureSnapshot = {
      ...baseSnapshot,
      liveTargetOverrideSession: override,
    };
    this.handsFreeSpeakingSnapshot = null;
    if (this.disposed || !this.canCompose) {
      if (!this.handsFreeDraining) {
        this.handsFreeLockedCapture = null;
        this.clearLiveTargetState();
      }
      return;
    }
    this.handsFreeQueue.push({ wavBlob, snapshot: captured });
    if (!this.handsFreeDraining) {
      void this.drainHandsFreeQueue();
    }
  }

  private async drainHandsFreeQueue(): Promise<void> {
    this.handsFreeDraining = true;
    try {
      while (this.handsFreeQueue.length > 0 && !this.disposed) {
        const nextItem = this.handsFreeQueue.shift();
        if (!nextItem) continue;
        const gen = this.handsFreeCancelGen;
        this.handsFreeLockedCapture = nextItem.snapshot;
        await this.processHandsFreeUtterance(nextItem.wavBlob, nextItem.snapshot, gen);
      }
    } finally {
      this.handsFreeDraining = false;
      this.handsFreePhase = 'idle';
      this.handsFreePendingTranscript = '';
      this.handsFreeLockedCapture = this.handsFreeSpeakingSnapshot;
    }
  }

  private async processHandsFreeUtterance(
    wavBlob: Blob,
    snapshot: VoiceCaptureSnapshot,
    gen: number,
  ): Promise<void> {
    const abortController = new AbortController();
    this.handsFreeAbortController = abortController;
    const isCancelled = () =>
      this.disposed || gen !== this.handsFreeCancelGen || abortController.signal.aborted;

    this.handsFreePhase = 'transcribing';
    try {
      if (isCancelled()) return;
      const res = await transcribeAudio(
        this.baseUrl,
        wavBlob,
        'utterance.wav',
        this.settings.stripFillers,
        true,
        false,
        abortController.signal,
      );
      if (isCancelled()) return;

      if (res.speaker_rejected) {
        const scorePart =
          typeof res.speaker_score === 'number' ? ` (${res.speaker_score.toFixed(2)})` : '';
        this.setHandsFreeNotice(`Ignored · other voice${scorePart}`, 'warn', 3000);
        return;
      }

      const trimmed = res.text.trim();
      if (!trimmed) {
        return;
      }

      if (isCancelVoiceCommand(trimmed)) {
        this.setHandsFreeNotice('Cancelled', 'info', 1800);
        return;
      }

      const hasHardPin = Boolean(snapshot.hardPinnedSession || this.hardPinnedSession);
      if (hasHardPin && isUnpinVoiceCommand(trimmed)) {
        this.unpinSession();
        this.setHandsFreeNotice('Session unpinned', 'info', 2200);
        this.showToast('Session unpinned', 'info');
        return;
      }

      if (!hasHardPin) {
        const switchQuery = parseSwitchChatCommand(trimmed);
        if (switchQuery) {
          await this.handleVoiceSwitchChatCommand(switchQuery, abortController.signal, gen);
          return;
        }
      }

      if (isCancelled()) return;
      this.handsFreePhase = 'sending';
      this.handsFreePendingTranscript = trimmed;
      const sent = await this.routeAndSendHandsFreeText(
        trimmed,
        snapshot,
        abortController.signal,
        gen,
      );
      if (isCancelled()) return;
      if (sent) {
        this.handsFreeSentSeq += 1;
        this.lastHandsFreeSent = {
          seq: this.handsFreeSentSeq,
          text: sent.text,
          targetLabel: sent.targetLabel,
        };
        const snippet = sent.text.length > 48 ? `${sent.text.slice(0, 48)}…` : sent.text;
        this.showToast(
          snippet ? `Sent: "${snippet}"` : `Sent attachment to ${sent.targetLabel ?? 'session'}`,
          'ok',
        );
      }
    } catch (err) {
      if (
        isCancelled() ||
        (err instanceof DOMException && err.name === 'AbortError') ||
        (err instanceof Error && err.name === 'AbortError')
      ) {
        return;
      }
      const msg = err instanceof Error ? err.message : 'Transcription failed.';
      this.setHandsFreeNotice(msg, 'error', 3600);
    } finally {
      if (this.handsFreeAbortController === abortController) {
        this.handsFreeAbortController = null;
      }
      if (!this.disposed && gen === this.handsFreeCancelGen) {
        this.handsFreePhase = 'idle';
        this.handsFreePendingTranscript = '';
        if (!this.handsFreeSpeakingSnapshot) {
          this.clearLiveTargetState();
        }
      }
    }
  }

  private async handleVoiceSwitchChatCommand(
    query: string,
    signal: AbortSignal,
    gen: number,
  ): Promise<void> {
    const isCancelled = () => this.disposed || gen !== this.handsFreeCancelGen || signal.aborted;
    this.handsFreePhase = 'sending';
    this.handsFreePendingTranscript = query;
    try {
      const matchQuery = formatSwitchChatMatchQuery(query);
      if (!matchQuery) {
        const msg = `No session matched "${query}"`;
        this.setHandsFreeNotice(msg, 'warn', 3500);
        this.showToast(msg, 'info');
        return;
      }
      const match = await matchDispatchTarget(this.baseUrl, matchQuery, { signal });
      if (isCancelled()) return;
      const matchedSession = resolveMatchedSwitchSession(match);
      if (matchedSession) {
        this.switchChatToSession(matchedSession);
      } else {
        const msg = `No session matched "${query}"`;
        this.setHandsFreeNotice(msg, 'warn', 3500);
        this.showToast(msg, 'info');
      }
    } catch (err) {
      if (
        isCancelled() ||
        (err instanceof DOMException && err.name === 'AbortError') ||
        (err instanceof Error && err.name === 'AbortError')
      ) {
        return;
      }
      const msg = `No session matched "${query}"`;
      this.setHandsFreeNotice(msg, 'error', 3500);
      this.showToast(msg, 'error');
    }
  }

  private formatHandsFreeSessionLabel(session: RoutableSession): string {
    const nick = session.nickname?.trim() || this.sessionNicknames[session.peer]?.trim();
    if (nick) return nick;
    const title = session.title?.trim();
    if (title) return title;
    const project = session.project?.trim();
    if (project && project !== session.peer) return project;
    return session.peer;
  }

  private async routeAndSendHandsFreeText(
    trimmed: string,
    snapshot: VoiceCaptureSnapshot,
    signal: AbortSignal,
    gen: number,
  ): Promise<{ text: string; targetLabel: string | null } | null> {
    const isCancelled = () => this.disposed || gen !== this.handsFreeCancelGen || signal.aborted;
    if (isCancelled()) return null;

    const captureNow = snapshot.capturedAt;
    const lockedReply = snapshot.replyMessage;
    const isReplyMode = snapshot.composerMode === 'reply' && Boolean(lockedReply);
    const isWaitingAsk = Boolean(isReplyMode && lockedReply && lockedReply.mode === 'ask');
    const isWaitingNotify = Boolean(isReplyMode && lockedReply && lockedReply.mode === 'notify');
    const isFreshNotify = Boolean(
      isWaitingNotify && lockedReply && isNotifyFreshForAutoReply(lockedReply, captureNow),
    );
    const liveSticky = this.getActiveStickyTarget();
    const sticky =
      liveSticky && liveSticky.setAt >= captureNow ? liveSticky : snapshot.stickyTarget;
    const stickyOverridesNotify = Boolean(
      isWaitingNotify && lockedReply && shouldStickyOverrideNotify(sticky, lockedReply, captureNow),
    );
    const passActiveNotifyToMatcher = isFreshNotify && !stickyOverridesNotify;
    const hasPendingAttachments = this.pendingAttachments.length > 0;

    const dispatchFollowUpToLockedReply = async (
      replyTarget: LockedReplyMessageSnapshot,
      text: string,
      pendingSessions?: Promise<unknown>,
    ): Promise<{ text: string; targetLabel: string | null } | null> => {
      if (pendingSessions && !this.sessions.some((s) => s.peer === replyTarget.agent_peer)) {
        await pendingSessions;
        if (isCancelled()) return null;
      }
      if (isCancelled()) return null;
      const targetSession = this.resolveSessionForPeer(
        replyTarget.agent_peer,
        replyTarget.source,
        replyTarget.label,
      );
      const targetLabel = this.formatHandsFreeSessionLabel(targetSession) || replyTarget.label;
      const ok = await this.dispatchToSession(targetSession, text, {
        silentToast: true,
        preserveSelection: this.waitingMessages.length > 0,
        fromVoiceCommit: true,
      });
      if (isCancelled()) return null;
      return ok ? { text, targetLabel } : null;
    };

    const hardPin = snapshot.hardPinnedSession;
    if (hardPin) {
      if (isCancelled()) return null;
      if (
        (isWaitingAsk || isWaitingNotify) &&
        lockedReply &&
        lockedReply.agent_peer === hardPin.peer &&
        this.canCommitLockedReply(lockedReply)
      ) {
        const ok = await this.replyToLockedMessage(lockedReply, trimmed, 'voice', {
          silentToast: true,
          fromVoiceCommit: true,
        });
        if (isCancelled()) return null;
        return ok ? { text: trimmed, targetLabel: lockedReply.label } : null;
      }
      const targetLabel = this.formatHandsFreeSessionLabel(hardPin);
      const ok = await this.dispatchToSession(hardPin, trimmed, {
        silentToast: true,
        fromVoiceCommit: true,
      });
      if (isCancelled()) return null;
      return ok ? { text: trimmed, targetLabel } : null;
    }

    const overrideSession =
      snapshot.liveTargetOverrideSession ??
      (this.handsFreeLockedCapture === snapshot ? this.liveTargetOverrideSession : null) ??
      null;

    if (overrideSession) {
      if (isCancelled()) return null;
      if (
        isWaitingAsk &&
        lockedReply &&
        overrideSession.peer === lockedReply.agent_peer &&
        this.canCommitLockedReply(lockedReply)
      ) {
        const ok = await this.replyToLockedMessage(lockedReply, trimmed, 'voice', {
          silentToast: true,
          fromVoiceCommit: true,
        });
        if (isCancelled()) return null;
        return ok ? { text: trimmed, targetLabel: lockedReply.label } : null;
      }
      const targetLabel = this.formatHandsFreeSessionLabel(overrideSession);
      const ok = await this.dispatchToSession(overrideSession, trimmed, {
        silentToast: true,
        fromVoiceCommit: true,
      });
      if (isCancelled()) return null;
      return ok ? { text: trimmed, targetLabel } : null;
    }

    const effectivePinned =
      snapshot.pinnedDispatchTarget &&
      !isAutoPinSupersededBySticky(
        snapshot.pinnedDispatchTarget,
        snapshot.pinnedDispatchTargetIsAuto,
        snapshot.pinnedDispatchTargetSetAt,
        sticky,
      )
        ? snapshot.pinnedDispatchTarget
        : null;

    if (!isReplyMode && effectivePinned) {
      let pinnedMatch: DispatchMatchResponse | null = null;
      try {
        pinnedMatch = await matchDispatchTarget(this.baseUrl, trimmed, { signal });
        if (isCancelled()) return null;
      } catch {
        if (isCancelled()) return null;
        // Matcher error should never block dispatching to a pinned target
      }
      if (isCancelled()) return null;
      const bareTarget = isBareSessionAddress(pinnedMatch, hasPendingAttachments);
      if (bareTarget) {
        this.switchChatToSession(bareTarget);
        return null;
      }
      if (pinnedMatch?.explicit_address && pinnedMatch.matched) {
        const cleaned = (pinnedMatch.cleaned_body ?? '').trim();
        const body = hasPendingAttachments ? cleaned : cleaned || trimmed;
        if (isCancelled()) return null;
        const ok = await this.dispatchToSession(pinnedMatch.matched.session, body, {
          silentToast: true,
          fromVoiceCommit: true,
        });
        if (isCancelled()) return null;
        return ok
          ? {
              text: body,
              targetLabel: this.formatHandsFreeSessionLabel(pinnedMatch.matched.session),
            }
          : null;
      }
      if (isCancelled()) return null;
      const targetLabel = this.formatHandsFreeSessionLabel(effectivePinned);
      const ok = await this.dispatchToSession(effectivePinned, trimmed, {
        silentToast: true,
        fromVoiceCommit: true,
      });
      if (isCancelled()) return null;
      return ok ? { text: trimmed, targetLabel } : null;
    }

    const hadSessions = this.sessions.length > 0;
    const sessionsPromise = this.refreshSessions();

    let match: DispatchMatchResponse | null = null;
    try {
      const matchOpts =
        passActiveNotifyToMatcher && lockedReply
          ? {
              activeNotifyPeer: lockedReply.agent_peer,
              activeNotifyAgeSecs: computeMessageAgeSecs(lockedReply.created_at, captureNow),
              signal,
            }
          : { signal };
      match = await matchDispatchTarget(this.baseUrl, trimmed, matchOpts);
      if (isCancelled()) return null;
    } catch (err) {
      if (isCancelled()) return null;
      // Matcher error should never block replying to a locked card or locked sticky/pinned target
      if (!isWaitingAsk && !isFreshNotify && !sticky && !effectivePinned) {
        const msg = err instanceof Error ? err.message : 'Could not route spoken message.';
        this.setHandsFreeNotice(msg, 'error', 3500);
        return null;
      }
    }

    if (!hadSessions) {
      await sessionsPromise;
      if (isCancelled()) return null;
    }

    if (isCancelled()) return null;
    const bareTarget = isBareSessionAddress(match, hasPendingAttachments);
    if (bareTarget) {
      this.switchChatToSession(bareTarget);
      return null;
    }

    // 1. Explicit agent address at start of sentence ALWAYS wins
    if (match?.explicit_address && match.matched) {
      const cleaned = (match.cleaned_body ?? '').trim();
      const body = hasPendingAttachments ? cleaned : cleaned || trimmed;
      if (isCancelled()) return null;
      if (
        isReplyMode &&
        lockedReply &&
        match.matched.session.peer === lockedReply.agent_peer &&
        this.canCommitLockedReply(lockedReply)
      ) {
        const ok = await this.replyToLockedMessage(lockedReply, body, 'voice', {
          silentToast: true,
          fromVoiceCommit: true,
        });
        if (isCancelled()) return null;
        return ok ? { text: body, targetLabel: lockedReply.label } : null;
      }
      const ok = await this.dispatchToSession(match.matched.session, body, {
        silentToast: true,
        fromVoiceCommit: true,
      });
      if (isCancelled()) return null;
      return ok
        ? {
            text: body,
            targetLabel: this.formatHandsFreeSessionLabel(match.matched.session),
          }
        : null;
    }

    // 2a. Unaddressed speech while a locked `ask` card was active replies to that `ask` card
    if (isWaitingAsk && lockedReply) {
      if (isCancelled()) return null;
      if (!this.canCommitLockedReply(lockedReply)) {
        const liveStatus = this.getMessageById(lockedReply.id)?.status ?? null;
        if (liveStatus === 'replied' && lockedReply.agent_peer.trim()) {
          return dispatchFollowUpToLockedReply(lockedReply, trimmed, sessionsPromise);
        }
        this.setHandsFreeNotice(`Already answered (${lockedReply.label})`, 'info', 3000);
        return null;
      }
      const ok = await this.replyToLockedMessage(lockedReply, trimmed, 'voice', {
        silentToast: true,
        fromVoiceCommit: true,
      });
      if (isCancelled()) return null;
      return ok ? { text: trimmed, targetLabel: lockedReply.label } : null;
    }

    // 2b. Unaddressed follow-up while 5m sticky conversation lock was active at speech onset.
    // A fresh `notify` card (<=60s) created AFTER sticky.setAt wins over the older sticky lock.
    const newerNotifyBeatsSticky = Boolean(
      isWaitingNotify &&
        lockedReply &&
        sticky &&
        lockedReply.agent_peer !== sticky.peer &&
        !stickyOverridesNotify,
    );
    if (sticky && !newerNotifyBeatsSticky) {
      if (isCancelled()) return null;
      if (
        isWaitingNotify &&
        lockedReply &&
        lockedReply.agent_peer === sticky.peer &&
        this.canCommitLockedReply(lockedReply)
      ) {
        const ok = await this.replyToLockedMessage(lockedReply, trimmed, 'voice', {
          silentToast: true,
          fromVoiceCommit: true,
        });
        if (isCancelled()) return null;
        return ok ? { text: trimmed, targetLabel: lockedReply.label } : null;
      }
      if (!this.sessions.some((s) => s.peer === sticky.peer)) {
        await sessionsPromise;
        if (isCancelled()) return null;
      }
      if (isCancelled()) return null;
      const targetSession = this.resolveStickySession(sticky);
      const targetLabel = this.formatHandsFreeSessionLabel(targetSession) || sticky.label;
      const ok = await this.dispatchToSession(targetSession, trimmed, {
        silentToast: true,
        fromVoiceCommit: true,
      });
      if (isCancelled()) return null;
      return ok ? { text: trimmed, targetLabel } : null;
    }

    // 2c. Fall back to locked notify card only when fresh (<=60s) — stale notifies fall through
    // to pinned target or server /dispatch/match (configured defaultDispatchTarget).
    if (isFreshNotify && lockedReply) {
      if (isCancelled()) return null;
      if (!this.canCommitLockedReply(lockedReply)) {
        const liveStatus = this.getMessageById(lockedReply.id)?.status ?? null;
        if (liveStatus === 'replied' && lockedReply.agent_peer.trim()) {
          return dispatchFollowUpToLockedReply(lockedReply, trimmed, sessionsPromise);
        }
        this.setHandsFreeNotice(`Already answered (${lockedReply.label})`, 'info', 3000);
        return null;
      }
      const ok = await this.replyToLockedMessage(lockedReply, trimmed, 'voice', {
        silentToast: true,
        fromVoiceCommit: true,
      });
      if (isCancelled()) return null;
      return ok ? { text: trimmed, targetLabel: lockedReply.label } : null;
    }

    // 2d. Pinned target (e.g. open Chat thread with a stale waiting notify from that peer)
    if (effectivePinned) {
      if (isCancelled()) return null;
      const targetLabel = this.formatHandsFreeSessionLabel(effectivePinned);
      const ok = await this.dispatchToSession(effectivePinned, trimmed, {
        silentToast: true,
        fromVoiceCommit: true,
      });
      if (isCancelled()) return null;
      return ok ? { text: trimmed, targetLabel } : null;
    }

    if (match?.matched) {
      if (isCancelled()) return null;
      const body = (match.cleaned_body ?? '').trim() || trimmed;
      const ok = await this.dispatchToSession(match.matched.session, body, {
        silentToast: true,
        fromVoiceCommit: true,
      });
      if (isCancelled()) return null;
      return ok
        ? {
            text: body,
            targetLabel: this.formatHandsFreeSessionLabel(match.matched.session),
          }
        : null;
    }

    if (isCancelled()) return null;
    const snippet = trimmed.length > 42 ? `${trimmed.slice(0, 42)}…` : trimmed;
    this.setHandsFreeNotice(`No agent matched: "${snippet}"`, 'warn', 3500);
    return null;
  }

  async loadSpeakerStatus(silent = false): Promise<SpeakerProfileStatus | null> {
    if (!this.canCompose) {
      this.speakerStatus = null;
      this.speakerUnavailable = false;
      this.speakerError = null;
      return null;
    }
    if (!silent) {
      this.speakerLoading = true;
      this.speakerError = null;
    }
    try {
      const status = await fetchSpeakerStatus(this.baseUrl);
      if (this.disposed) return null;
      this.speakerStatus = status;
      this.speakerUnavailable = false;
      this.speakerError = null;
      return status;
    } catch (err) {
      if (this.disposed) return null;
      if (err instanceof ApiError && (err.status === 404 || err.status === 501)) {
        this.speakerUnavailable = true;
        this.speakerStatus = null;
        this.speakerError = null;
      } else if (!silent) {
        this.speakerUnavailable = true;
        this.speakerError =
          err instanceof Error ? err.message : 'Could not reach speaker voice lock endpoint.';
      }
      return null;
    } finally {
      if (!silent) {
        this.speakerLoading = false;
      }
    }
  }

  async saveSpeakerSettings(patch: UpdateSpeakerSettingsRequest): Promise<boolean> {
    if (!this.canCompose || this.speakerSaving) return false;
    this.speakerSaving = true;
    this.speakerError = null;
    try {
      const updated = await updateSpeakerSettings(this.baseUrl, patch);
      if (this.disposed) return false;
      this.speakerStatus = updated;
      this.speakerUnavailable = false;
      if (patch.enabled !== undefined) {
        this.showToast(
          updated.enabled ? 'Speaker voice lock enabled.' : 'Speaker voice lock turned off.',
          updated.enabled ? 'ok' : 'info',
        );
      } else if (patch.threshold !== undefined) {
        this.showToast(`Voice match threshold set to ${updated.threshold.toFixed(2)}.`, 'ok');
      } else if (patch.apply_to_ptt !== undefined) {
        this.showToast(
          updated.apply_to_ptt
            ? 'Voice lock now applies to Hands-Free and Hold-to-Talk.'
            : 'Voice lock applies to Hands-Free only.',
          'info',
        );
      }
      return true;
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Could not update speaker settings.';
      this.speakerError = msg;
      this.showToast(msg, 'error');
      return false;
    } finally {
      this.speakerSaving = false;
    }
  }

  async enrollSpeaker(blob: Blob): Promise<SpeakerProfileStatus | null> {
    if (!this.canCompose || this.speakerSaving) return null;
    this.speakerSaving = true;
    this.speakerError = null;
    try {
      const res = await enrollSpeakerSample(this.baseUrl, blob, 'enroll.wav');
      if (this.disposed) return null;
      this.speakerStatus = res.status;
      this.speakerUnavailable = false;
      const count = res.status.sample_count;
      this.showToast(
        `Voice sample recorded (${count} ${count === 1 ? 'sample' : 'samples'} enrolled).`,
        'ok',
      );
      return res.status;
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Could not enroll voice sample.';
      this.speakerError = msg;
      this.showToast(msg, 'error');
      return null;
    } finally {
      this.speakerSaving = false;
    }
  }

  async verifySpeaker(blob: Blob): Promise<SpeakerVerifyResponse | null> {
    if (!this.canCompose || this.speakerSaving) return null;
    this.speakerSaving = true;
    this.speakerError = null;
    try {
      const res = await verifySpeakerSample(this.baseUrl, blob, 'verify.wav');
      if (this.disposed) return null;
      return res;
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Could not verify voice sample.';
      this.speakerError = msg;
      this.showToast(msg, 'error');
      return null;
    } finally {
      this.speakerSaving = false;
    }
  }

  async deleteSpeakerProfile(): Promise<boolean> {
    if (!this.canCompose || this.speakerSaving) return false;
    this.speakerSaving = true;
    this.speakerError = null;
    try {
      const updated = await clearSpeakerProfile(this.baseUrl);
      if (this.disposed) return false;
      this.speakerStatus = updated;
      this.speakerUnavailable = false;
      this.showToast('Voiceprint cleared.', 'info');
      return true;
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Could not clear voiceprint.';
      this.speakerError = msg;
      this.showToast(msg, 'error');
      return false;
    } finally {
      this.speakerSaving = false;
    }
  }

  async loadDictionary(silent = false): Promise<DictionaryResponse | null> {
    if (!this.canCompose) {
      this.dictionaryConfig = null;
      this.dictionaryBuiltinEntries = [];
      this.dictionaryUnavailable = false;
      this.dictionaryError = null;
      return null;
    }
    if (!silent) {
      this.dictionaryLoading = true;
      this.dictionaryError = null;
    }
    try {
      const res = await fetchDictionary(this.baseUrl);
      if (this.disposed) return null;
      this.dictionaryConfig = res.config;
      this.dictionaryBuiltinEntries = res.builtin_entries;
      this.dictionaryUnavailable = false;
      this.dictionaryError = null;
      return res;
    } catch (err) {
      if (this.disposed) return null;
      if (err instanceof ApiError && (err.status === 404 || err.status === 501)) {
        this.dictionaryUnavailable = true;
        this.dictionaryConfig = null;
        this.dictionaryBuiltinEntries = [];
        this.dictionaryError = null;
      } else if (!silent) {
        this.dictionaryUnavailable = true;
        this.dictionaryError =
          err instanceof Error ? err.message : 'Could not reach custom dictionary endpoint.';
      }
      return null;
    } finally {
      if (!silent) {
        this.dictionaryLoading = false;
      }
    }
  }

  async saveDictionary(
    patch: UpdateDictionaryRequest,
    toastMsg?: string,
  ): Promise<boolean> {
    if (!this.canCompose || this.dictionarySaving) return false;
    this.dictionarySaving = true;
    this.dictionaryError = null;
    try {
      const updated = await updateDictionary(this.baseUrl, patch);
      if (this.disposed) return false;
      this.dictionaryConfig = updated.config;
      this.dictionaryBuiltinEntries = updated.builtin_entries;
      this.dictionaryUnavailable = false;
      if (toastMsg) {
        this.showToast(toastMsg, 'ok');
      }
      return true;
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Could not update custom dictionary.';
      this.dictionaryError = msg;
      this.showToast(msg, 'error');
      return false;
    } finally {
      this.dictionarySaving = false;
    }
  }

  async dismissMessage(id: string): Promise<void> {
    if (this.replyBusy || this.markingAllRead) return;
    const target = this.messages.find((m) => m.id === id);
    if (!target || target.status !== 'waiting') return;

    this.replyBusy = true;
    try {
      await dismissMessage(this.baseUrl, target.id);
      this.markDismissed(target.id);
      this.messageRemovedListener?.(target.id);
      this.recomputeUnread();
      this.advanceSelectionAfterResolve(target.id);
      this.showToast(
        target.mode === 'ask' ? 'Message discarded.' : 'Notification dismissed.',
        'info',
      );
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : 'Could not dismiss message.',
        'error',
      );
    } finally {
      this.replyBusy = false;
    }
  }

  async dismissActive(): Promise<void> {
    const target = this.activeMessage;
    if (!target || target.status !== 'waiting') return;
    await this.dismissMessage(target.id);
  }

  async markAllMessagesRead(): Promise<boolean> {
    if (!this.canCompose || this.markingAllRead) return false;
    if (this.unreadCount === 0 && this.waitingMessages.length === 0) return false;

    const prevWaitingIds = this.waitingMessages.map((m) => m.id);
    this.markingAllRead = true;
    try {
      const resp = await markAllMessagesRead(this.baseUrl);
      if (this.disposed) return false;

      const now = new Date().toISOString();
      this.messages = this.sortMessages(
        this.messages.map((m) =>
          m.status === 'waiting'
            ? { ...m, status: 'dismissed', replied_at: m.replied_at ?? now }
            : m,
        ),
      );
      for (const id of prevWaitingIds) {
        this.messageRemovedListener?.(id);
      }
      this.setUnreadCount(resp.unread_count);

      const n = resp.dismissed_count;
      this.showToast(
        n === 1 ? 'Marked 1 message read' : `Marked ${n} messages read`,
        'ok',
      );
      return true;
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : 'Could not mark messages read.',
        'error',
      );
      return false;
    } finally {
      this.markingAllRead = false;
    }
  }

  async toggleWebPush(): Promise<void> {
    if (!this.pushSupported || this.pushBusy) return;
    this.pushBusy = true;
    this.pushError = null;

    try {
      const reg = await navigator.serviceWorker.ready;
      const existing = await reg.pushManager.getSubscription();

      if (this.pushSubscribed && existing) {
        await existing.unsubscribe();
        this.pushSubscribed = false;
        this.showToast('Web Push notifications disabled on this device.', 'info');
        return;
      }

      const vapidKey = this.serverConfig?.vapid_public_key;
      if (!vapidKey) {
        this.pushError = 'Server has no VAPID public key configured.';
        return;
      }

      const perm = await Notification.requestPermission();
      if (perm !== 'granted') {
        this.pushError = 'Notification permission was not granted.';
        return;
      }

      const sub =
        existing ??
        (await reg.pushManager.subscribe({
          userVisibleOnly: true,
          applicationServerKey: urlBase64ToUint8Array(vapidKey),
        }));

      const p256dh = arrayBufferToBase64Url(sub.getKey('p256dh'));
      const authSecret = arrayBufferToBase64Url(sub.getKey('auth'));
      await subscribeWebPush(this.baseUrl, {
        device_id: this.deviceId,
        endpoint: sub.endpoint,
        p256dh,
        auth_secret: authSecret,
      });

      this.pushSubscribed = true;
      this.showToast('Web Push enabled for lock-screen alerts.', 'ok');
    } catch (err) {
      this.pushError =
        err instanceof Error ? err.message : 'Could not update Web Push subscription.';
    } finally {
      this.pushBusy = false;
    }
  }

  private async checkPushSubscription(): Promise<void> {
    if (!this.pushSupported) return;
    try {
      const reg = await navigator.serviceWorker.ready;
      const sub = await reg.pushManager.getSubscription();
      this.pushSubscribed = Boolean(sub);
    } catch {
      this.pushSubscribed = false;
    }
  }

  getVoiceSpeed(voiceId: string): number {
    const raw = this.voiceSpeeds[voiceId];
    return typeof raw === 'number' && Number.isFinite(raw) ? raw : 1.0;
  }

  getSessionSpeed(peer: string): number | null {
    const raw = this.sessionSpeeds[peer];
    return typeof raw === 'number' && Number.isFinite(raw) ? raw : null;
  }

  async cycleVoiceSpeed(voiceId: string): Promise<number> {
    const current = this.getVoiceSpeed(voiceId);
    let closestIdx = 0;
    let bestDiff = Number.POSITIVE_INFINITY;
    for (let i = 0; i < VOICE_SPEED_STEPS.length; i += 1) {
      const diff = Math.abs(VOICE_SPEED_STEPS[i] - current);
      if (diff < bestDiff) {
        bestDiff = diff;
        closestIdx = i;
      }
    }
    const next = VOICE_SPEED_STEPS[(closestIdx + 1) % VOICE_SPEED_STEPS.length] ?? 1.0;
    const ok = await this.setVoiceConfig({
      voice_speed: { voice_id: voiceId, speed: next },
    });
    return ok ? this.getVoiceSpeed(voiceId) : current;
  }

  private rememberIntroVoice(voiceId: string | null | undefined): void {
    const normalized = normalizeVoiceSetting(voiceId, 'none');
    if (!normalized) return;
    this.lastIntroVoice = normalized;
    saveLastIntroVoice(normalized);
  }

  async toggleIntroMuted(): Promise<boolean> {
    if (this.activeIntroVoice) {
      this.rememberIntroVoice(this.activeIntroVoice);
      return this.setVoiceConfig({ intro_voice: 'none' });
    }
    const restore = this.lastIntroVoice || DEFAULT_INTRO_VOICE;
    return this.setVoiceConfig({ intro_voice: restore });
  }

  private applyVoicesCatalog(
    catalog: VoicesCatalogResponse,
    preserveExistingPresets = false,
  ): void {
    if (!preserveExistingPresets || (Array.isArray(catalog.voices) && catalog.voices.length > 0)) {
      this.voicePresets = catalog.voices ?? [];
    }
    this.activeDefaultVoice = normalizeVoiceSetting(catalog.default_voice, 'auto');
    this.activeIntroVoice = normalizeVoiceSetting(catalog.intro_voice, 'none');
    if (this.activeIntroVoice) {
      this.rememberIntroVoice(this.activeIntroVoice);
    }
    this.voiceSpeeds = catalog.voice_speeds ? { ...catalog.voice_speeds } : {};
    if (catalog.session_voices !== undefined) {
      this.sessionVoices = { ...catalog.session_voices };
    } else if (!preserveExistingPresets) {
      this.sessionVoices = {};
    }
    this.sessionSpeeds = catalog.session_speeds ? { ...catalog.session_speeds } : {};
    this.activeVoiceModel = catalog.active_model ?? null;
    this.voiceModels = catalog.models ?? [];
    if (catalog.tts_provider) {
      this.voiceTtsProvider = catalog.tts_provider;
    }
    const normalizedPause = normalizePausePreset(catalog.pause_preset);
    if (normalizedPause) {
      this.activePausePreset = normalizedPause;
      this.pausePresetAvailable = true;
    } else if (!preserveExistingPresets) {
      this.activePausePreset = DEFAULT_PAUSE_PRESET;
      this.pausePresetAvailable = false;
    }
    const normalizedProvider = normalizeVoiceProviderPreference(catalog.preferred_voice_provider);
    if (normalizedProvider) {
      this.preferredVoiceProvider = normalizedProvider;
    } else if (!preserveExistingPresets) {
      this.preferredVoiceProvider = DEFAULT_VOICE_PROVIDER_PREFERENCE;
    }
  }

  async loadVoicesCatalog(): Promise<void> {
    if (this.desktopRuntime && !this.baseUrl) {
      this.voicePresets = [];
      this.activeDefaultVoice = null;
      this.activeIntroVoice = null;
      this.voiceSpeeds = {};
      this.sessionVoices = {};
      this.sessionSpeeds = {};
      this.activeVoiceModel = null;
      this.voiceModels = [];
      this.activePausePreset = DEFAULT_PAUSE_PRESET;
      this.preferredVoiceProvider = DEFAULT_VOICE_PROVIDER_PREFERENCE;
      this.voiceTtsProvider = null;
      this.pausePresetAvailable = false;
      this.voicesError = null;
      return;
    }
    this.voicesLoading = true;
    this.voicesError = null;
    try {
      const catalog = await fetchVoicesCatalog(this.baseUrl);
      this.applyVoicesCatalog(catalog);
    } catch (err) {
      this.voicesError =
        err instanceof Error ? err.message : 'Could not load voice presets.';
    } finally {
      this.voicesLoading = false;
    }
  }

  async setSessionVoice(peer: string, voiceId: string | null): Promise<void> {
    if (this.voicesSaving || !this.canCompose) return;
    this.voicesSaving = true;
    this.voicesError = null;
    try {
      const updated = await updateVoiceConfig(this.baseUrl, {
        session_voice: { peer, voice_id: voiceId },
      });
      this.applyVoicesCatalog(updated, true);
      if (updated.session_voices === undefined) {
        const next = { ...this.sessionVoices };
        if (voiceId) {
          next[peer] = voiceId;
        } else {
          delete next[peer];
        }
        this.sessionVoices = next;
      }

      const session = this.sessions.find((s) => s.peer === peer);
      const sessionName = session?.title?.trim() || session?.project?.trim() || peer;
      if (voiceId) {
        const match = findVoicePreset(this.voicePresets, voiceId);
        const voiceLabel = match ? match.label : voiceId;
        this.showToast(`Voice for ${sessionName} set to ${voiceLabel}.`, 'ok');
      } else {
        this.showToast(`Voice override cleared for ${sessionName}.`, 'info');
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Could not update session voice.';
      this.voicesError = msg;
      this.showToast(msg, 'error');
    } finally {
      this.voicesSaving = false;
    }
  }

  async setSessionSpeed(peer: string, speed: number | null): Promise<void> {
    if (this.voicesSaving || !this.canCompose) return;
    const normalizedSpeed =
      speed === null
        ? null
        : Math.round(Math.max(MIN_TTS_SPEED, Math.min(MAX_TTS_SPEED, speed)) * 100) / 100;
    this.voicesSaving = true;
    this.voicesError = null;
    try {
      const updated = await updateVoiceConfig(this.baseUrl, {
        session_speed: { peer, speed: normalizedSpeed },
      });
      this.applyVoicesCatalog(updated, true);

      if (normalizedSpeed !== null) {
        const saved = this.getSessionSpeed(peer) ?? normalizedSpeed;
        this.showToast(`Speed ${formatVoiceSpeed(saved)} saved`, 'ok');
      } else {
        this.showToast('Speed reset to default', 'info');
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Could not update session speed.';
      this.voicesError = msg;
      this.showToast(msg, 'error');
    } finally {
      this.voicesSaving = false;
    }
  }

  async setActiveVoiceModel(modelId: string): Promise<void> {
    if (this.voiceModelSwitching || modelId === this.activeVoiceModel) return;
    this.voiceModelSwitching = true;
    this.voicesError = null;
    try {
      const updated = await updateVoiceConfig(this.baseUrl, { model_id: modelId });
      this.applyVoicesCatalog(updated, true);
      const targetId = this.activeVoiceModel ?? modelId;
      const matched = this.voiceModels.find((m) => m.id === targetId);
      const label = matched ? matched.label : targetId;
      this.showToast(`Switched speech model to ${label}`, 'ok');
    } catch (err) {
      const message =
        err instanceof Error ? err.message : 'Could not switch speech model.';
      this.voicesError = message;
      this.showToast(message, 'error');
    } finally {
      this.voiceModelSwitching = false;
    }
  }

  async setPausePreset(preset: PausePreset): Promise<boolean> {
    if (preset === this.activePausePreset) return true;
    return this.setVoiceConfig({ pause_preset: preset });
  }

  async setPreferredVoiceProvider(pref: VoiceProviderPreference): Promise<boolean> {
    if (pref === this.preferredVoiceProvider) return true;
    return this.setVoiceConfig({ preferred_voice_provider: pref });
  }

  async setVoiceConfig(patch: UpdateVoiceConfigRequest): Promise<boolean> {
    if (this.voicesSaving) return false;
    this.voicesSaving = true;
    try {
      const updated = await updateVoiceConfig(this.baseUrl, patch);
      this.applyVoicesCatalog(updated, true);
      if (patch.pause_preset !== undefined && !normalizePausePreset(updated.pause_preset)) {
        this.activePausePreset = patch.pause_preset;
      }
      if (
        patch.preferred_voice_provider !== undefined &&
        !normalizeVoiceProviderPreference(updated.preferred_voice_provider)
      ) {
        this.preferredVoiceProvider = patch.preferred_voice_provider;
      }
      this.voicesError = null;

      if (
        patch.preferred_voice_provider !== undefined &&
        patch.pause_preset === undefined &&
        patch.default_voice === undefined &&
        patch.intro_voice === undefined &&
        patch.voice_speed === undefined
      ) {
        const saved = this.preferredVoiceProvider;
        if (saved === 'google_chirp') {
          this.showToast('Agent voices restricted to Google Chirp.', 'ok');
        } else if (saved === 'local') {
          this.showToast('Agent voices restricted to Local (Qwen).', 'ok');
        } else {
          this.showToast('Agent voice source set to All providers.', 'info');
        }
      } else if (
        patch.pause_preset !== undefined &&
        patch.default_voice === undefined &&
        patch.intro_voice === undefined &&
        patch.voice_speed === undefined &&
        patch.preferred_voice_provider === undefined
      ) {
        const saved = this.activePausePreset;
        const label =
          saved === 'off'
            ? 'Off'
            : saved === 'brisk'
              ? 'Brisk'
              : saved === 'balanced'
                ? 'Balanced'
                : 'Studio';
        this.showToast(`Sentence pauses set to ${label}.`, saved === 'off' ? 'info' : 'ok');
      } else if (
        patch.voice_speed !== undefined &&
        patch.default_voice === undefined &&
        patch.intro_voice === undefined &&
        patch.pause_preset === undefined &&
        patch.preferred_voice_provider === undefined
      ) {
        const match = findVoicePreset(this.voicePresets, patch.voice_speed.voice_id);
        const label = match ? match.label : patch.voice_speed.voice_id;
        const savedSpeed = this.getVoiceSpeed(patch.voice_speed.voice_id);
        const formatted = formatVoiceSpeed(savedSpeed);
        if (Math.abs(savedSpeed - 1.0) < 0.001) {
          this.showToast(`${label} speed reset to ${formatted}.`, 'info');
        } else {
          this.showToast(`${label} speed set to ${formatted}.`, 'ok');
        }
      } else if (
        patch.default_voice !== undefined &&
        patch.intro_voice === undefined &&
        patch.voice_speed === undefined &&
        patch.pause_preset === undefined &&
        patch.preferred_voice_provider === undefined
      ) {
        if (patch.default_voice === 'auto' || !this.activeDefaultVoice) {
          this.showToast('Main voice set to per-agent.', 'ok');
        } else {
          const match = findVoicePreset(this.voicePresets, this.activeDefaultVoice);
          this.showToast(
            `Main voice set to ${match ? match.label : this.activeDefaultVoice}.`,
            'ok',
          );
        }
      } else if (
        patch.intro_voice !== undefined &&
        patch.default_voice === undefined &&
        patch.voice_speed === undefined &&
        patch.pause_preset === undefined &&
        patch.preferred_voice_provider === undefined
      ) {
        if (patch.intro_voice === 'none' || !this.activeIntroVoice) {
          const remembered = findVoicePreset(this.voicePresets, this.lastIntroVoice);
          this.showToast(
            `Spoken intro muted (${remembered ? remembered.label : this.lastIntroVoice} saved).`,
            'info',
          );
        } else {
          this.rememberIntroVoice(this.activeIntroVoice);
          const match = findVoicePreset(this.voicePresets, this.activeIntroVoice);
          this.showToast(
            `Spoken intro active: ${match ? match.label : this.activeIntroVoice}.`,
            'ok',
          );
        }
      } else {
        this.showToast('Voice settings updated.', 'ok');
      }
      return true;
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : 'Could not update voice settings.',
        'error',
      );
      return false;
    } finally {
      this.voicesSaving = false;
    }
  }

  private applyDispatchConfig(cfg: DispatchConfigResponse): void {
    if (cfg.default_target !== undefined) {
      const saved = cfg.default_target?.trim() || null;
      this.defaultDispatchTarget = saved;
      if (this.serverConfig) {
        this.serverConfig = {
          ...this.serverConfig,
          default_dispatch_target: saved,
        };
      }
    }
    if (typeof cfg.friendly_names_enabled === 'boolean') {
      this.friendlyNamesEnabled = cfg.friendly_names_enabled;
    }
    if (cfg.session_nicknames !== undefined) {
      this.sessionNicknames = { ...cfg.session_nicknames };
    }
    if (Array.isArray(cfg.session_order)) {
      const sanitized = sanitizeSessionOrder(cfg.session_order);
      this.sessionOrder = sanitized;
      saveSessionOrder(sanitized);
      if (!this.hasSavedChatSessionSortMode && sanitized.length > 0) {
        this.chatSessionSortMode = 'custom';
      }
    }
  }

  async setDefaultDispatchTarget(target: string | null): Promise<boolean> {
    if (this.defaultDispatchSaving || !this.canCompose) return false;
    this.defaultDispatchSaving = true;
    const trimmed = target?.trim() ?? '';
    const payload = trimmed ? trimmed : null;
    try {
      const res = await updateDispatchConfig(this.baseUrl, { default_target: payload });
      this.applyDispatchConfig(res);
      const saved = res.default_target?.trim() || null;
      if (saved) {
        this.showToast(`Default catch-all session set to "${saved}".`, 'ok');
      } else {
        this.showToast('Default catch-all session cleared.', 'info');
      }
      return true;
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : 'Could not update default catch-all session.',
        'error',
      );
      return false;
    } finally {
      this.defaultDispatchSaving = false;
    }
  }

  async setFriendlyNamesEnabled(enabled: boolean): Promise<void> {
    if (this.friendlyNamesSaving || !this.canCompose) return;
    this.friendlyNamesSaving = true;
    try {
      const res = await updateDispatchConfig(this.baseUrl, {
        friendly_names_enabled: enabled,
      });
      this.applyDispatchConfig(res);
      if (res.friendly_names_enabled === undefined) {
        this.friendlyNamesEnabled = enabled;
      }
      await this.refreshSessions();
      this.showToast(
        this.friendlyNamesEnabled
          ? 'Friendly agent names enabled.'
          : 'Friendly agent names turned off.',
        this.friendlyNamesEnabled ? 'ok' : 'info',
      );
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : 'Could not update friendly agent names.',
        'error',
      );
    } finally {
      this.friendlyNamesSaving = false;
    }
  }

  async setSessionNickname(peer: string, nickname: string | null): Promise<void> {
    if (this.friendlyNamesSaving || !this.canCompose) return;
    this.friendlyNamesSaving = true;
    const trimmed = nickname?.trim() ?? '';
    const payload = trimmed ? trimmed : null;
    try {
      const res = await updateDispatchConfig(this.baseUrl, {
        session_nickname: { peer, nickname: payload },
      });
      this.applyDispatchConfig(res);
      if (res.session_nicknames === undefined) {
        const next = { ...this.sessionNicknames };
        if (payload) {
          next[peer] = payload;
        } else {
          delete next[peer];
        }
        this.sessionNicknames = next;
      }
      await this.refreshSessions();
      if (payload) {
        this.showToast(`Named ${peer} as ${payload}`, 'ok');
      } else {
        this.showToast(`Reset callsign for ${peer}`, 'info');
      }
    } catch (err) {
      this.showToast(
        err instanceof Error ? err.message : `Could not update callsign for ${peer}.`,
        'error',
      );
    } finally {
      this.friendlyNamesSaving = false;
    }
  }

  private async loadConfig(): Promise<void> {
    this.configError = null;
    try {
      const [config, dispatchCfg] = await Promise.all([
        fetchConfig(this.baseUrl),
        fetchDispatchConfig(this.baseUrl).catch(() => null),
      ]);
      this.serverConfig = config;
      this.defaultDispatchTarget = config?.default_dispatch_target?.trim() || null;
      if (dispatchCfg) {
        this.applyDispatchConfig(dispatchCfg);
      }
      void this.loadSpeakerStatus(true);
      void this.loadDictionary(true);
    } catch (err) {
      this.configError = err instanceof Error ? err.message : 'Server unreachable.';
    }
  }

  private resolveClientAppVersion(): string | undefined {
    if (typeof window !== 'undefined' && this.nativeAndroidRuntime) {
      try {
        const nativeVersion = window.VoxLoopAndroid?.getVersion?.()?.trim();
        if (nativeVersion) return nativeVersion;
      } catch {
        // Ignore bridge errors
      }
      // Omit on native Android without getVersion() so server COALESCE keeps the APK's version.
      return undefined;
    }
    const pkgVersion = typeof webPkg.version === 'string' ? webPkg.version.trim() : '';
    return pkgVersion || undefined;
  }

  private async registerSelf(): Promise<void> {
    try {
      const appVersion = this.resolveClientAppVersion();
      await registerDevice(this.baseUrl, {
        device_id: this.deviceId,
        label: this.deviceLabel,
        platform: this.platform,
        ...(appVersion ? { app_version: appVersion } : {}),
      });
    } catch {
      // SSE reconnect will retry on connection
    }
  }

  private connectStream(): void {
    this.closeStream();
    if (this.disposed) return;

    this.connectionState = this.reconnectAttempt === 0 ? 'connecting' : 'reconnecting';
    const url = apiUrl(this.baseUrl, `/stream?device_id=${encodeURIComponent(this.deviceId)}`);

    try {
      const es = new EventSource(url);
      this.eventSource = es;

      const touchActivity = () => {
        this.lastStreamActivityAt = Date.now();
      };

      es.onopen = () => {
        if (this.disposed || this.eventSource !== es) return;
        touchActivity();
        this.connectionState = 'connected';
        this.reconnectAttempt = 0;
        if (this.streamWatchdogTimer !== null) {
          window.clearInterval(this.streamWatchdogTimer);
        }
        this.streamWatchdogTimer = window.setInterval(() => {
          if (this.disposed || this.eventSource !== es) return;
          if (Date.now() - this.lastStreamActivityAt > 45_000) {
            this.reconnectAttempt = Math.max(this.reconnectAttempt, 1);
            this.closeStream();
            this.connectStream();
          }
        }, 15_000);
        void this.registerSelf();
        void this.refreshSessions();
        if (!this.serverConfig) {
          void this.loadConfig();
        }
      };

      const handleRaw = (rawData: string, fallbackType?: StreamEvent['type']) => {
        touchActivity();
        if (!rawData) return;
        try {
          const parsed = JSON.parse(rawData) as Record<string, unknown>;
          const event = (
            typeof parsed.type === 'string' || !fallbackType
              ? parsed
              : { ...parsed, type: fallbackType }
          ) as StreamEvent;
          this.applyStreamEvent(event);
        } catch {
          // Ignore non-JSON keepalive comments
        }
      };

      es.onmessage = (ev: MessageEvent<string>) => {
        handleRaw(ev.data);
      };

      es.addEventListener('ping', () => {
        touchActivity();
      });

      for (const evtName of STREAM_EVENT_TYPES) {
        es.addEventListener(evtName, (ev: Event) => {
          const msgEv = ev as MessageEvent<string>;
          handleRaw(msgEv.data, evtName);
        });
      }

      es.onerror = () => {
        this.closeStream();
        if (this.disposed) return;
        this.connectionState = navigator.onLine === false ? 'offline' : 'reconnecting';
        const delayMs = Math.min(15000, 1000 * 2 ** Math.min(this.reconnectAttempt, 4));
        this.reconnectAttempt += 1;
        this.reconnectTimer = window.setTimeout(() => {
          this.connectStream();
        }, delayMs);
      };
    } catch {
      this.connectionState = 'offline';
    }
  }

  private closeStream(): void {
    if (this.streamWatchdogTimer !== null) {
      window.clearInterval(this.streamWatchdogTimer);
      this.streamWatchdogTimer = null;
    }
    if (this.reconnectTimer !== null) {
      window.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.eventSource) {
      this.eventSource.close();
      this.eventSource = null;
    }
  }

  private applyStreamEvent(event: StreamEvent): void {
    switch (event.type) {
      case 'queue_snapshot': {
        const prevWaitingIds = new Set(
          this.messages.filter((m) => m.status === 'waiting').map((m) => m.id),
        );
        this.messages = this.sortMessages(event.messages);
        this.dispatches = this.sortDispatches(event.dispatches ?? []);
        if (this.pendingAttachments.length > 0) {
          for (const msg of this.messages) {
            this.pruneConsumedPendingAttachments(msg.reply_attachments);
          }
          for (const disp of this.dispatches) {
            this.pruneConsumedPendingAttachments(disp.attachments);
          }
        }
        this.devices = event.devices;
        this.activeSpeakerDeviceId = event.active_speaker_device_id;
        this.setUnreadCount(event.unread_count);

        const nextWaitingIds = new Set(
          this.messages.filter((m) => m.status === 'waiting').map((m) => m.id),
        );
        for (const id of prevWaitingIds) {
          if (!nextWaitingIds.has(id)) {
            this.messageRemovedListener?.(id);
          }
        }
        if (
          this.pendingFollowMessageId &&
          (!this.isActiveSpeaker || this.isDnd || !nextWaitingIds.has(this.pendingFollowMessageId))
        ) {
          this.clearPendingFollow();
        }

        if (this.pendingDeepLinkId) {
          const target = this.messages.find((m) => m.id === this.pendingDeepLinkId);
          if (target) {
            this.selectedDispatchId = null;
            this.selectedMessageId = target.id;
            this.pendingDeepLinkId = null;
          }
        }
        if (
          this.selectedDispatchId &&
          !this.dispatches.some((d) => d.id === this.selectedDispatchId)
        ) {
          this.selectedDispatchId = null;
        }
        if (this.activeThreadPeer) {
          const peerMsgs = this.messages.filter((m) => m.agent_peer === this.activeThreadPeer);
          const currentStillValid = peerMsgs.some((m) => m.id === this.selectedMessageId);
          if (!currentStillValid) {
            const waitingAsk = peerMsgs.find((m) => m.status === 'waiting' && m.mode === 'ask');
            const waitingAny = waitingAsk ?? peerMsgs.find((m) => m.status === 'waiting');
            this.selectedMessageId = waitingAny?.id ?? peerMsgs[0]?.id ?? null;
          }
        } else if (
          !this.selectedMessageId ||
          !this.messages.some((m) => m.id === this.selectedMessageId)
        ) {
          this.selectedMessageId = this.waitingAskMessages[0]?.id ?? this.messages[0]?.id ?? null;
        }
        if (this.activePlaybackMessageId) {
          this.maybeFollowPlaybackMessage(this.activePlaybackMessageId);
        }
        break;
      }

      case 'message_created': {
        const alreadyKnown = this.messages.some((m) => m.id === event.message.id);
        const isWaiting = event.message.status === 'waiting';
        const voiceCaptureLocked = this.isVoiceCaptureLocked();
        const prevActiveMessageId = !this.activeDispatch ? (this.activeMessage?.id ?? null) : null;
        const viewingWaitingAsk = Boolean(
          !this.activeDispatch &&
            this.activeMessage &&
            this.activeMessage.status === 'waiting' &&
            this.activeMessage.mode === 'ask' &&
            (!this.activeThreadPeer || this.activeMessage.agent_peer === this.activeThreadPeer),
        );
        const isCurrentPlaybackMsg = Boolean(
          this.activePlaybackMessageId && this.activePlaybackMessageId === event.message.id,
        );
        const playbackIdle = !this.isPlaybackBusyForAutoFollow();
        this.upsertMessage(event.message);
        this.setUnreadCount(event.unread_count);

        if (voiceCaptureLocked || !isWaiting) {
          if (!this.activeDispatch && !this.selectedMessageId && prevActiveMessageId) {
            this.selectedMessageId = prevActiveMessageId;
          }
        } else if (
          this.viewMode === 'chat' &&
          !this.settingsOpen &&
          !this.hardPinnedSession &&
          this.settings.chatFollowIncoming &&
          !alreadyKnown &&
          event.message.agent_peer &&
          (playbackIdle || isCurrentPlaybackMsg)
        ) {
          this.lastPlaybackFollowMessageId = event.message.id;
          if (event.message.agent_peer !== this.activeThreadPeer) {
            this.selectChatSession(event.message.agent_peer);
          } else if (!viewingWaitingAsk) {
            this.selectedDispatchId = null;
            this.selectedMessageId = event.message.id;
          }
        } else if (this.activeThreadPeer) {
          if (
            event.message.agent_peer === this.activeThreadPeer &&
            !alreadyKnown &&
            !viewingWaitingAsk
          ) {
            this.selectedDispatchId = null;
            this.selectedMessageId = event.message.id;
          }
        } else if (!alreadyKnown && !viewingWaitingAsk) {
          this.selectedDispatchId = null;
          this.selectedMessageId = event.message.id;
        } else if (!this.activeDispatch && !viewingWaitingAsk) {
          this.selectedMessageId = event.message.id;
        }
        if (!alreadyKnown && isWaiting) {
          if (this.isActiveSpeaker && !this.isDnd && playbackIdle && !isCurrentPlaybackMsg) {
            this.setPendingFollow(event.message.id);
          }
          if (this.isActiveSpeaker && !this.nativeAndroidRuntime) {
            this.autoAcknowledgeOlderNotifications(event.message.id);
          }
          this.messageCreatedListener?.(event.message);
        }
        break;
      }

      case 'message_audio_ready': {
        this.messages = this.messages.map((m) =>
          m.id === event.id
            ? {
                ...m,
                audio_url: event.audio_url ?? m.audio_url,
                duration_ms: event.duration_ms ?? m.duration_ms,
              }
            : m,
        );
        if (this.pendingFollowMessageId === event.id && !event.audio_url && event.error) {
          this.clearPendingFollow();
        }
        this.messageAudioReadyListener?.(
          event.id,
          event.audio_url ?? null,
          event.duration_ms ?? null,
          event.error ?? null,
        );
        break;
      }

      case 'message_replied': {
        this.upsertMessage(event.message);
        this.pruneConsumedPendingAttachments(event.message.reply_attachments);
        this.setUnreadCount(event.unread_count);
        if (this.pendingFollowMessageId === event.message.id) {
          this.clearPendingFollow();
        }
        this.messageRemovedListener?.(event.message.id);
        this.advanceSelectionAfterResolve(event.message.id);
        if (event.message.agent_peer) {
          this.setStickyTarget(
            event.message.agent_peer,
            this.resolveSessionSourceForPeer(event.message.agent_peer),
            this.formatMessageTargetLabel(event.message),
          );
        }
        break;
      }

      case 'message_dismissed': {
        this.markDismissed(event.id);
        this.setUnreadCount(event.unread_count);
        if (this.pendingFollowMessageId === event.id) {
          this.clearPendingFollow();
        }
        this.messageRemovedListener?.(event.id);
        this.advanceSelectionAfterResolve(event.id);
        break;
      }

      case 'dispatch_sent': {
        this.upsertDispatch(event.dispatch);
        this.pruneConsumedPendingAttachments(event.dispatch.attachments);
        if (event.dispatch.peer) {
          const dispatchLabel =
            this.getSessionNickname(event.dispatch.peer) ||
            event.dispatch.title?.trim() ||
            (event.dispatch.project?.trim() && event.dispatch.project.trim() !== event.dispatch.peer
              ? event.dispatch.project.trim()
              : null);
          this.setStickyTarget(
            event.dispatch.peer,
            event.dispatch.source ?? this.resolveSessionSourceForPeer(event.dispatch.peer),
            dispatchLabel,
          );
        }
        if (event.dispatch.from_device === this.deviceId) {
          this.maybeFollowOutgoingChat(event.dispatch.peer, false);
        }
        break;
      }

      case 'dispatch_delivered': {
        if (event.ids.length === 0) break;
        const idSet = new Set(event.ids);
        const now = new Date().toISOString();
        this.dispatches = this.dispatches.map((d) =>
          idSet.has(d.id)
            ? { ...d, delivered: true, delivered_at: d.delivered_at ?? now }
            : d,
        );
        break;
      }

      case 'speaker_changed': {
        this.activeSpeakerDeviceId = event.active_speaker_device_id;
        this.devices = event.devices;
        if (!this.isActiveSpeaker) {
          this.clearPendingFollow();
        }
        break;
      }

      case 'dnd_changed': {
        this.updateLocalDnd(event.device_id, event.enabled);
        break;
      }

      case 'session_order_updated': {
        if (Array.isArray(event.session_order)) {
          const sanitized = sanitizeSessionOrder(event.session_order);
          this.sessionOrder = sanitized;
          saveSessionOrder(sanitized);
        }
        break;
      }

      case 'open_url': {
        this.handleOpenUrlEvent(event);
        break;
      }

      case 'window_action': {
        this.handleWindowActionEvent(event);
        break;
      }
    }
  }

  private handleWindowActionEvent(event: WindowActionEvent): void {
    if (!isTauri()) return;
    if (event.target_device !== this.deviceId) return;
    void this.runWindowAction(event);
  }

  private resolveWindowActionSenderLabel(fromPeer: string | null | undefined): string | null {
    const peer = fromPeer?.trim();
    if (!peer) return null;
    const overrideNick = this.sessionNicknames[peer]?.trim();
    if (overrideNick) return overrideNick;
    return this.resolveDisplayLabelForPeer(peer);
  }

  private async runWindowAction(event: WindowActionEvent): Promise<void> {
    let result: WindowActionResult;
    try {
      const from_label = this.resolveWindowActionSenderLabel(event.from_peer);
      const res = await executeWindowAction({ ...event, from_label });
      if (res.ok && res.screenshot_base64) {
        try {
          const mime = res.screenshot_mime || 'image/png';
          const filename = res.screenshot_filename || 'screenshot.png';
          const blob = base64ToBlob(res.screenshot_base64, mime);
          const uploaded = await uploadAttachment(this.baseUrl, blob, filename);
          result = {
            id: res.id,
            ok: true,
            message: res.message,
            attachment_id: uploaded.id,
          };
        } catch (uploadErr) {
          result = {
            id: res.id,
            ok: false,
            message: `Screenshot upload failed: ${
              uploadErr instanceof Error ? uploadErr.message : String(uploadErr)
            }`,
          };
        }
      } else {
        result = {
          id: res.id,
          ok: res.ok,
          message: res.message,
          ...(res.windows !== undefined ? { windows: res.windows } : {}),
          ...(res.monitors !== undefined ? { monitors: res.monitors } : {}),
          ...(res.attachment_id !== undefined && res.attachment_id !== null
            ? { attachment_id: res.attachment_id }
            : {}),
        };
      }
    } catch (err) {
      result = {
        id: event.id,
        ok: false,
        message: err instanceof Error ? err.message : String(err),
      };
    }
    try {
      await postWindowActionResult(this.baseUrl, result);
    } catch {
      // Ignore transient network errors posting window action results
    }
  }

  private handleOpenUrlEvent(ev: OpenUrlEvent): void {
    if (this.nativeAndroidRuntime) return;
    if (ev.target_device !== this.deviceId) return;
    const cleanUrl = ev.url.trim();
    if (!isSafeExternalUrl(cleanUrl)) return;

    let hostname: string;
    try {
      const parsed = new URL(cleanUrl);
      if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return;
      hostname = parsed.hostname;
    } catch {
      return;
    }

    const now = Date.now();
    for (const [seenUrl, ts] of this.recentOpenUrls) {
      if (now - ts >= 5000) {
        this.recentOpenUrls.delete(seenUrl);
      }
    }
    const prev = this.recentOpenUrls.get(cleanUrl);
    if (prev !== undefined && now - prev < 5000) {
      return;
    }
    this.recentOpenUrls.set(cleanUrl, now);

    const normalized: OpenUrlEvent = { ...ev, url: cleanUrl };

    if (!this.settings.allowRemoteOpen) {
      this.pendingOpenUrl = normalized;
      return;
    }

    if (this.desktopRuntime) {
      void openExternalUrl(cleanUrl).then((ok) => {
        if (this.disposed) return;
        if (ok) {
          this.showToast(`Opened ${hostname} in browser`, 'ok');
        } else {
          this.pendingOpenUrl = normalized;
        }
      });
      return;
    }

    if (typeof window !== 'undefined') {
      const win = window.open(cleanUrl, '_blank', 'noopener,noreferrer');
      if (win) {
        this.showToast(`Opened ${hostname} in browser`, 'ok');
      } else {
        this.pendingOpenUrl = normalized;
      }
    }
  }

  openPendingUrl(): void {
    const item = this.pendingOpenUrl;
    if (!item) return;
    this.pendingOpenUrl = null;
    const cleanUrl = item.url.trim();
    if (!isSafeExternalUrl(cleanUrl)) return;
    let hostname = cleanUrl;
    try {
      hostname = new URL(cleanUrl).hostname;
    } catch {
      // keep fallback
    }
    void openExternalUrl(cleanUrl).then((ok) => {
      if (this.disposed) return;
      if (ok) {
        this.showToast(`Opened ${hostname} in browser`, 'ok');
      }
    });
  }

  dismissPendingUrl(): void {
    this.pendingOpenUrl = null;
  }

  private upsertDispatch(dispatch: SentDispatchItem): void {
    const idx = this.dispatches.findIndex((d) => d.id === dispatch.id);
    if (idx >= 0) {
      const existing = this.dispatches[idx];
      const copy = [...this.dispatches];
      copy[idx] = {
        ...existing,
        ...dispatch,
        delivered: existing.delivered || dispatch.delivered,
        delivered_at: dispatch.delivered_at ?? existing.delivered_at ?? null,
        attachments: dispatch.attachments?.length ? dispatch.attachments : existing.attachments,
      };
      this.dispatches = this.sortDispatches(copy);
    } else {
      this.dispatches = this.sortDispatches([dispatch, ...this.dispatches]);
    }
  }

  private sortDispatches(list: SentDispatchItem[]): SentDispatchItem[] {
    return [...list]
      .sort((a, b) => compareCreatedDesc(a.created_at, b.created_at))
      .slice(0, 30);
  }

  private upsertMessage(msg: VoiceMessage): void {
    const idx = this.messages.findIndex((m) => m.id === msg.id);
    if (idx >= 0) {
      const copy = [...this.messages];
      copy[idx] = msg;
      this.messages = this.sortMessages(copy);
    } else {
      this.messages = this.sortMessages([msg, ...this.messages]);
    }
  }

  private markDismissed(id: string): void {
    this.messages = this.sortMessages(
      this.messages.map((m) => (m.id === id ? { ...m, status: 'dismissed' } : m)),
    );
  }

  private sortMessages(list: VoiceMessage[]): VoiceMessage[] {
    return [...list].sort((a, b) => compareCreatedDesc(a.created_at, b.created_at));
  }

  private advanceSelectionAfterResolve(resolvedId: string): void {
    if (this.selectedMessageId !== resolvedId) return;
    const threadPeer = this.activeThreadPeer;
    // Prefer another blocking `ask` question; otherwise advance only to a waiting message
    // strictly newer than the resolved card (e.g. one that arrived mid-recording) so we
    // never jump backwards to old notifications.
    const nextAsk = threadPeer
      ? this.waitingAskMessages.find((m) => m.agent_peer === threadPeer)
      : this.waitingAskMessages[0];
    if (nextAsk) {
      this.selectedMessageId = nextAsk.id;
      return;
    }
    const resolved = this.getMessageById(resolvedId);
    const resolvedTs = resolved ? Date.parse(resolved.created_at) : Number.NaN;
    if (!Number.isNaN(resolvedTs)) {
      const newerWaiting = this.waitingMessages.find((m) => {
        if (threadPeer && m.agent_peer !== threadPeer) return false;
        const ts = Date.parse(m.created_at);
        return !Number.isNaN(ts) && ts > resolvedTs;
      });
      if (newerWaiting) {
        this.selectedMessageId = newerWaiting.id;
      }
    }
  }

  private autoAcknowledgeOlderNotifications(newestId: string): void {
    const lockedIds = this.getLockedReplyMessageIds();
    const pendingAudioIds = this.externalAudioPlaybackProvider?.();
    const staleNotifies = this.messages.filter(
      (m) =>
        m.id !== newestId &&
        m.status === 'waiting' &&
        m.mode === 'notify' &&
        !lockedIds.has(m.id) &&
        !(pendingAudioIds && pendingAudioIds.has(m.id)),
    );
    for (const msg of staleNotifies) {
      this.markDismissed(msg.id);
      void dismissMessage(this.baseUrl, msg.id).catch(() => {});
    }
    if (staleNotifies.length > 0) {
      this.recomputeUnread();
    }
  }

  acknowledgeFinishedNotificationIfSuperseded(finishedId: string): void {
    if (this.pendingFollowMessageId === finishedId) {
      this.clearPendingFollow();
    }
    if (!this.isActiveSpeaker || this.nativeAndroidRuntime) return;
    const finished = this.messages.find((m) => m.id === finishedId);
    if (!finished || finished.status !== 'waiting' || finished.mode !== 'notify') return;
    if (this.getLockedReplyMessageIds().has(finishedId)) return;

    const finishedTs = Date.parse(finished.created_at);
    const hasNewerWaiting = this.messages.some((m) => {
      if (m.id === finishedId || m.status !== 'waiting') return false;
      if (Number.isNaN(finishedTs)) return true;
      const ts = Date.parse(m.created_at);
      return Number.isNaN(ts) || ts >= finishedTs;
    });
    if (!hasNewerWaiting) return;

    this.markDismissed(finishedId);
    this.recomputeUnread();
    void dismissMessage(this.baseUrl, finishedId).catch(() => {});
  }

  private updateLocalDnd(deviceId: string, enabled: boolean): void {
    if (deviceId === this.deviceId && enabled) {
      this.clearPendingFollow();
    }
    const exists = this.devices.some((d) => d.device_id === deviceId);
    if (exists) {
      this.devices = this.devices.map((d) =>
        d.device_id === deviceId ? { ...d, dnd_enabled: enabled } : d,
      );
    } else if (deviceId === this.deviceId) {
      this.devices = [
        ...this.devices,
        {
          device_id: this.deviceId,
          label: this.deviceLabel,
          platform: this.platform,
          is_active_speaker: this.isActiveSpeaker,
          dnd_enabled: enabled,
          last_seen_at: new Date().toISOString(),
          online: this.connectionState === 'connected',
        },
      ];
    }
  }

  private recomputeUnread(): void {
    this.setUnreadCount(this.waitingMessages.length);
  }

  private setUnreadCount(count: number): void {
    this.unreadCount = count;
    if (this.desktopRuntime) {
      void syncTauriUnreadCount(count);
    }
    if (typeof document !== 'undefined') {
      document.title = count > 0 ? `(${count}) VoxLoop` : 'VoxLoop';
    }
  }
}
