export const API_PREFIX = '/api/v1/voice';
export const DEFAULT_PREVIEW_SECS = 5 as const;
export const PLAYBACK_RATES = [1, 1.15, 1.3, 1.5] as const;
export type PlaybackRate = (typeof PLAYBACK_RATES)[number];
export const DEFAULT_PLAYBACK_RATE: PlaybackRate = 1;
export const DEFAULT_VOLUME = 1.0;
export const VOICE_SPEED_STEPS = [0.85, 0.95, 1.0, 1.1, 1.2, 1.3] as const;
export type VoiceSpeedStep = (typeof VOICE_SPEED_STEPS)[number];
export const MIN_TTS_SPEED = 0.75;
export const MAX_TTS_SPEED = 1.5;
export const SESSION_SPEED_STEP = 0.05;
export const SESSION_SPEED_PRESETS = [0.85, 0.95, 1.0, 1.1, 1.2, 1.35] as const;
export const BLUETOOTH_WAKE_OPTIONS = [0, 250, 500, 1000] as const;
export type BluetoothWakeMs = (typeof BLUETOOTH_WAKE_OPTIONS)[number];
export const DEFAULT_BLUETOOTH_WAKE_MS: BluetoothWakeMs = 500;
export const PAUSE_PRESETS = ['off', 'brisk', 'balanced', 'studio'] as const;
export type PausePreset = (typeof PAUSE_PRESETS)[number];
export const DEFAULT_PAUSE_PRESET: PausePreset = 'studio';
export const VOICE_PROVIDER_PREFERENCES = ['all', 'google_chirp', 'local'] as const;
export type VoiceProviderPreference = (typeof VOICE_PROVIDER_PREFERENCES)[number];
export const DEFAULT_VOICE_PROVIDER_PREFERENCE: VoiceProviderPreference = 'all';
export const HANDS_FREE_SILENCE_OPTIONS = [2000, 2500, 3000, 4000, 5000] as const;
export type HandsFreeSilenceMs = (typeof HANDS_FREE_SILENCE_OPTIONS)[number];
export const DEFAULT_HANDS_FREE_SILENCE_MS: HandsFreeSilenceMs = 3000;
export const STICKY_TARGET_TTL_MS = 300_000;
export const FRESH_NOTIFY_WINDOW_MS = 60_000;
export const HANDS_FREE_SENSITIVITY_OPTIONS = ['very_low', 'low', 'medium', 'high'] as const;
export type HandsFreeSensitivity = (typeof HANDS_FREE_SENSITIVITY_OPTIONS)[number];
export const DEFAULT_HANDS_FREE_SENSITIVITY: HandsFreeSensitivity = 'medium';

export function normalizeHandsFreeSensitivity(raw: unknown): HandsFreeSensitivity | null {
  if (typeof raw !== 'string') return null;
  const norm = raw.trim().toLowerCase();
  if ((HANDS_FREE_SENSITIVITY_OPTIONS as readonly string[]).includes(norm)) {
    return norm as HandsFreeSensitivity;
  }
  return null;
}
export const DEFAULT_UI_ZOOM = 1.0;
export const MIN_UI_ZOOM = 0.8;
export const MAX_UI_ZOOM = 1.6;
export const UI_ZOOM_STEP = 0.1;
export const MAX_DICTIONARY_ENTRIES = 200;
export const MAX_DICTIONARY_FROM_CHARS = 80;
export const MAX_DICTIONARY_TO_CHARS = 120;
export const MAX_PENDING_ATTACHMENTS = 4;
export const MAX_ATTACHMENT_BYTES = 50 * 1024 * 1024;

export type ScreenshotMode = 'active_window' | 'current_monitor' | 'region' | 'clipboard';

export interface AttachmentRef {
  id: string;
  url: string;
  mime: string;
  filename?: string;
  width?: number;
  height?: number;
  bytes: number;
  local_path?: string;
}

export type AttachmentVisualKind =
  | 'image'
  | 'video'
  | 'audio'
  | 'pdf'
  | 'code'
  | 'archive'
  | 'package'
  | 'file';

export function isImageAttachment(att: Pick<AttachmentRef, 'mime'>): boolean {
  const mime = (att.mime || '').trim().toLowerCase();
  return mime.startsWith('image/') && mime !== 'image/svg+xml';
}

export function formatAttachmentBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function attachmentDisplayName(att: AttachmentRef): string {
  const name = att.filename?.trim();
  return name || att.id;
}

