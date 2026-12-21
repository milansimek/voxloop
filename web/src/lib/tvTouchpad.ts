import { TV_DISPLAY_MODES, type TvDisplayMode, type TvPictureSettings } from './types';

export const TOUCHPAD_POINTER_SENSITIVITY = 1.8;
export const TOUCHPAD_SCROLL_SENSITIVITY = 2.6;
export const SCROLL_RAIL_SENSITIVITY = 3.0;
export const SCROLL_STEP_AMOUNT = 0.9;
export const TAP_MAX_DURATION_MS = 240;
export const TAP_MAX_MOVEMENT_PX = 10;
export const COALESCE_INTERVAL_MS = 22;
export const PICTURE_DISPATCH_INTERVAL_MS = 55;
export const HIGH_FREQ_ACTION_TIMEOUT_MS = 1500;
export const MIN_DELTA_EPSILON = 0.0005;

export type TvPicturePresetId = Exclude<TvDisplayMode, 'custom'>;

export interface TvDisplayPreset {
  id: TvPicturePresetId;
  label: string;
  description: string;
  settings: TvPictureSettings;
}

export interface TvPictureState {
  mode: TvDisplayMode;
  settings: TvPictureSettings;
}

export const DEFAULT_TV_DISPLAY_MODE: TvDisplayMode = 'standard';

export const DEFAULT_TV_PICTURE_SETTINGS: Readonly<TvPictureSettings> = Object.freeze({
  contrast: 1.0,
  brightness: 0,
  saturation: 1.0,
  warmth: 0,
  black_level: 0,
  white_level: 255,
});

export const TV_DISPLAY_PRESETS: readonly TvDisplayPreset[] = [
  {
    id: 'standard',
    label: 'Standard',
    description: 'Default full-range output',
    settings: {
      contrast: 1.0,
      brightness: 0,
      saturation: 1.0,
      warmth: 0,
      black_level: 0,
      white_level: 255,
    },
  },
  {
    id: 'tv_range',
    label: '16–235',
    description: 'Limited TV RGB range (prevents crushed blacks)',
    settings: {
      contrast: 1.0,
      brightness: 0,
      saturation: 1.0,
      warmth: 0,
      black_level: 16,
      white_level: 235,
    },
  },
  {
    id: 'soft',
    label: 'Soft',
    description: 'Gentler contrast for dim rooms',
    settings: {
      contrast: 0.88,
      brightness: 0,
      saturation: 0.92,
      warmth: 8,
      black_level: 18,
      white_level: 234,
    },
  },
  {
    id: 'vivid',
    label: 'Vivid',
    description: 'Punchier contrast and color',
    settings: {
      contrast: 1.12,
      brightness: 0,
      saturation: 1.18,
      warmth: 0,
      black_level: 0,
      white_level: 255,
    },
  },
];

const STORAGE_TV_PICTURE_STATE = 'voxloop.tvPictureState';
const PRESET_MATCH_EPSILON = 0.005;

export function isTvDisplayMode(value: unknown): value is TvDisplayMode {
  return typeof value === 'string' && (TV_DISPLAY_MODES as readonly string[]).includes(value);
}

export function getTvDisplayModeLabel(mode: TvDisplayMode): string {
  const preset = TV_DISPLAY_PRESETS.find((p) => p.id === mode);
  return preset ? preset.label : 'Custom';
}

function clampFixed(value: unknown, min: number, max: number, fallback: number, decimals: number): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) return fallback;
  const clamped = Math.max(min, Math.min(max, value));
  const factor = decimals === 0 ? 1 : 10 ** decimals;
  const rounded = Math.round(clamped * factor) / factor;
  return Object.is(rounded, -0) ? 0 : rounded;
}

