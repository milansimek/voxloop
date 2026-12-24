import {
  DEFAULT_HANDS_FREE_SENSITIVITY,
  normalizeHandsFreeSensitivity,
  type HandsFreeSensitivity,
} from './types';

export type AndroidPermissionKind =
  | 'mic'
  | 'notifications'
  | 'battery'
  | 'overlay'
  | 'screenCapture';

export interface AndroidPermissionsState {
  mic: boolean;
  notifications: boolean;
  battery: boolean;
  overlay: boolean;
  screenCapture?: boolean;
}

export interface AndroidNativeSettings {
  autoPlayAudio: boolean;
  pauseDuringMediaPlayback: boolean;
  floatingBubbleEnabled: boolean;
  floatingBubbleOpacity: number;
  bubbleReplyPopoverEnabled: boolean;
  allowRemoteOpen: boolean;
  backgroundServiceEnabled: boolean;
  silenceTimeoutMs: number;
  vadSensitivity: HandsFreeSensitivity;
  permissions: AndroidPermissionsState;
}

export type AndroidNativeSettingKey =
  | 'autoPlayAudio'
  | 'pauseDuringMediaPlayback'
  | 'floatingBubbleEnabled'
  | 'floatingBubbleOpacity'
  | 'bubbleReplyPopoverEnabled'
  | 'allowRemoteOpen'
  | 'backgroundServiceEnabled'
  | 'silenceTimeoutMs'
  | 'vadSensitivity';

export interface NativeAndroidLiveState {
  isAlwaysListening: boolean;
  vadPhase: string;
  transcribing: boolean;
  manualRecording: boolean;
  isTtsPlaying: boolean;
  playingMessageId: string | null;
  playingAgentLabel: string | null;
  liveTargetPeer?: string | null;
  liveTargetLabel?: string | null;
  liveTargetLocked?: boolean;
  pinnedPeer?: string | null;
  pinnedLabel?: string | null;
  pinnedSource?: string | null;
}

export type AndroidBargeInMode = 'headphones' | 'always' | 'off';

export function normalizeAndroidBargeInMode(raw: unknown): AndroidBargeInMode | null {
  if (typeof raw !== 'string') return null;
  const norm = raw.trim().toLowerCase();
  if (norm === 'headphones' || norm === 'always' || norm === 'off') {
    return norm;
  }
  return null;
}

export interface VoxLoopAndroidBridgeApi {
  getDeviceId?: () => string;
  getToken?: () => string;
  getVersion?: () => string;
  isAlwaysListening?: () => boolean;
  openExternalUrl?: (url: string) => void;
  getNativeSettings?: () => string;
  updateNativeSetting?: (key: string, value: string) => boolean;
  requestNativePermission?: (kind: AndroidPermissionKind) => void;
  openNativeSettings?: () => void;
  setWebMicActive?: (active: boolean) => void;
  getKeepScreenOn?: () => boolean;
  setKeepScreenOn?: (enabled: boolean) => void;
  getPlaybackRate?: () => number;
  setPlaybackRate?: (rate: number) => void;
  getBargeInMode?: () => string;
  setBargeInMode?: (mode: string) => void;
  stopSpeaking?: () => boolean;
  cancelHandsFreeUtterance?: () => boolean;
  getNativeState?: () => string;
  isLiveTargetPreviewEnabled?: () => boolean;
  setLiveTargetPreviewEnabled?: (enabled: boolean) => void;
  selectLiveTargetOverride?: (peer: string) => boolean;
  setPinnedTarget?: (peer: string, label: string, source: string) => boolean;
  clearPinnedTarget?: () => boolean;
}

declare global {
  interface Window {
    VoxLoopAndroid?: VoxLoopAndroidBridgeApi;
  }
}

export function getAndroidBridge(): VoxLoopAndroidBridgeApi | null {
  if (typeof window === 'undefined') return null;
  const bridge = window.VoxLoopAndroid;
  if (!bridge || typeof bridge !== 'object') return null;
  return bridge;
}