export function attachmentExtension(att: Pick<AttachmentRef, 'filename' | 'mime'>): string {
  const name = att.filename?.trim() ?? '';
  const dotIdx = name.lastIndexOf('.');
  if (dotIdx > 0 && dotIdx < name.length - 1) {
    const ext = name.slice(dotIdx + 1).toLowerCase();
    if (/^[a-z0-9]{1,8}$/.test(ext)) {
      return ext;
    }
  }
  const mime = (att.mime || '').trim().toLowerCase();
  if (mime === 'application/pdf') return 'pdf';
  if (mime === 'application/vnd.android.package-archive') return 'apk';
  if (mime === 'application/zip' || mime === 'application/x-zip-compressed') return 'zip';
  if (mime === 'application/gzip' || mime === 'application/x-gzip') return 'gz';
  if (mime === 'application/x-tar') return 'tar';
  if (mime === 'application/json') return 'json';
  if (mime === 'text/markdown') return 'md';
  if (mime === 'text/html') return 'html';
  if (mime === 'text/plain') return 'txt';
  if (mime === 'image/svg+xml') return 'svg';
  const slashIdx = mime.indexOf('/');
  if (slashIdx > 0) {
    const sub = mime
      .slice(slashIdx + 1)
      .split('+')[0]
      .replace(/^x-/, '');
    if (/^[a-z0-9]{1,8}$/.test(sub) && sub !== 'octet' && sub !== 'plain') {
      return sub;
    }
  }
  return '';
}

export function attachmentTypeBadge(att: Pick<AttachmentRef, 'filename' | 'mime'>): string {
  const ext = attachmentExtension(att);
  if (ext) return ext.toUpperCase();
  const mime = (att.mime || '').trim().toLowerCase();
  if (mime.startsWith('video/')) return 'VIDEO';
  if (mime.startsWith('audio/')) return 'AUDIO';
  if (mime.startsWith('text/')) return 'TEXT';
  return 'FILE';
}

export function attachmentVisualKind(
  att: Pick<AttachmentRef, 'filename' | 'mime'>,
): AttachmentVisualKind {
  if (isImageAttachment(att)) return 'image';
  const mime = (att.mime || '').trim().toLowerCase();
  const ext = attachmentExtension(att);

  if (mime.startsWith('video/') || ['mp4', 'webm', 'mov', 'mkv', 'avi', 'm4v'].includes(ext)) {
    return 'video';
  }
  if (
    mime.startsWith('audio/') ||
    ['mp3', 'wav', 'ogg', 'm4a', 'flac', 'aac', 'opus'].includes(ext)
  ) {
    return 'audio';
  }
  if (mime === 'application/pdf' || ext === 'pdf') {
    return 'pdf';
  }
  if (
    mime === 'application/vnd.android.package-archive' ||
    ['apk', 'aab', 'ipa', 'dmg', 'pkg', 'exe', 'msi', 'deb', 'rpm', 'appimage'].includes(ext)
  ) {
    return 'package';
  }
  if (
    mime.includes('zip') ||
    mime.includes('tar') ||
    mime.includes('gzip') ||
    mime.includes('compressed') ||
    ['zip', 'tar', 'gz', 'tgz', 'bz2', 'xz', '7z', 'rar'].includes(ext)
  ) {
    return 'archive';
  }
  if (
    mime === 'image/svg+xml' ||
    mime === 'text/html' ||
    mime === 'text/markdown' ||
    mime === 'application/json' ||
    mime === 'application/xml' ||
    mime === 'text/xml' ||
    mime.includes('javascript') ||
    mime.includes('typescript') ||
    [
      'html',
      'htm',
      'md',
      'mdx',
      'svg',
      'json',
      'yaml',
      'yml',
      'toml',
      'xml',
      'js',
      'jsx',
      'ts',
      'tsx',
      'svelte',
      'vue',
      'css',
      'scss',
      'rs',
      'py',
      'go',
      'java',
      'kt',
      'swift',
      'c',
      'cpp',
      'h',
      'sh',
      'sql',
    ].includes(ext)
  ) {
    return 'code';
  }
  return 'file';
}