export function clampTvPictureSettings(
  raw: Partial<TvPictureSettings> | null | undefined,
): TvPictureSettings {
  return {
    contrast: clampFixed(raw?.contrast, 0.5, 1.5, DEFAULT_TV_PICTURE_SETTINGS.contrast, 2),
    brightness: clampFixed(raw?.brightness, -60, 60, DEFAULT_TV_PICTURE_SETTINGS.brightness, 0),
    saturation: clampFixed(raw?.saturation, 0.0, 1.6, DEFAULT_TV_PICTURE_SETTINGS.saturation, 2),
    warmth: clampFixed(raw?.warmth, -50, 50, DEFAULT_TV_PICTURE_SETTINGS.warmth, 0),
    black_level: clampFixed(raw?.black_level, 0, 40, DEFAULT_TV_PICTURE_SETTINGS.black_level, 0),
    white_level: clampFixed(raw?.white_level, 200, 255, DEFAULT_TV_PICTURE_SETTINGS.white_level, 0),
  };
}

export function detectTvPicturePreset(settings: TvPictureSettings): TvDisplayMode {
  for (const preset of TV_DISPLAY_PRESETS) {
    const target = preset.settings;
    if (
      Math.abs(settings.contrast - target.contrast) <= PRESET_MATCH_EPSILON &&
      Math.abs(settings.brightness - target.brightness) <= PRESET_MATCH_EPSILON &&
      Math.abs(settings.saturation - target.saturation) <= PRESET_MATCH_EPSILON &&
      Math.abs(settings.warmth - target.warmth) <= PRESET_MATCH_EPSILON &&
      Math.abs(settings.black_level - target.black_level) <= PRESET_MATCH_EPSILON &&
      Math.abs(settings.white_level - target.white_level) <= PRESET_MATCH_EPSILON
    ) {
      return preset.id;
    }
  }
  return 'custom';
}

export function createDefaultTvPictureState(): TvPictureState {
  return {
    mode: DEFAULT_TV_DISPLAY_MODE,
    settings: { ...DEFAULT_TV_PICTURE_SETTINGS },
  };
}

function clonePictureState(state: TvPictureState): TvPictureState {
  const settings = clampTvPictureSettings(state.settings);
  return {
    mode: detectTvPicturePreset(settings),
    settings,
  };
}

function readTvPictureStateMap(): Record<string, TvPictureState> {
  if (typeof localStorage === 'undefined') return {};
  try {
    const raw = localStorage.getItem(STORAGE_TV_PICTURE_STATE);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const result: Record<string, TvPictureState> = {};
    for (const [key, val] of Object.entries(parsed as Record<string, unknown>)) {
      if (!key.trim() || !val || typeof val !== 'object' || Array.isArray(val)) continue;
      const candidate = val as { mode?: unknown; settings?: unknown };
      if (!candidate.settings || typeof candidate.settings !== 'object' || Array.isArray(candidate.settings)) {
        continue;
      }
      const settings = clampTvPictureSettings(candidate.settings as Partial<TvPictureSettings>);
      result[key] = {
        mode: detectTvPicturePreset(settings),
        settings,
      };
    }
    return result;
  } catch {
    return {};
  }
}

export function loadTvPictureState(deviceId: string | null | undefined): TvPictureState {
  const cleanId = deviceId?.trim();
  if (!cleanId) return createDefaultTvPictureState();
  const map = readTvPictureStateMap();
  const entry = map[cleanId];
  return entry
    ? { mode: entry.mode, settings: { ...entry.settings } }
    : createDefaultTvPictureState();
}

export function saveTvPictureState(
  deviceId: string | null | undefined,
  state: TvPictureState,
): void {
  const cleanId = deviceId?.trim();
  if (!cleanId || typeof localStorage === 'undefined') return;
  try {
    const map = readTvPictureStateMap();
    map[cleanId] = clonePictureState(state);
    localStorage.setItem(STORAGE_TV_PICTURE_STATE, JSON.stringify(map));
  } catch {
    // Ignore storage quota or privacy-mode errors
  }
}

export interface ThrottledPictureDispatcherOptions {
  intervalMs?: number;
  now?: () => number;
  setTimer?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimer?: (id: ReturnType<typeof setTimeout>) => void;
  send: (state: TvPictureState) => Promise<void>;
}