export function hasFullAndroidSettingsBridge(): boolean {
  const bridge = getAndroidBridge();
  return Boolean(
    bridge &&
      typeof bridge.getNativeSettings === 'function' &&
      typeof bridge.updateNativeSetting === 'function',
  );
}

export function canOpenNativeAndroidSettings(): boolean {
  const bridge = getAndroidBridge();
  return Boolean(bridge && typeof bridge.openNativeSettings === 'function');
}

function asBool(value: unknown, fallback: boolean): boolean {
  if (typeof value === 'boolean') return value;
  if (typeof value === 'string') {
    const norm = value.trim().toLowerCase();
    if (norm === 'true' || norm === '1') return true;
    if (norm === 'false' || norm === '0') return false;
  }
  return fallback;
}

function asNumber(value: unknown, fallback: number): number {
  const parsed = typeof value === 'number' ? value : Number(value);
  return Number.isFinite(parsed) ? parsed : fallback;
}

export function readAndroidNativeSettings(): AndroidNativeSettings | null {
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.getNativeSettings !== 'function') return null;

  try {
    const raw = bridge.getNativeSettings();
    if (!raw || typeof raw !== 'string') return null;
    const parsed = JSON.parse(raw) as Partial<Omit<AndroidNativeSettings, 'permissions'>> & {
      permissions?: Partial<AndroidPermissionsState>;
    };
    const perms: Partial<AndroidPermissionsState> = parsed.permissions ?? {};
    return {
      autoPlayAudio: asBool(parsed.autoPlayAudio, true),
      pauseDuringMediaPlayback: asBool(parsed.pauseDuringMediaPlayback, true),
      floatingBubbleEnabled: asBool(parsed.floatingBubbleEnabled, false),
      floatingBubbleOpacity: Math.min(100, Math.max(20, Math.round(asNumber(parsed.floatingBubbleOpacity, 85)))),
      bubbleReplyPopoverEnabled: asBool(parsed.bubbleReplyPopoverEnabled, true),
      allowRemoteOpen: asBool(parsed.allowRemoteOpen, true),
      backgroundServiceEnabled: asBool(parsed.backgroundServiceEnabled, true),
      silenceTimeoutMs: asNumber(parsed.silenceTimeoutMs, 3000),
      vadSensitivity:
        normalizeHandsFreeSensitivity(parsed.vadSensitivity) ?? DEFAULT_HANDS_FREE_SENSITIVITY,
      permissions: {
        mic: asBool(perms.mic, false),
        notifications: asBool(perms.notifications, false),
        battery: asBool(perms.battery, false),
        overlay: asBool(perms.overlay, false),
        screenCapture: asBool(perms.screenCapture, false),
      },
    };
  } catch {
    return null;
  }
}

export function writeAndroidNativeSetting(
  key: AndroidNativeSettingKey,
  value: boolean | number | string,
): boolean {
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.updateNativeSetting !== 'function') return false;
  try {
    return Boolean(bridge.updateNativeSetting(key, String(value)));
  } catch {
    return false;
  }
}

export function requestAndroidPermission(kind: AndroidPermissionKind): boolean {
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.requestNativePermission !== 'function') return false;
  try {
    bridge.requestNativePermission(kind);
    return true;
  } catch {
    return false;
  }
}

export function openAndroidNativeSettings(): boolean {
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.openNativeSettings !== 'function') return false;
  try {
    bridge.openNativeSettings();
    return true;
  } catch {
    return false;
  }
}