export type MessageMode = 'ask' | 'notify';
export type MessageStatus = 'waiting' | 'replied' | 'dismissed' | 'expired';
export type ReplyVia = 'voice' | 'choice' | 'text';
export type HarnessKind = 'agy' | 'claude' | 'opencode' | 'hermes' | 'other';
export type SessionSource = 'voxloop' | 'agent-bus';
export type ComposerMode = 'reply' | 'dispatch';

export interface StickyTarget {
  peer: string;
  source: SessionSource;
  label: string;
  setAt: number;
  expiresAt: number;
}

export interface LockedReplyMessageSnapshot {
  id: string;
  mode: MessageMode;
  agent_peer: string;
  label: string;
  source: SessionSource;
  created_at: string;
}

export interface VoiceCaptureSnapshot {
  composerMode: ComposerMode;
  replyMessage: LockedReplyMessageSnapshot | null;
  hardPinnedSession: RoutableSession | null;
  pinnedDispatchTarget: RoutableSession | null;
  pinnedDispatchTargetIsAuto?: boolean;
  pinnedDispatchTargetSetAt?: number | null;
  stickyTarget: StickyTarget | null;
  stickySession: RoutableSession | null;
  capturedAt: number;
  liveTargetOverrideSession?: RoutableSession | null;
}

/**
 * Returns true when `pinned` is only an automatic Chat-thread pin (not an explicit user pill pin
 * or hard pin) and a fresher 5m `sticky` target is active for a different peer.
 */
export function isAutoPinSupersededBySticky(
  pinned: RoutableSession | null | undefined,
  pinnedIsAuto: boolean | undefined,
  pinnedSetAt: number | null | undefined,
  sticky: StickyTarget | null | undefined,
): boolean {
  if (!pinned || !pinnedIsAuto || !sticky) return false;
  if (sticky.peer === pinned.peer) return false;
  if (typeof pinnedSetAt === 'number' && Number.isFinite(pinnedSetAt)) {
    return sticky.setAt >= pinnedSetAt;
  }
  return true;
}

/**
 * Returns true iff `msg` is a `notify` message whose `created_at` timestamp is within
 * `FRESH_NOTIFY_WINDOW_MS` (60s) of `nowMs`. Stale notifications (>60s) should not
 * automatically hijack unaddressed Hands-Free follow-up speech.
 */
export function isNotifyFreshForAutoReply(
  msg: { mode?: string; created_at?: string } | null | undefined,
  nowMs: number,
): boolean {
  if (!msg || msg.mode !== 'notify' || !msg.created_at) return false;
  const createdMs = Date.parse(msg.created_at);
  if (Number.isNaN(createdMs)) return false;
  return nowMs - createdMs <= FRESH_NOTIFY_WINDOW_MS;
}

/**
 * A 5m sticky conversation lock overrides a `notify` card from another peer unless
 * that `notify` is BOTH strictly newer than `sticky.setAt` AND fresh (<=60s old).
 * Same-peer `notify` cards are never overridden so replying marks them cleanly.
 */
export function shouldStickyOverrideNotify(
  sticky: StickyTarget | null | undefined,
  notify: { mode: MessageMode; agent_peer: string; created_at: string } | null | undefined,
  nowMs: number,
): boolean {
  if (!sticky || !notify || notify.mode !== 'notify') return false;
  if (sticky.peer === notify.agent_peer) return false;
  const notifyCreatedMs = Date.parse(notify.created_at);
  if (Number.isNaN(notifyCreatedMs)) return true;
  const isNewerAndFresh =
    notifyCreatedMs > sticky.setAt && nowMs - notifyCreatedMs <= FRESH_NOTIFY_WINDOW_MS;
  return !isNewerAndFresh;
}

export interface MessageLink {
  label: string;
  url: string;
}

export interface OpenUrlEvent {
  id: string;
  url: string;
  label?: string | null;
  from_peer?: string | null;
  target_device: string;
  created_at: string;
}

export interface OpenUrlRequest {
  url: string;
  device: string;
  label?: string;
}

export interface OpenUrlResponse {
  ok: boolean;
  id: string;
  url: string;
  target_device: string;
  delivered_sse: boolean;
  push_sent: number;
}

export type WindowActionKind =
  | 'minimize_all'
  | 'restore_all'
  | 'focus'
  | 'minimize'
  | 'maximize'
  | 'close'
  | 'list'
  | 'list_monitors'
  | 'launch'
  | 'screenshot';

export interface WindowActionEvent {
  type: 'window_action';
  id: string;
  action: WindowActionKind;
  target_device: string;
  query?: string | null;
  from_peer?: string | null;
  created_at: string;
}