export class ThrottledPictureDispatcher {
  private readonly intervalMs: number;
  private readonly now: () => number;
  private readonly setTimer: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  private readonly clearTimer: (id: ReturnType<typeof setTimeout>) => void;
  private readonly send: (state: TvPictureState) => Promise<void>;

  private pending: TvPictureState | null = null;
  private timerId: ReturnType<typeof setTimeout> | null = null;
  private inFlightPromise: Promise<boolean> | null = null;
  private flushRequested = false;
  private lastSentAt = -Infinity;
  private disposed = false;

  constructor(opts: ThrottledPictureDispatcherOptions) {
    this.intervalMs = opts.intervalMs ?? PICTURE_DISPATCH_INTERVAL_MS;
    this.now = opts.now ?? (() => Date.now());
    this.setTimer = opts.setTimer ?? ((fn, ms) => globalThis.setTimeout(fn, ms));
    this.clearTimer = opts.clearTimer ?? ((id) => globalThis.clearTimeout(id));
    this.send = opts.send;
  }

  schedule(state: TvPictureState): void {
    if (this.disposed) return;
    this.pending = clonePictureState(state);
    this.scheduleOrFlush();
  }

  async flushNow(state?: TvPictureState): Promise<boolean> {
    if (this.disposed) return false;
    if (state) {
      this.pending = clonePictureState(state);
    }
    this.cancelTimer();
    if (!this.pending) {
      if (this.inFlightPromise) {
        return await this.inFlightPromise;
      }
      return true;
    }

    this.flushRequested = true;
    while (this.inFlightPromise) {
      await this.inFlightPromise;
    }
    this.flushRequested = false;
    if (this.disposed) return false;
    if (!this.pending) return true;

    const batch = this.pending;
    this.pending = null;
    return await this.startSend(batch);
  }

  clear(): void {
    this.pending = null;
    this.cancelTimer();
  }

  dispose(): void {
    this.disposed = true;
    this.clear();
  }

  private cancelTimer(): void {
    if (this.timerId !== null) {
      this.clearTimer(this.timerId);
      this.timerId = null;
    }
  }

  private scheduleOrFlush(): void {
    if (this.disposed || this.inFlightPromise || !this.pending) return;
    const elapsed = this.now() - this.lastSentAt;
    if (elapsed >= this.intervalMs) {
      this.cancelTimer();
      const batch = this.pending;
      this.pending = null;
      void this.startSend(batch);
    } else if (this.timerId === null) {
      const waitMs = Math.max(0, this.intervalMs - elapsed);
      this.timerId = this.setTimer(() => {
        this.timerId = null;
        this.scheduleOrFlush();
      }, waitMs);
    }
  }

  private startSend(batch: TvPictureState): Promise<boolean> {
    this.lastSentAt = this.now();
    const promise = this.runSend(batch);
    this.inFlightPromise = promise;
    return promise;
  }

  private async runSend(batch: TvPictureState): Promise<boolean> {
    let ok = true;
    try {
      await this.send(batch);
    } catch {
      ok = false;
    } finally {
      this.inFlightPromise = null;
      if (!this.disposed && this.pending && !this.flushRequested) {
        this.scheduleOrFlush();
      }
    }
    return ok;
  }
}

const MAX_POINTER_DELTA = 2.0;
const MAX_SCROLL_DELTA = 5.0;
const MAX_URL_LENGTH = 4096;

export type NormalizedUrlResult =
  | { ok: true; url: string; hostname: string }
  | { ok: false; error: string };