export function parseAndroidNativeStateDetail(raw: unknown): NativeAndroidLiveState | null {
  let obj: unknown = raw;
  if (typeof raw === 'string') {
    const trimmed = raw.trim();
    if (!trimmed) return null;
    try {
      obj = JSON.parse(trimmed);
    } catch {
      return null;
    }
  }
  if (!obj || typeof obj !== 'object') return null;
  const parsed = obj as Partial<Record<keyof NativeAndroidLiveState, unknown>>;
  const vadPhase =
    typeof parsed.vadPhase === 'string' && parsed.vadPhase.trim()
      ? parsed.vadPhase.trim()
      : 'IDLE';
  const playingMessageId =
    typeof parsed.playingMessageId === 'string' && parsed.playingMessageId.trim()
      ? parsed.playingMessageId.trim()
      : null;
  const playingAgentLabel =
    typeof parsed.playingAgentLabel === 'string' && parsed.playingAgentLabel.trim()
      ? parsed.playingAgentLabel.trim()
      : null;
  const liveTargetPeer =
    typeof parsed.liveTargetPeer === 'string' && parsed.liveTargetPeer.trim()
      ? parsed.liveTargetPeer.trim()
      : null;
  const liveTargetLabel =
    typeof parsed.liveTargetLabel === 'string' && parsed.liveTargetLabel.trim()
      ? parsed.liveTargetLabel.trim()
      : null;
  const liveTargetLocked = asBool(parsed.liveTargetLocked, false);
  const pinnedPeer =
    typeof parsed.pinnedPeer === 'string' && parsed.pinnedPeer.trim()
      ? parsed.pinnedPeer.trim()
      : null;
  const pinnedLabel =
    typeof parsed.pinnedLabel === 'string' && parsed.pinnedLabel.trim()
      ? parsed.pinnedLabel.trim()
      : null;
  const pinnedSource =
    typeof parsed.pinnedSource === 'string' && parsed.pinnedSource.trim()
      ? parsed.pinnedSource.trim()
      : null;
  return {
    isAlwaysListening: asBool(parsed.isAlwaysListening, false),
    vadPhase,
    transcribing: asBool(parsed.transcribing, false),
    manualRecording: asBool(parsed.manualRecording, false),
    isTtsPlaying: asBool(parsed.isTtsPlaying, false),
    playingMessageId,
    playingAgentLabel,
    liveTargetPeer,
    liveTargetLabel,
    liveTargetLocked,
    pinnedPeer,
    pinnedLabel,
    pinnedSource,
  };
}

export function readAndroidNativeLiveTargetPreview(): boolean | null {
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.isLiveTargetPreviewEnabled !== 'function') return null;
  try {
    return Boolean(bridge.isLiveTargetPreviewEnabled());
  } catch {
    return null;
  }
}

export function writeAndroidNativeLiveTargetPreview(enabled: boolean): boolean {
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.setLiveTargetPreviewEnabled !== 'function') return false;
  try {
    bridge.setLiveTargetPreviewEnabled(enabled);
    return true;
  } catch {
    return false;
  }
}

export function selectAndroidNativeLiveTargetOverride(peer: string): boolean {
  const cleanPeer = peer.trim();
  if (!cleanPeer) return false;
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.selectLiveTargetOverride !== 'function') return false;
  try {
    return Boolean(bridge.selectLiveTargetOverride(cleanPeer));
  } catch {
    return false;
  }
}

export function readAndroidNativeState(): NativeAndroidLiveState | null {
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.getNativeState !== 'function') return null;
  try {
    const raw = bridge.getNativeState();
    return parseAndroidNativeStateDetail(raw);
  } catch {
    return null;
  }
}

export function stopAndroidNativePlayback(): boolean {
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.stopSpeaking !== 'function') return false;
  try {
    return Boolean(bridge.stopSpeaking());
  } catch {
    return false;
  }
}

export function cancelAndroidNativeVadUtterance(): boolean {
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.cancelHandsFreeUtterance !== 'function') return false;
  try {
    return Boolean(bridge.cancelHandsFreeUtterance());
  } catch {
    return false;
  }
}

export function setAndroidNativePinnedTarget(
  peer: string,
  label: string,
  source: string,
): boolean {
  const cleanPeer = peer.trim();
  if (!cleanPeer) return false;
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.setPinnedTarget !== 'function') return false;
  try {
    return Boolean(
      bridge.setPinnedTarget(cleanPeer, label.trim() || cleanPeer, source.trim() || 'voxloop'),
    );
  } catch {
    return false;
  }
}

export function clearAndroidNativePinnedTarget(): boolean {
  const bridge = getAndroidBridge();
  if (!bridge || typeof bridge.clearPinnedTarget !== 'function') return false;
  try {
    return Boolean(bridge.clearPinnedTarget());
  } catch {
    return false;
  }
}