export interface DesktopWindowInfo {
  id: string;
  title: string;
  app: string;
  active: boolean;
  minimized: boolean;
  maximized: boolean;
}

export interface DesktopMonitorInfo {
  name: string;
  model?: string;
  x: number;
  y: number;
  width: number;
  height: number;
  scale?: number;
  portrait?: boolean;
  active?: boolean;
}

export interface WindowActionResult {
  id: string;
  ok: boolean;
  message: string;
  windows?: DesktopWindowInfo[];
  monitors?: DesktopMonitorInfo[];
  attachment_id?: string | null;
  screenshot_base64?: string | null;
  screenshot_mime?: string | null;
  screenshot_filename?: string | null;
}

export const TV_DISPLAY_MODES = ['standard', 'tv_range', 'soft', 'vivid', 'custom'] as const;
export type TvDisplayMode = (typeof TV_DISPLAY_MODES)[number];

export interface TvPictureSettings {
  contrast: number;
  brightness: number;
  saturation: number;
  warmth: number;
  black_level: number;
  white_level: number;
}

export type BrowserActionKind =
  | 'scroll_down'
  | 'scroll_up'
  | 'scroll_top'
  | 'scroll_bottom'
  | 'scroll_by'
  | 'pointer_move'
  | 'pointer_click'
  | 'zoom_in'
  | 'zoom_out'
  | 'zoom_reset'
  | 'zoom_set'
  | 'back'
  | 'forward'
  | 'reload'
  | 'click'
  | 'input_text'
  | 'home'
  | 'display_mode';

export interface BrowserActionRequest {
  action: BrowserActionKind;
  device: string;
  amount?: number;
  dx?: number;
  dy?: number;
  zoom_percent?: number;
  selector?: string;
  text?: string;
  submit?: boolean;
  picture?: TvPictureSettings;
}

export interface BrowserActionResponse {
  ok?: boolean;
  id?: string;
  action?: string;
  target_device?: string;
  delivered_sse?: boolean;
}

export interface VoiceMessage {
  id: string;
  mode: MessageMode;
  status: MessageStatus;
  agent_peer: string;
  harness: HarnessKind;
  host: string;
  project: string;
  session_title?: string;
  sender_nickname?: string | null;
  spoken_text: string;
  lang: string;
  voice_id: string;
  choices: string[];
  links?: MessageLink[];
  attachments?: AttachmentRef[];
  audio_hash?: string;
  audio_url?: string | null;
  duration_ms?: number | null;
  intro_audio_url?: string | null;
  intro_duration_ms?: number | null;
  reply_text?: string;
  reply_via?: ReplyVia;
  reply_attachments?: AttachmentRef[];
  created_at: string;
  replied_at?: string;
}

export interface ReplyRequest {
  text: string;
  via: ReplyVia;
  device_id?: string;
  attachment_ids?: string[];
}

export interface ReplyResponse {
  message: VoiceMessage;
}

export interface MarkAllReadResponse {
  dismissed_count: number;
  unread_count: number;
}

export interface TranscribeResponse {
  text: string;
  raw_text?: string;
  language?: string;
  duration_ms: number;
  inference_ms: number;
  speaker_verified?: boolean;
  speaker_score?: number;
  speaker_rejected?: boolean;
}

export interface DictionaryEntry {
  from: string;
  to: string;
  enabled: boolean;
}

export interface DictionaryConfig {
  enabled: boolean;
  use_builtin_dev_terms: boolean;
  entries: DictionaryEntry[];
}

export interface DictionaryResponse {
  config: DictionaryConfig;
  builtin_entries: DictionaryEntry[];
}

export interface UpdateDictionaryRequest {
  enabled?: boolean;
  use_builtin_dev_terms?: boolean;
  entries?: DictionaryEntry[];
}

export interface SpeakerProfileStatus {
  model_ready: boolean;
  enrolled: boolean;
  sample_count: number;
  enabled: boolean;
  threshold: number;
  apply_to_ptt: boolean;
  updated_at: string | null;
}

export interface UpdateSpeakerSettingsRequest {
  enabled?: boolean;
  threshold?: number;
  apply_to_ptt?: boolean;
}

export interface SpeakerEnrollResponse {
  status: SpeakerProfileStatus;
  sample_duration_ms: number;
}