export function normalizeTvUrl(raw: string): NormalizedUrlResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: 'Enter a URL to open on the TV.' };
  }
  if (trimmed.length > MAX_URL_LENGTH) {
    return { ok: false, error: 'URL is too long.' };
  }
  if (/[\s\u0000-\u001f\u007f]/.test(trimmed)) {
    return { ok: false, error: 'URL cannot contain spaces or control characters.' };
  }

  let candidate: string;
  let hadExplicitScheme = false;

  if (/^https?:\/\//i.test(trimmed)) {
    candidate = trimmed;
    hadExplicitScheme = true;
  } else if (trimmed.startsWith('//')) {
    candidate = `https:${trimmed}`;
    hadExplicitScheme = true;
  } else if (/^[a-zA-Z][a-zA-Z0-9+.-]*:(?!\d+(?:\/|\?|#|$))/.test(trimmed)) {
    return { ok: false, error: 'Only http:// and https:// URLs are supported.' };
  } else {
    candidate = `https://${trimmed}`;
  }

  let parsed: URL;
  try {
    parsed = new URL(candidate);
  } catch {
    return { ok: false, error: 'Enter a valid http:// or https:// address.' };
  }

  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    return { ok: false, error: 'Only http:// and https:// URLs are supported.' };
  }

  const host = parsed.hostname;
  if (!host) {
    return { ok: false, error: 'URL must include a hostname.' };
  }

  const isLocalOrIp =
    host === 'localhost' ||
    host.includes(':') ||
    /^\d{1,3}(?:\.\d{1,3}){3}$/.test(host);

  if (!hadExplicitScheme && !parsed.port && !isLocalOrIp && !host.includes('.')) {
    return { ok: false, error: 'Enter a full domain (for example example.com) or http:// URL.' };
  }

  return { ok: true, url: parsed.toString(), hostname: host };
}

function clampAndRound(value: number, limit: number): number {
  if (!Number.isFinite(value)) return 0;
  const clamped = Math.max(-limit, Math.min(limit, value));
  const rounded = Math.round(clamped * 10000) / 10000;
  return Object.is(rounded, -0) ? 0 : rounded;
}

export function normalizePointerDelta(
  deltaPxX: number,
  deltaPxY: number,
  padWidth: number,
  padHeight: number,
  sensitivity = TOUCHPAD_POINTER_SENSITIVITY,
): { dx: number; dy: number } {
  const width = Math.max(1, Number.isFinite(padWidth) ? padWidth : 1);
  const height = Math.max(1, Number.isFinite(padHeight) ? padHeight : 1);
  const scale = Number.isFinite(sensitivity) && sensitivity > 0 ? sensitivity : TOUCHPAD_POINTER_SENSITIVITY;
  return {
    dx: clampAndRound((deltaPxX / width) * scale, MAX_POINTER_DELTA),
    dy: clampAndRound((deltaPxY / height) * scale, MAX_POINTER_DELTA),
  };
}

export function normalizeScrollDelta(
  deltaPxX: number,
  deltaPxY: number,
  surfaceWidth: number,
  surfaceHeight: number,
  sensitivity = TOUCHPAD_SCROLL_SENSITIVITY,
): { dx: number; dy: number } {
  const width = Math.max(1, Number.isFinite(surfaceWidth) ? surfaceWidth : 1);
  const height = Math.max(1, Number.isFinite(surfaceHeight) ? surfaceHeight : 1);
  const scale = Number.isFinite(sensitivity) && sensitivity > 0 ? sensitivity : TOUCHPAD_SCROLL_SENSITIVITY;
  // Direct scroll: dragging finger down (positive deltaPxY) scrolls down (positive dy);
  // dragging finger up (negative deltaPxY) scrolls up (negative dy).
  return {
    dx: clampAndRound((deltaPxX / width) * scale, MAX_SCROLL_DELTA),
    dy: clampAndRound((deltaPxY / height) * scale, MAX_SCROLL_DELTA),
  };
}

export function isQuickTap(
  startX: number,
  startY: number,
  endX: number,
  endY: number,
  durationMs: number,
  maxTravelPx = 0,
): boolean {
  if (!Number.isFinite(durationMs) || durationMs < 0 || durationMs >= TAP_MAX_DURATION_MS) {
    return false;
  }
  const directDist = Math.hypot(endX - startX, endY - startY);
  const peakDist = Math.max(directDist, Number.isFinite(maxTravelPx) ? maxTravelPx : 0);
  return peakDist < TAP_MAX_MOVEMENT_PX;
}

export type TouchpadGestureOutput =
  | { kind: 'pointer_move'; dx: number; dy: number }
  | { kind: 'scroll_by'; dx: number; dy: number }
  | { kind: 'pointer_click' };

