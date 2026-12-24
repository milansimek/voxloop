import { resolveAudioUrl } from './api';
import {
  DEFAULT_PLAYBACK_RATE,
  DEFAULT_VOLUME,
  type BluetoothWakeMs,
  type PlaybackRate,
  type VoiceMessage,
} from './types';

const MAX_BLOB_CACHE = 32;
const MAX_FAILED_ERRORS = 48;

export type AudioPhase = 'idle' | 'intro' | 'awaiting_body' | 'body';

export function formatTime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return '0:00';
  const total = Math.floor(seconds);
  const mins = Math.floor(total / 60);
  const secs = total % 60;
  return `${mins}:${secs.toString().padStart(2, '0')}`;
}

export function waveformBarsForId(id: string, count = 24): number[] {
  let hash = 0x811c9dc5;
  for (let i = 0; i < id.length; i += 1) {
    hash ^= id.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  const bars: number[] = [];
  for (let i = 0; i < count; i += 1) {
    hash ^= (i + 1) * 0x9e3779b1;
    hash = Math.imul(hash, 0x01000193);
    const norm = ((hash >>> 0) % 1000) / 1000;
    // Gentle speech envelope: tapered at start/end, fuller in middle
    const pos = i / (count - 1);
    const env = 0.55 + 0.45 * Math.sin(pos * Math.PI);
    const height = Math.round((22 + norm * 74) * env);
    bars.push(Math.max(20, Math.min(96, height)));
  }
  return bars;
}

export interface AudioQueueHooks {
  getBaseUrl: () => string;
  getMessage: (id: string) => VoiceMessage | undefined;
  getSelectedMessage: () => VoiceMessage | undefined;
  getPlaybackRate?: () => PlaybackRate;
  getVolume?: () => number;
  getBluetoothWakeMs?: () => BluetoothWakeMs;
  isUserSpeaking?: () => boolean;
  onAutoFocusMessage: (id: string) => void;
  onPlaybackFinished?: (id: string) => void;
}

export class AudioQueue {
  currentMessageId = $state<string | null>(null);
  currentPhase = $state<AudioPhase>('idle');
  isPlaying = $state(false);
  currentTime = $state(0);
  duration = $state(0);
  playbackRate = $state<PlaybackRate>(DEFAULT_PLAYBACK_RATE);
  volume = $state<number>(DEFAULT_VOLUME);
  queueIds = $state<string[]>([]);
  error = $state<string | null>(null);
  autoplayBlocked = $state(false);
  pausedForUserSpeech = $state(false);

  private el: HTMLAudioElement;
  private hooks: AudioQueueHooks;
  private blobCache = new Map<string, string>();
  private preloading = new Set<string>();
  private failedBodyErrors = $state<Record<string, string>>({});
  private currentResolvedUrl: string | null = null;
  private currentPlayIsAuto = false;
  private lastAudioEndedAt = 0;
  private wakeCtx: AudioContext | null = null;
  private wakeTimer: number | null = null;
  private wakeResolve: (() => void) | null = null;
  private isWaking = $state(false);
  private isStartingPlayback = $state(false);
  private recordingHold = $state(false);
  private userSpeaking = $state(false);
  private pendingDeferredPlayback = $state(false);
  private holdReleaseTimer: number | null = null;
  private playSeq = 0;
  private lastHookPlaybackRate: PlaybackRate | undefined;
  private disposed = false;

  constructor(hooks: AudioQueueHooks) {
    this.hooks = hooks;
    const hookRate = hooks.getPlaybackRate?.();
    this.lastHookPlaybackRate = hookRate;
    this.playbackRate = hookRate ?? DEFAULT_PLAYBACK_RATE;
    this.volume = this.clampVolume(hooks.getVolume?.() ?? DEFAULT_VOLUME);
    this.el = new Audio();
    this.el.preload = 'auto';
    this.el.volume = this.volume;
    this.applyPlaybackRate();

    this.el.addEventListener('timeupdate', () => {
      this.currentTime = this.el.currentTime || 0;
      this.updatePositionState();
    });

    this.el.addEventListener('loadedmetadata', () => {
      this.applyPlaybackRate();
      if (Number.isFinite(this.el.duration) && this.el.duration > 0) {
        this.duration = this.el.duration;
        this.updatePositionState();
      }
    });

    this.el.addEventListener('play', () => {
      this.isPlaying = true;
      this.isStartingPlayback = false;
      this.autoplayBlocked = false;
      this.error = null;
      this.applyPlaybackRate();
      this.setMediaPlaybackState('playing');
    });

    this.el.addEventListener('playing', () => {
      this.applyPlaybackRate();
    });

    this.el.addEventListener('pause', () => {
      this.isPlaying = false;
      this.isStartingPlayback = false;
      this.lastAudioEndedAt = performance.now();
      if (
        !this.el.ended &&
        this.currentPhase !== 'awaiting_body' &&
        this.currentPhase !== 'idle' &&
        this.currentMessageId !== null
      ) {
        this.setMediaPlaybackState('paused');
      }
    });

    // Advance immediately inside `ended` with zero setTimeout gap so Android
    // screen-locked playback continues uninterrupted into the next preloaded Blob.
    this.el.addEventListener('ended', () => {
      this.isPlaying = false;
      this.isStartingPlayback = false;
      this.lastAudioEndedAt = performance.now();

      if (this.isPlaybackDeferred()) {
        this.pendingDeferredPlayback = true;
        if (this.currentPhase === 'intro' && this.currentMessageId) {
          const msg = this.hooks.getMessage(this.currentMessageId);
          if (msg && msg.status === 'waiting' && !this.failedBodyErrors[msg.id]) {
            this.currentPhase = 'awaiting_body';
            this.currentResolvedUrl = null;
            this.currentTime = 0;
            this.duration = 0;
            this.setMediaPlaybackState('paused');
            return;
          }
        }
        this.currentTime = this.duration;
        this.currentPhase = 'idle';
        this.currentResolvedUrl = null;
        return;
      }

      if (this.currentPhase === 'intro' && this.currentMessageId) {
        const msg = this.hooks.getMessage(this.currentMessageId);
        if (!msg || msg.status !== 'waiting') {
          this.currentPhase = 'idle';
          this.currentResolvedUrl = null;
          this.advanceQueueSync();
          return;
        }
        const bodySrc = this.resolvePlayableSrc(msg.audio_url);
        if (bodySrc) {
          this.error = null;
          this.currentPhase = 'body';
          this.currentResolvedUrl = bodySrc.resolvedUrl;
          this.currentTime = 0;
          this.duration = msg.duration_ms ? msg.duration_ms / 1000 : 0;
          this.setElementSrc(bodySrc.src);
          this.playElementNow();
          this.preloadNextInQueue();
          return;
        }
        if (this.failedBodyErrors[msg.id]) {
          this.currentPhase = 'idle';
          this.currentResolvedUrl = null;
          this.currentTime = 0;
          this.duration = 0;
          this.error = 'Voice synthesis failed.';
          this.advanceQueueSync();
          return;
        }
        this.currentPhase = 'awaiting_body';
        this.currentResolvedUrl = null;
        this.currentTime = 0;
        this.duration = 0;
        this.setMediaPlaybackState('paused');
        return;
      }

      const finishedId = this.currentMessageId;
      this.currentTime = this.duration;
      this.currentPhase = 'idle';
      this.currentResolvedUrl = null;
      if (finishedId) {
        this.hooks.onPlaybackFinished?.(finishedId);
      }
      this.advanceQueueSync();
    });

    this.el.addEventListener('error', () => {
      if (this.disposed) return;
      this.isPlaying = false;
      this.isStartingPlayback = false;
      if (this.currentPhase === 'intro' && this.currentMessageId) {
        const msg = this.hooks.getMessage(this.currentMessageId);
        if (msg && msg.status === 'waiting') {
          if (this.isPlaybackDeferred()) {
            this.pendingDeferredPlayback = true;
            if (!this.failedBodyErrors[msg.id]) {
              this.currentPhase = 'awaiting_body';
              this.currentResolvedUrl = null;
              this.currentTime = 0;
              this.duration = 0;
              return;
            }
          } else {
            const bodySrc = this.resolvePlayableSrc(msg.audio_url);
            if (bodySrc) {
              this.startBodyPlaybackSync(msg, false, bodySrc, true);
              return;
            }
            if (!this.failedBodyErrors[msg.id]) {
              this.currentPhase = 'awaiting_body';
              this.currentResolvedUrl = null;
              this.currentTime = 0;
              this.duration = 0;
              return;
            }
          }
        }
      }
      this.currentPhase = 'idle';
      this.currentResolvedUrl = null;
      this.error = 'Audio clip could not be loaded.';
      this.setMediaPlaybackState('none');
    });

    this.registerMediaSessionHandlers();
  }

  get progress(): number {
    if (this.duration <= 0) return 0;
    return Math.max(0, Math.min(1, this.currentTime / this.duration));
  }

  get isOutputActive(): boolean {
    return this.isPlaying || this.isWaking || this.isStartingPlayback;
  }

  get hasActiveOrQueuedPlayback(): boolean {
    if (this.queueIds.length > 0) return true;
    if (!this.currentMessageId) return false;
    return (
      this.isPlaying ||
      this.isWaking ||
      this.isStartingPlayback ||
      this.pausedForUserSpeech ||
      this.currentPhase === 'intro' ||
      this.currentPhase === 'awaiting_body'
    );
  }

  get deferredCount(): number {
    if (!this.recordingHold && !this.userSpeaking) return 0;
    const pausedOrAwaiting =
      this.currentMessageId && (this.currentPhase === 'awaiting_body' || this.pausedForUserSpeech)
        ? 1
        : 0;
    return pausedOrAwaiting + this.queueIds.length;
  }

  get waitingForUserSpeech(): boolean {
    return this.deferredCount > 0;
  }

  setPlaybackRate(rate: PlaybackRate): void {
    this.playbackRate = rate;
    this.lastHookPlaybackRate = this.hooks.getPlaybackRate?.();
    this.applyPlaybackRate();
    this.updatePositionState();
  }

  setVolume(vol: number): void {
    const clamped = this.clampVolume(vol);
    this.volume = clamped;
    this.el.volume = clamped;
  }

  setRecordingHold(active: boolean): void {
    if (active) {
      this.clearHoldReleaseTimer();
      this.recordingHold = true;
      this.pauseActiveForUserSpeech();
      return;
    }

    if (!this.recordingHold) {
      return;
    }

    this.recordingHold = false;
    this.scheduleDeferredDrain();
  }

  setUserSpeaking(active: boolean): void {
    if (active) {
      this.clearHoldReleaseTimer();
      this.userSpeaking = true;
      this.pauseActiveForUserSpeech();
      return;
    }

    const wasSpeaking = this.userSpeaking;
    this.userSpeaking = false;
    if (wasSpeaking || this.pendingDeferredPlayback || this.pausedForUserSpeech) {
      this.scheduleDeferredDrain();
    }
  }

  private pauseActiveForUserSpeech(): void {
    const shouldPause =
      this.isOutputActive ||
      (this.currentPhase === 'body' && !this.el.paused) ||
      this.currentPhase === 'intro';
    if (!shouldPause) return;

    this.cancelPendingWake();
    this.isStartingPlayback = false;
    this.pausedForUserSpeech = true;
    this.pendingDeferredPlayback = true;

    if (this.currentPhase === 'intro' && this.currentMessageId) {
      if (this.isPlaying || !this.el.paused) {
        this.el.pause();
      }
      this.isPlaying = false;
      this.currentPhase = 'awaiting_body';
      this.currentResolvedUrl = null;
      this.currentTime = 0;
      this.duration = 0;
      return;
    }

    if (this.currentPhase === 'body') {
      if (this.isPlaying || !this.el.paused) {
        this.el.pause();
      }
      this.isPlaying = false;
    }
  }

  getSynthesisError(id: string): string | null {
    return this.failedBodyErrors[id] ?? null;
  }

  enqueueIncoming(msg: VoiceMessage): void {
    if (this.isPlaybackDeferred()) {
      this.pendingDeferredPlayback = true;
      const alreadyPending =
        this.currentMessageId === msg.id &&
        (this.currentPhase === 'awaiting_body' || this.isPlaying || this.pausedForUserSpeech);
      if (!alreadyPending && !this.queueIds.includes(msg.id)) {
        this.queueIds = [...this.queueIds, msg.id];
      }
      void this.preloadMessage(msg);
      return;
    }

    const isIdle =
      !this.isPlaying &&
      !this.isWaking &&
      !this.isStartingPlayback &&
      !this.pausedForUserSpeech &&
      this.currentPhase !== 'awaiting_body' &&
      this.queueIds.length === 0;

    if (isIdle) {
      this.startIncomingSync(msg, true);
      return;
    }

    if (this.currentMessageId === msg.id || this.queueIds.includes(msg.id)) {
      return;
    }

    this.queueIds = [...this.queueIds, msg.id];
    // Preload immediately if this is the next clip up
    if (this.queueIds.length === 1) {
      void this.preloadMessage(msg);
    }
  }

  handleMessageAudioReady(
    id: string,
    audioUrl: string | null,
    durationMs: number | null,
    error?: string | null,
  ): void {
    const deferred = this.isPlaybackDeferred();
    if (audioUrl) {
      this.clearBodyError(id);
      if (
        deferred ||
        (id === this.currentMessageId && this.currentPhase !== 'awaiting_body') ||
        this.queueIds[0] === id
      ) {
        void this.preloadUrl(audioUrl);
      }
    } else {
      this.recordBodyError(id, error?.trim() || 'Voice synthesis failed.');
    }

    if (deferred) {
      if (this.currentMessageId === id && this.currentPhase === 'awaiting_body') {
        this.pendingDeferredPlayback = true;
      }
      return;
    }

    if (this.currentMessageId !== id || this.currentPhase !== 'awaiting_body') {
      return;
    }

    const msg = this.hooks.getMessage(id);
    if (!msg || msg.status !== 'waiting') {
      this.currentPhase = 'idle';
      this.currentResolvedUrl = null;
      this.advanceQueueSync();
      return;
    }

    if (audioUrl) {
      const merged: VoiceMessage = {
        ...msg,
        audio_url: audioUrl,
        duration_ms: durationMs ?? msg.duration_ms,
      };
      this.startBodyPlaybackSync(merged, false);
      return;
    }

    this.currentPhase = 'idle';
    this.currentResolvedUrl = null;
    this.currentTime = 0;
    this.duration = 0;
    if (error) {
      this.error = 'Voice synthesis failed.';
    }
    this.advanceQueueSync();
  }

  togglePlay(msg: VoiceMessage): void {
    this.pausedForUserSpeech = false;
    if (this.currentMessageId === msg.id) {
      if (this.isPlaying || this.isWaking || this.isStartingPlayback) {
        this.pause();
        return;
      }
      if (!msg.audio_url) return;
      this.currentPlayIsAuto = false;
      if (this.currentPhase === 'body') {
        if (this.duration > 0 && this.currentTime >= this.duration - 0.08) {
          this.el.currentTime = 0;
        }
        this.playElement();
        return;
      }
      this.startBodyPlaybackSync(msg, false);
      return;
    }
    if (!msg.audio_url) return;
    this.currentPlayIsAuto = false;
    this.startBodyPlaybackSync(msg, false);
  }

  replay(msg?: VoiceMessage): void {
    const target =
      msg ??
      (this.currentMessageId ? this.hooks.getMessage(this.currentMessageId) : undefined) ??
      this.hooks.getSelectedMessage();
    if (!target?.audio_url) return;

    this.pausedForUserSpeech = false;
    this.currentPlayIsAuto = false;
    if (this.currentMessageId === target.id && this.currentPhase === 'body') {
      this.el.currentTime = 0;
      this.currentTime = 0;
      this.playElement();
    } else {
      this.startBodyPlaybackSync(target, false);
    }
  }

  pause(): void {
    this.cancelPendingWake();
    this.isStartingPlayback = false;
    this.pausedForUserSpeech = false;
    if (this.currentPhase === 'awaiting_body' || this.currentPhase === 'intro') {
      this.currentPhase = 'idle';
    }
    if (this.isPlaying || !this.el.paused) {
      this.el.pause();
    }
    this.isPlaying = false;
  }

  stop(): void {
    this.cancelPendingWake();
    this.clearHoldReleaseTimer();
    this.isStartingPlayback = false;
    this.pendingDeferredPlayback = false;
    this.pausedForUserSpeech = false;
    this.currentPlayIsAuto = false;
    this.queueIds = [];
    this.currentPhase = 'idle';
    this.currentResolvedUrl = null;
    this.currentMessageId = null;
    this.error = null;
    this.autoplayBlocked = false;
    this.el.pause();
    try {
      this.el.currentTime = 0;
    } catch {
      // Ignore if media element has no active timeline
    }
    this.currentTime = 0;
    this.duration = 0;
    this.isPlaying = false;
    this.lastAudioEndedAt = performance.now();
    this.setMediaPlaybackState('none');
  }

  unlockAndPlay(): void {
    this.autoplayBlocked = false;
    this.pausedForUserSpeech = false;
    if (this.currentMessageId) {
      const current = this.hooks.getMessage(this.currentMessageId);
      if (this.currentPhase === 'awaiting_body') {
        if (current?.audio_url) {
          this.startBodyPlaybackSync(current, false);
        }
        return;
      }
      if (this.el.src) {
        this.playElement();
        return;
      }
      if (current?.audio_url) {
        this.startBodyPlaybackSync(current, false);
        return;
      }
    }
    const selected = this.hooks.getSelectedMessage();
    if (selected?.audio_url) {
      this.currentPlayIsAuto = false;
      this.startBodyPlaybackSync(selected, false);
    }
  }

  seek(msg: VoiceMessage, ratio: number): void {
    if (!msg.audio_url) return;
    this.pausedForUserSpeech = false;
    const clamped = Math.max(0, Math.min(1, ratio));

    if (this.currentMessageId !== msg.id || this.currentPhase !== 'body') {
      this.currentPlayIsAuto = false;
      this.startBodyPlaybackSync(msg, false);
      const applySeek = () => {
        if (Number.isFinite(this.el.duration) && this.el.duration > 0) {
          this.el.currentTime = clamped * this.el.duration;
          this.currentTime = this.el.currentTime;
        }
      };
      if (this.el.readyState >= 1) {
        applySeek();
      } else {
        this.el.addEventListener('loadedmetadata', applySeek, { once: true });
      }
      return;
    }

    const dur = Number.isFinite(this.el.duration) && this.el.duration > 0 ? this.el.duration : this.duration;
    if (dur > 0) {
      this.el.currentTime = clamped * dur;
      this.currentTime = this.el.currentTime;
      this.updatePositionState();
    }
  }

  skip(): void {
    this.cancelPendingWake();
    this.isStartingPlayback = false;
    this.pausedForUserSpeech = false;
    this.currentPhase = 'idle';
    this.currentResolvedUrl = null;
    if (!this.isPlaybackDeferred() && this.queueIds.length > 0) {
      this.advanceQueueSync();
      return;
    }
    this.el.pause();
    this.isPlaying = false;
    this.currentTime = 0;
    this.setMediaPlaybackState('none');
  }

  removeFromQueue(id: string): void {
    if (this.queueIds.includes(id)) {
      this.queueIds = this.queueIds.filter((queued) => queued !== id);
      this.preloadNextInQueue();
    }
    if (this.currentMessageId === id && this.currentPhase === 'awaiting_body') {
      this.skip();
    }
  }

  cancelIfCurrent(id: string): void {
    if (
      this.currentMessageId === id &&
      (this.currentPhase === 'awaiting_body' ||
        this.currentPhase === 'intro' ||
        this.currentPhase === 'body' ||
        this.pausedForUserSpeech)
    ) {
      this.cancelPendingWake();
      this.isStartingPlayback = false;
      this.pausedForUserSpeech = false;
      this.currentPlayIsAuto = false;
      this.el.pause();
      try {
        this.el.currentTime = 0;
      } catch {
        // Ignore if media element has no active timeline
      }
      this.isPlaying = false;
      this.currentTime = 0;
      this.duration = 0;
      this.currentMessageId = null;
      this.currentPhase = 'idle';
      this.currentResolvedUrl = null;
      if (!this.isPlaybackDeferred()) {
        this.advanceQueueSync();
      } else {
        this.pendingDeferredPlayback = true;
        this.setMediaPlaybackState('none');
      }
    }
  }

  clearQueue(): void {
    this.queueIds = [];
  }

  getPendingPlaybackIds(): Set<string> {
    const ids = new Set<string>(this.queueIds);
    if (
      this.currentMessageId &&
      (this.isPlaying ||
        this.isWaking ||
        this.isStartingPlayback ||
        this.pausedForUserSpeech ||
        this.currentPhase === 'intro' ||
        this.currentPhase === 'awaiting_body')
    ) {
      ids.add(this.currentMessageId);
    }
    return ids;
  }

  preloadUrl(rawUrl: string | null | undefined): Promise<void> {
    const url = resolveAudioUrl(this.hooks.getBaseUrl(), rawUrl ?? undefined);
    if (!url || this.blobCache.has(url) || this.preloading.has(url)) {
      return Promise.resolve();
    }

    this.preloading.add(url);
    return fetch(url)
      .then((res) => {
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        return res.blob();
      })
      .then((blob) => {
        if (this.disposed) return;
        const blobUrl = URL.createObjectURL(blob);
        this.storeBlobUrl(url, blobUrl);
      })
      .catch(() => {
        // Fallback to direct URL on play if prefetch fails
      })
      .finally(() => {
        this.preloading.delete(url);
      });
  }

  preloadMessage(msg: VoiceMessage): Promise<void> {
    const tasks: Promise<void>[] = [];
    if (msg.intro_audio_url) {
      tasks.push(this.preloadUrl(msg.intro_audio_url));
    }
    if (msg.audio_url) {
      tasks.push(this.preloadUrl(msg.audio_url));
    }
    return tasks.length > 0 ? Promise.all(tasks).then(() => {}) : Promise.resolve();
  }

  destroy(): void {
    this.disposed = true;
    this.recordingHold = false;
    this.userSpeaking = false;
    this.pendingDeferredPlayback = false;
    this.pausedForUserSpeech = false;
    this.currentPlayIsAuto = false;
    this.clearHoldReleaseTimer();
    this.cancelPendingWake();
    this.isStartingPlayback = false;
    this.currentPhase = 'idle';
    this.currentResolvedUrl = null;
    this.el.pause();
    this.el.src = '';
    if (this.wakeCtx) {
      void this.wakeCtx.close().catch(() => {});
      this.wakeCtx = null;
    }
    for (const url of this.blobCache.values()) {
      URL.revokeObjectURL(url);
    }
    this.blobCache.clear();
    this.preloading.clear();
    this.failedBodyErrors = {};
    this.setMediaPlaybackState('none');
  }

  private startIncomingSync(msg: VoiceMessage, focusCard: boolean): void {
    this.currentPlayIsAuto = true;
    this.pausedForUserSpeech = false;
    if (this.queueIds.includes(msg.id)) {
      this.queueIds = this.queueIds.filter((id) => id !== msg.id);
    }

    const introSrc = this.resolvePlayableSrc(msg.intro_audio_url);
    if (introSrc) {
      this.error = null;
      this.currentMessageId = msg.id;
      this.currentPhase = 'intro';
      this.currentResolvedUrl = introSrc.resolvedUrl;
      this.currentTime = 0;
      this.duration = msg.intro_duration_ms ? msg.intro_duration_ms / 1000 : 0;

      if (focusCard) {
        this.hooks.onAutoFocusMessage(msg.id);
      }

      this.setElementSrc(introSrc.src);
      this.updateMediaSessionMetadata(msg);
      this.playElement();

      // Cache session intro so future messages from this session reuse it instantaneously
      if (!this.blobCache.has(introSrc.resolvedUrl)) {
        void this.preloadUrl(msg.intro_audio_url);
      }
      // If body audio is already present, preload it immediately before intro finishes
      if (msg.audio_url) {
        void this.preloadUrl(msg.audio_url);
      }
      this.preloadNextInQueue();
      return;
    }

    const bodySrc = this.resolvePlayableSrc(msg.audio_url);
    if (bodySrc) {
      this.startBodyPlaybackSync(msg, focusCard, bodySrc);
      return;
    }

    // Intro disabled and body still synthesizing: wait for message_audio_ready
    this.cancelPendingWake();
    this.isStartingPlayback = false;
    this.el.pause();
    this.isPlaying = false;
    this.error = null;
    this.currentMessageId = msg.id;
    this.currentPhase = 'awaiting_body';
    this.currentResolvedUrl = null;
    this.currentTime = 0;
    this.duration = 0;

    if (focusCard) {
      this.hooks.onAutoFocusMessage(msg.id);
    }

    this.updateMediaSessionMetadata(msg);
    this.preloadNextInQueue();
  }

  private startBodyPlaybackSync(
    msg: VoiceMessage,
    focusCard: boolean,
    preResolved?: { resolvedUrl: string; src: string },
    skipWake = false,
  ): void {
    const resolved = preResolved ?? this.resolvePlayableSrc(msg.audio_url);
    if (!resolved) return;

    // Remove from pending queue if manually selected
    if (this.queueIds.includes(msg.id)) {
      this.queueIds = this.queueIds.filter((id) => id !== msg.id);
    }

    this.error = null;
    this.currentMessageId = msg.id;
    this.currentPhase = 'body';
    this.currentResolvedUrl = resolved.resolvedUrl;
    this.currentTime = 0;
    this.duration = msg.duration_ms ? msg.duration_ms / 1000 : 0;

    if (focusCard) {
      this.hooks.onAutoFocusMessage(msg.id);
    }

    this.setElementSrc(resolved.src);
    this.updateMediaSessionMetadata(msg);
    if (skipWake) {
      this.cancelPendingWake();
      this.playElementNow();
    } else {
      this.playElement();
    }

    // Preload the next queued clip right away so transition inside `ended` is instant
    this.preloadNextInQueue();
  }

  private advanceQueueSync(): void {
    while (this.queueIds.length > 0) {
      const [nextId, ...rest] = this.queueIds;
      this.queueIds = rest;
      const nextMsg = this.hooks.getMessage(nextId);
      if (!nextMsg || nextMsg.status !== 'waiting') continue;
      if (!nextMsg.intro_audio_url && !nextMsg.audio_url && this.failedBodyErrors[nextMsg.id]) {
        continue;
      }
      this.startIncomingSync(nextMsg, true);
      return;
    }
    this.setMediaPlaybackState('none');
  }

  private resolvePlayableSrc(
    rawUrl: string | null | undefined,
  ): { resolvedUrl: string; src: string } | null {
    const resolvedUrl = resolveAudioUrl(this.hooks.getBaseUrl(), rawUrl ?? undefined);
    if (!resolvedUrl) return null;
    const cached = this.blobCache.get(resolvedUrl);
    if (cached) {
      // Refresh LRU position so shared session intros stay hot in cache
      this.blobCache.delete(resolvedUrl);
      this.blobCache.set(resolvedUrl, cached);
      return { resolvedUrl, src: cached };
    }
    return { resolvedUrl, src: resolvedUrl };
  }

  private recordBodyError(id: string, message: string): void {
    const next = { ...this.failedBodyErrors, [id]: message };
    const keys = Object.keys(next);
    if (keys.length > MAX_FAILED_ERRORS) {
      delete next[keys[0]];
    }
    this.failedBodyErrors = next;
  }

  private clearBodyError(id: string): void {
    if (!(id in this.failedBodyErrors)) return;
    const next = { ...this.failedBodyErrors };
    delete next[id];
    this.failedBodyErrors = next;
  }

  private preloadNextInQueue(): void {
    const nextId = this.queueIds[0];
    if (!nextId) return;
    const msg = this.hooks.getMessage(nextId);
    if (msg) {
      void this.preloadMessage(msg);
    }
  }

  private syncPlaybackRateFromHook(): void {
    const hookRate = this.hooks.getPlaybackRate?.();
    if (hookRate !== undefined && hookRate !== this.lastHookPlaybackRate) {
      this.lastHookPlaybackRate = hookRate;
      this.playbackRate = hookRate;
    }
  }

  private setElementSrc(src: string): void {
    this.syncPlaybackRateFromHook();
    this.el.defaultPlaybackRate = this.playbackRate;
    this.el.src = src;
    this.el.currentTime = 0;
    this.applyPlaybackRate();
  }

  private applyPlaybackRate(): void {
    this.syncPlaybackRateFromHook();
    this.el.defaultPlaybackRate = this.playbackRate;
    this.el.playbackRate = this.playbackRate;
    this.el.preservesPitch = true;
    const webkitEl = this.el as HTMLAudioElement & { webkitPreservesPitch?: boolean };
    if ('webkitPreservesPitch' in webkitEl) {
      webkitEl.webkitPreservesPitch = true;
    }
  }

  private clampVolume(vol: number): number {
    if (!Number.isFinite(vol)) return DEFAULT_VOLUME;
    return Math.max(0, Math.min(1, vol));
  }

  private isUserSpeakingActive(): boolean {
    return this.userSpeaking || Boolean(this.hooks.isUserSpeaking?.());
  }

  private isPlaybackDeferred(): boolean {
    return this.recordingHold || this.isUserSpeakingActive();
  }

  private scheduleDeferredDrain(): void {
    this.clearHoldReleaseTimer();
    this.holdReleaseTimer = window.setTimeout(() => {
      this.holdReleaseTimer = null;
      this.drainDeferredPlayback();
    }, 250);
  }

  private drainDeferredPlayback(): void {
    if (
      this.disposed ||
      this.isPlaybackDeferred() ||
      this.isPlaying ||
      this.isWaking ||
      this.isStartingPlayback
    ) {
      return;
    }

    this.pendingDeferredPlayback = false;

    if (this.pausedForUserSpeech && this.currentMessageId) {
      this.pausedForUserSpeech = false;
      const msg = this.hooks.getMessage(this.currentMessageId);
      const eligible = Boolean(msg && (!this.currentPlayIsAuto || msg.status === 'waiting'));
      if (!eligible) {
        this.currentMessageId = null;
        this.currentPhase = 'idle';
        this.currentResolvedUrl = null;
        this.currentTime = 0;
        this.duration = 0;
      } else if (this.currentPhase === 'body' && this.el.src) {
        const nextTime = Math.max(0, (this.el.currentTime || 0) - 0.7);
        this.el.currentTime = nextTime;
        this.currentTime = nextTime;
        this.playElement();
        return;
      }
      // If currentPhase === 'awaiting_body', fall through to the awaiting_body resume path below
    }

    if (this.currentMessageId && this.currentPhase === 'awaiting_body') {
      const msg = this.hooks.getMessage(this.currentMessageId);
      if (msg && msg.status === 'waiting') {
        if (msg.audio_url) {
          this.startBodyPlaybackSync(msg, false);
          return;
        }
        if (!this.failedBodyErrors[msg.id]) {
          return;
        }
      }
      this.currentPhase = 'idle';
      this.currentResolvedUrl = null;
      this.currentTime = 0;
      this.duration = 0;
    }

    if (this.queueIds.length > 0) {
      this.advanceQueueSync();
    }
  }

  private clearHoldReleaseTimer(): void {
    if (this.holdReleaseTimer !== null) {
      window.clearTimeout(this.holdReleaseTimer);
      this.holdReleaseTimer = null;
    }
  }

  private playElement(): void {
    if (this.recordingHold) return;
    this.cancelPendingWake();
    const seq = this.playSeq;
    const wakeMs = this.resolveWakeDelayMs();
    if (wakeMs <= 0) {
      this.playElementNow();
      return;
    }
    this.isWaking = true;
    void this.wakeSpeakerIfNeeded(wakeMs, seq).then((proceed) => {
      if (!proceed || seq !== this.playSeq || this.recordingHold) return;
      this.isWaking = false;
      this.playElementNow();
    });
  }

  private playElementNow(): void {
    if (this.recordingHold) return;
    this.isStartingPlayback = true;
    this.el.volume = this.volume;
    this.applyPlaybackRate();
    const promise = this.el.play();
    if (promise && typeof promise.then === 'function') {
      promise.then(
        () => {
          if (!this.disposed) {
            this.applyPlaybackRate();
          }
        },
        (err: unknown) => {
          this.isPlaying = false;
          this.isStartingPlayback = false;
          const name = err instanceof DOMException ? err.name : '';
          if (name === 'NotAllowedError') {
            this.autoplayBlocked = true;
            this.error = null;
          } else if (name !== 'AbortError') {
            this.error = 'Playback failed.';
          }
        },
      );
    } else {
      this.isStartingPlayback = false;
    }
  }

  private resolveWakeDelayMs(): number {
    const wakeMs = this.hooks.getBluetoothWakeMs?.() ?? 0;
    if (wakeMs <= 0) return 0;
    if (this.lastAudioEndedAt > 0 && performance.now() - this.lastAudioEndedAt < 4000) {
      return 0;
    }
    return wakeMs;
  }

  private cancelPendingWake(): void {
    this.playSeq += 1;
    this.isWaking = false;
    if (this.wakeTimer !== null) {
      window.clearTimeout(this.wakeTimer);
      this.wakeTimer = null;
    }
    if (this.wakeResolve) {
      const resolve = this.wakeResolve;
      this.wakeResolve = null;
      resolve();
    }
  }

  private async wakeSpeakerIfNeeded(wakeMs: number, seq: number): Promise<boolean> {
    if (wakeMs <= 0) return true;
    try {
      const AudioCtx =
        typeof window !== 'undefined'
          ? window.AudioContext ??
            (window as Window & { webkitAudioContext?: typeof AudioContext }).webkitAudioContext
          : undefined;
      if (AudioCtx) {
        if (!this.wakeCtx || this.wakeCtx.state === 'closed') {
          this.wakeCtx = new AudioCtx();
        }
        const ctx = this.wakeCtx;
        if (ctx.state === 'suspended') {
          // Non-blocking: suspended AudioContext without a user gesture must never stall playback
          void ctx.resume().catch(() => {});
        }
        const pulseSec = Math.min(120, wakeMs) / 1000;
        const now = ctx.currentTime;
        const osc = ctx.createOscillator();
        const gain = ctx.createGain();
        osc.type = 'sine';
        osc.frequency.setValueAtTime(40, now);
        gain.gain.setValueAtTime(0, now);
        gain.gain.linearRampToValueAtTime(0.004, now + pulseSec * 0.25);
        gain.gain.setValueAtTime(0.004, now + pulseSec * 0.75);
        gain.gain.linearRampToValueAtTime(0, now + pulseSec);
        osc.connect(gain);
        gain.connect(ctx.destination);
        osc.onended = () => {
          osc.disconnect();
          gain.disconnect();
        };
        osc.start(now);
        osc.stop(now + pulseSec + 0.01);
      }
    } catch {
      // Never block normal playback if Web Audio is unavailable or restricted
    }

    if (seq !== this.playSeq) return false;

    await new Promise<void>((resolve) => {
      this.wakeResolve = resolve;
      this.wakeTimer = window.setTimeout(() => {
        this.wakeTimer = null;
        this.wakeResolve = null;
        resolve();
      }, wakeMs);
    });

    return seq === this.playSeq;
  }

  private storeBlobUrl(resolvedUrl: string, blobUrl: string): void {
    const existing = this.blobCache.get(resolvedUrl);
    if (existing) {
      URL.revokeObjectURL(existing);
      this.blobCache.delete(resolvedUrl);
    }
    this.blobCache.set(resolvedUrl, blobUrl);

    if (this.blobCache.size > MAX_BLOB_CACHE) {
      const protectedUrls = this.getProtectedBlobUrls();
      for (const [key, url] of this.blobCache) {
        if (this.blobCache.size <= MAX_BLOB_CACHE) break;
        if (protectedUrls.has(key)) continue;
        URL.revokeObjectURL(url);
        this.blobCache.delete(key);
      }
    }
  }

  private getProtectedBlobUrls(): Set<string> {
    const protectedUrls = new Set<string>();
    if (this.currentResolvedUrl) {
      protectedUrls.add(this.currentResolvedUrl);
    }
    const base = this.hooks.getBaseUrl();
    const addMsgUrls = (id: string | null | undefined) => {
      if (!id) return;
      const msg = this.hooks.getMessage(id);
      if (!msg) return;
      const introUrl = resolveAudioUrl(base, msg.intro_audio_url ?? undefined);
      if (introUrl) protectedUrls.add(introUrl);
      const bodyUrl = resolveAudioUrl(base, msg.audio_url ?? undefined);
      if (bodyUrl) protectedUrls.add(bodyUrl);
    };
    addMsgUrls(this.currentMessageId);
    addMsgUrls(this.queueIds[0]);
    return protectedUrls;
  }

  private registerMediaSessionHandlers(): void {
    if (typeof navigator === 'undefined' || !('mediaSession' in navigator)) return;
    const ms = navigator.mediaSession;
    const safeHandler = (action: MediaSessionAction, fn: MediaSessionActionHandler) => {
      try {
        ms.setActionHandler(action, fn);
      } catch {
        // Action unsupported in this browser
      }
    };

    safeHandler('play', () => {
      if (this.currentMessageId) {
        if (this.currentPhase === 'awaiting_body') {
          const current = this.hooks.getMessage(this.currentMessageId);
          if (current?.audio_url) {
            this.startBodyPlaybackSync(current, false);
          }
          return;
        }
        if (this.el.src) {
          this.playElement();
          return;
        }
      }
      const selected = this.hooks.getSelectedMessage();
      if (selected?.audio_url) {
        this.startBodyPlaybackSync(selected, false);
      }
    });

    safeHandler('pause', () => {
      this.pause();
    });

    safeHandler('stop', () => {
      this.stop();
    });

    safeHandler('nexttrack', () => {
      this.skip();
    });

    safeHandler('previoustrack', () => {
      this.replay();
    });
  }

  private updateMediaSessionMetadata(msg: VoiceMessage): void {
    if (
      typeof navigator === 'undefined' ||
      !('mediaSession' in navigator) ||
      typeof MediaMetadata === 'undefined'
    ) {
      return;
    }
    try {
      navigator.mediaSession.metadata = new MediaMetadata({
        title: `${msg.agent_peer} — ${msg.project}`,
        artist: `${msg.host} (${msg.voice_id})`,
        album: 'VoxLoop',
        artwork: [
          {
            src: new URL('./icon.svg', window.location.href).href,
            sizes: '128x128',
            type: 'image/svg+xml',
          },
        ],
      });
    } catch {
      // Ignore MediaMetadata errors on older browsers
    }
  }

  private setMediaPlaybackState(state: MediaSessionPlaybackState): void {
    if (typeof navigator === 'undefined' || !('mediaSession' in navigator)) return;
    try {
      navigator.mediaSession.playbackState = state;
    } catch {
      // Ignore
    }
  }

  private updatePositionState(): void {
    if (
      typeof navigator === 'undefined' ||
      !('mediaSession' in navigator) ||
      typeof navigator.mediaSession.setPositionState !== 'function'
    ) {
      return;
    }
    if (!Number.isFinite(this.duration) || this.duration <= 0) return;
    try {
      navigator.mediaSession.setPositionState({
        duration: this.duration,
        playbackRate: this.playbackRate,
        position: Math.max(0, Math.min(this.duration, this.currentTime)),
      });
    } catch {
      // Ignore invalid position state
    }
  }
}