export interface SpeakerVerifyResponse {
  verified: boolean;
  score: number;
  threshold: number;
  enrolled: boolean;
  duration_ms: number;
}

export interface RoutableSession {
  id: string;
  peer: string;
  harness: HarnessKind;
  host: string;
  project: string;
  title?: string;
  nickname?: string | null;
  source: SessionSource;
  listening: boolean;
  last_seen_at: string;
  last_voice_id?: string | null;
  last_interaction_at?: string | null;
}

export interface DispatchMatchRequest {
  transcript: string;
  active_notify_peer?: string | null;
  active_notify_age_secs?: number | null;
}

export interface DispatchCandidate {
  session: RoutableSession;
  score: number;
  reason: string;
}

export interface DispatchMatchResponse {
  matched: DispatchCandidate | null;
  candidates: DispatchCandidate[];
  address_phrase?: string | null;
  cleaned_body: string;
  explicit_address?: boolean;
  routed_by?: string | null;
}

export interface DispatchSendRequest {
  peer: string;
  source: SessionSource;
  text: string;
  device_id?: string;
  attachment_ids?: string[];
}

export interface DispatchSendResponse {
  id: string;
  peer: string;
  source: string;
  recipient_listening: boolean;
}

export interface SentDispatchItem {
  id: string;
  peer: string;
  source: SessionSource;
  project?: string | null;
  title?: string | null;
  text: string;
  from_device?: string | null;
  delivered: boolean;
  created_at: string;
  delivered_at?: string | null;
  attachments?: AttachmentRef[];
}

export interface DeviceInfo {
  device_id: string;
  label: string;
  platform: string;
  is_active_speaker: boolean;
  dnd_enabled: boolean;
  last_seen_at: string;
  online?: boolean;
  app_version?: string | null;
  version_code?: number | null;
}

export interface RegisterDeviceRequest {
  device_id: string;
  label: string;
  platform: string;
  app_version?: string | null;
  version_code?: number | null;
}

export interface ActiveSpeakerRequest {
  device_id: string;
  label?: string;
  platform?: string;
}

export interface DndRequest {
  device_id: string;
  enabled: boolean;
}

export interface PushSubscriptionRequest {
  device_id: string;
  endpoint: string;
  p256dh: string;
  auth_secret: string;
}

export interface SessionNicknameUpdate {
  peer: string;
  nickname?: string | null;
}

export interface DispatchConfigResponse {
  default_target?: string | null;
  friendly_names_enabled?: boolean;
  session_nicknames?: Record<string, string>;
  session_order?: string[];
}

export interface UpdateDispatchConfigRequest {
  default_target?: string | null;
  friendly_names_enabled?: boolean;
  session_nickname?: SessionNicknameUpdate;
  session_order?: string[];
}

export interface ServerConfigInfo {
  version: string;
  tts_provider: string;
  stt_engine: string;
  default_preview_secs: number;
  default_dispatch_target?: string | null;
  vapid_public_key?: string;
  voices: string[];
}

export interface TtsModelInfo {
  id: string;
  label: string;
  description: string;
}

export interface VoicePreset {
  id: string;
  label: string;
  description: string;
  accent: string;
  gender: string;
  tempo?: number;
}

export interface SessionVoiceUpdate {
  peer: string;
  voice_id?: string | null;
}

export interface SessionSpeedUpdate {
  peer: string;
  speed: number | null;
}

export interface VoicesCatalogResponse {
  voices: VoicePreset[];
  default_voice?: string | null;
  intro_voice?: string | null;
  voice_speeds?: Record<string, number>;
  session_voices?: Record<string, string>;
  session_speeds?: Record<string, number>;
  tts_provider: string;
  active_model?: string | null;
  models?: TtsModelInfo[];
  pause_preset?: PausePreset | null;
  preferred_voice_provider?: VoiceProviderPreference | null;
}

export interface VoicePreviewRequest {
  voice_id: string;
  text?: string;
  model_id?: string;
  speed?: number;
}

export interface VoicePreviewResponse {
  voice_id: string;
  audio_url: string;
  duration_ms: number;
  cached: boolean;
}

export interface UpdateVoiceConfigRequest {
  default_voice?: string;
  intro_voice?: string;
  voice_speed?: { voice_id: string; speed: number };
  session_voice?: SessionVoiceUpdate;
  session_speed?: SessionSpeedUpdate;
  model_id?: string;
  pause_preset?: PausePreset;
  preferred_voice_provider?: VoiceProviderPreference;
}