interface ActivePointer {
  x: number;
  y: number;
  startX: number;
  startY: number;
  startMs: number;
  maxTravelPx: number;
}

export class TouchpadGestureTracker {
  private pointers = new Map<number, ActivePointer>();
  private hadMultiTouch = false;
  private prevCentroid: { x: number; y: number } | null = null;

  get activeCount(): number {
    return this.pointers.size;
  }

  private computeCentroid(): { x: number; y: number } | null {
    if (this.pointers.size < 2) return null;
    let sumX = 0;
    let sumY = 0;
    for (const p of this.pointers.values()) {
      sumX += p.x;
      sumY += p.y;
    }
    return { x: sumX / this.pointers.size, y: sumY / this.pointers.size };
  }

  pointerDown(pointerId: number, x: number, y: number, nowMs: number): void {
    this.pointers.set(pointerId, {
      x,
      y,
      startX: x,
      startY: y,
      startMs: nowMs,
      maxTravelPx: 0,
    });
    if (this.pointers.size >= 2) {
      this.hadMultiTouch = true;
      this.prevCentroid = this.computeCentroid();
    }
  }

  pointerMove(
    pointerId: number,
    x: number,
    y: number,
    padWidth: number,
    padHeight: number,
  ): TouchpadGestureOutput | null {
    const entry = this.pointers.get(pointerId);
    if (!entry) return null;

    const stepX = x - entry.x;
    const stepY = y - entry.y;
    entry.x = x;
    entry.y = y;

    const travel = Math.hypot(x - entry.startX, y - entry.startY);
    if (travel > entry.maxTravelPx) {
      entry.maxTravelPx = travel;
    }

    if (this.pointers.size >= 2) {
      this.hadMultiTouch = true;
      const centroid = this.computeCentroid();
      if (!centroid) return null;
      if (!this.prevCentroid) {
        this.prevCentroid = centroid;
        return null;
      }
      const deltaX = centroid.x - this.prevCentroid.x;
      const deltaY = centroid.y - this.prevCentroid.y;
      this.prevCentroid = centroid;
      const { dx, dy } = normalizeScrollDelta(deltaX, deltaY, padWidth, padHeight);
      if (Math.abs(dx) < MIN_DELTA_EPSILON && Math.abs(dy) < MIN_DELTA_EPSILON) {
        return null;
      }
      return { kind: 'scroll_by', dx, dy };
    }

    // After lifting one finger from a 2-finger scroll, ignore residual single-finger drift until all lift.
    if (this.hadMultiTouch) {
      return null;
    }

    const { dx, dy } = normalizePointerDelta(stepX, stepY, padWidth, padHeight);
    if (Math.abs(dx) < MIN_DELTA_EPSILON && Math.abs(dy) < MIN_DELTA_EPSILON) {
      return null;
    }
    return { kind: 'pointer_move', dx, dy };
  }

  pointerUp(pointerId: number, x: number, y: number, nowMs: number): TouchpadGestureOutput | null {
    const entry = this.pointers.get(pointerId);
    if (!entry) return null;
    this.pointers.delete(pointerId);

    const remaining = this.pointers.size;
    if (remaining >= 2) {
      this.prevCentroid = this.computeCentroid();
      return null;
    }
    this.prevCentroid = null;

    const wasMultiTouch = this.hadMultiTouch;
    if (remaining === 0) {
      this.hadMultiTouch = false;
    }

    if (
      !wasMultiTouch &&
      remaining === 0 &&
      isQuickTap(entry.startX, entry.startY, x, y, nowMs - entry.startMs, entry.maxTravelPx)
    ) {
      return { kind: 'pointer_click' };
    }

    return null;
  }

  pointerCancel(pointerId: number): void {
    this.pointers.delete(pointerId);
    if (this.pointers.size >= 2) {
      this.prevCentroid = this.computeCentroid();
    } else {
      this.prevCentroid = null;
      if (this.pointers.size === 0) {
        this.hadMultiTouch = false;
      }
    }
  }

  reset(): void {
    this.pointers.clear();
    this.hadMultiTouch = false;
    this.prevCentroid = null;
  }
}