export type StreamEvent =
  | {
      type: 'queue_snapshot';
      messages: VoiceMessage[];
      dispatches?: SentDispatchItem[];
      devices: DeviceInfo[];
      active_speaker_device_id: string | null;
      unread_count: number;
    }
  | {
      type: 'message_created';
      message: VoiceMessage;
      unread_count: number;
    }
  | {
      type: 'message_audio_ready';
      id: string;
      audio_url?: string | null;
      duration_ms?: number | null;
      error?: string | null;
    }
  | {
      type: 'message_replied';
      message: VoiceMessage;
      unread_count: number;
    }
  | {
      type: 'message_dismissed';
      id: string;
      unread_count: number;
    }
  | {
      type: 'dispatch_sent';
      dispatch: SentDispatchItem;
    }
  | {
      type: 'dispatch_delivered';
      ids: string[];
      peer: string;
    }
  | {
      type: 'speaker_changed';
      active_speaker_device_id: string | null;
      devices: DeviceInfo[];
    }
  | {
      type: 'dnd_changed';
      device_id: string;
      enabled: boolean;
    }
  | {
      type: 'session_order_updated';
      session_order: string[];
    }
  | ({
      type: 'open_url';
    } & OpenUrlEvent)
  | WindowActionEvent;

export type ViewMode = 'inbox' | 'chat';
export const CHAT_SESSION_SORT_MODES = ['recent', 'custom'] as const;
export type ChatSessionSortMode = (typeof CHAT_SESSION_SORT_MODES)[number];

export type PreviewSecs = 0 | 2 | 5 | 10 | -1;
export type ThemeMode = 'system' | 'light' | 'dark';
export type PlatformKind = 'linux' | 'windows' | 'macos' | 'android' | 'web';
export type LinuxHotkeyBackend = 'evdev' | 'portal';
export type PttKey =
  | 'RightAlt'
  | 'RightCtrl'
  | 'RightShift'
  | 'Pause'
  | 'F13'
  | 'F8'
  | 'Ctrl+Shift+Space';
export type WindowMode = 'popover' | 'floating';
export type PopoverSize = 'small' | 'medium' | 'large';
export type RecordingIndicatorMode = 'full' | 'compact' | 'pill';

export interface DesktopConfig {
  recording_indicator?: RecordingIndicatorMode;
  ui_zoom?: number;
  remote_window_control?: boolean;
  [key: string]: unknown;
}

export type RecordingHudPhase =
  | 'idle'
  | 'speaking'
  | 'recording'
  | 'transcribing'
  | 'preview'
  | 'sending'
  | 'sent'
  | 'error';

export interface RecordingHudState {
  mode: 'compact' | 'pill';
  theme: ThemeMode;
  phase: RecordingHudPhase;
  micLevel: number;
  elapsedMs: number;
  transcript: string;
  targetLabel: string | null;
  countdownSec: number | null;
  countdownTotalSec: number;
  errorText: string | null;
  statusLabel?: string | null;
  playbackProgress?: number;
  agentMessageId?: string | null;
}

export type RecordingHudAction =
  | { type: 'stop' }
  | { type: 'stop-playback' }
  | { type: 'cancel' }
  | { type: 'send' }
  | { type: 'expand'; messageId?: string | null }
  | { type: 'dismiss-caption'; messageId?: string | null }
  | { type: 'edit'; text: string };

export interface MonitorInfo {
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  scale: number;
  is_primary: boolean;
}

export interface AppSettings {
  previewSecs: PreviewSecs;
  stripFillers: boolean;
  playbackRate: PlaybackRate;
  volume: number;
  bluetoothWakeMs: BluetoothWakeMs;
  theme: ThemeMode;
  serverUrl: string;
  linuxHotkeyBackend: LinuxHotkeyBackend;
  pttKey: PttKey;
  windowMode: WindowMode;
  recordingIndicator: RecordingIndicatorMode;
  speechCaptionBalloon: boolean;
  allowRemoteOpen: boolean;
  handsFreeSilenceMs: HandsFreeSilenceMs;
  handsFreeSensitivity: HandsFreeSensitivity;
  liveTargetPreview: boolean;
  chatFollowOutgoing: boolean;
  chatFollowIncoming: boolean;
}

export type ConnectionState = 'connecting' | 'connected' | 'reconnecting' | 'offline';