export type CoalescedDeltaKind = 'pointer_move' | 'scroll_by';

export interface CoalescedDelta {
  kind: CoalescedDeltaKind;
  dx: number;
  dy: number;
}

export interface CoalescedDispatcherOptions {
  intervalMs?: number;
  now?: () => number;
  setTimer?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimer?: (id: ReturnType<typeof setTimeout>) => void;
  send: (delta: CoalescedDelta) => Promise<void>;
}

export class CoalescedActionDispatcher {
  private readonly intervalMs: number;
  private readonly now: () => number;
  private readonly setTimer: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  private readonly clearTimer: (id: ReturnType<typeof setTimeout>) => void;
  private readonly send: (delta: CoalescedDelta) => Promise<void>;

  private pending: CoalescedDelta | null = null;
  private timerId: ReturnType<typeof setTimeout> | null = null;
  private inFlight = false;
  private lastSentAt = -Infinity;
  private disposed = false;

  constructor(opts: CoalescedDispatcherOptions) {
    this.intervalMs = opts.intervalMs ?? COALESCE_INTERVAL_MS;
    this.now = opts.now ?? (() => Date.now());
    this.setTimer = opts.setTimer ?? ((fn, ms) => globalThis.setTimeout(fn, ms));
    this.clearTimer = opts.clearTimer ?? ((id) => globalThis.clearTimeout(id));
    this.send = opts.send;
  }

  enqueue(kind: CoalescedDeltaKind, dx: number, dy: number): void {
    if (this.disposed) return;
    if (!Number.isFinite(dx) || !Number.isFinite(dy)) return;
    if (Math.abs(dx) < MIN_DELTA_EPSILON && Math.abs(dy) < MIN_DELTA_EPSILON) return;

    const limit = kind === 'pointer_move' ? MAX_POINTER_DELTA : MAX_SCROLL_DELTA;
    if (this.pending && this.pending.kind === kind) {
      this.pending = {
        kind,
        dx: clampAndRound(this.pending.dx + dx, limit),
        dy: clampAndRound(this.pending.dy + dy, limit),
      };
    } else {
      this.pending = {
        kind,
        dx: clampAndRound(dx, limit),
        dy: clampAndRound(dy, limit),
      };
    }

    this.scheduleOrFlush();
  }

  flushNow(): void {
    if (this.disposed || this.inFlight || !this.pending) return;
    this.cancelTimer();
    this.dispatchPending();
  }

  clear(): void {
    this.pending = null;
    this.cancelTimer();
  }

  dispose(): void {
    this.disposed = true;
    this.clear();
  }

  private cancelTimer(): void {
    if (this.timerId !== null) {
      this.clearTimer(this.timerId);
      this.timerId = null;
    }
  }

  private scheduleOrFlush(): void {
    if (this.disposed || this.inFlight || !this.pending) return;
    const elapsed = this.now() - this.lastSentAt;
    if (elapsed >= this.intervalMs) {
      this.cancelTimer();
      this.dispatchPending();
    } else if (this.timerId === null) {
      const waitMs = Math.max(0, this.intervalMs - elapsed);
      this.timerId = this.setTimer(() => {
        this.timerId = null;
        this.scheduleOrFlush();
      }, waitMs);
    }
  }

  private dispatchPending(): void {
    if (this.disposed || this.inFlight || !this.pending) return;
    const batch = this.pending;
    this.pending = null;
    if (Math.abs(batch.dx) < MIN_DELTA_EPSILON && Math.abs(batch.dy) < MIN_DELTA_EPSILON) {
      return;
    }

    this.inFlight = true;
    this.lastSentAt = this.now();
    void this.runSend(batch);
  }

  private async runSend(batch: CoalescedDelta): Promise<void> {
    try {
      await this.send(batch);
    } catch {
      // Transient network failures or timeouts on continuous gestures are swallowed cleanly; caller handles reporting if needed.
    } finally {
      this.inFlight = false;
      if (!this.disposed && this.pending) {
        this.scheduleOrFlush();
      }
    }
  }
}
