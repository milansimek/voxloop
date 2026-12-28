import { matchDispatchTarget, transcribeAudio } from './api';
import {
  cancelNativeRecording,
  hasNativeAudioCapture,
  isNativeAndroidShell,
  isTauri,
  setNativeAndroidWebMicActive,
  startNativeRecording,
  stopNativeRecording,
  subscribeNativeAudioLevel,
} from './tauri';
import {
  DEFAULT_PREVIEW_SECS,
  isAutoPinSupersededBySticky,
  isNotifyFreshForAutoReply,
  shouldStickyOverrideNotify,
  type ComposerMode,
  type DispatchCandidate,
  type DispatchMatchResponse,
  type LockedReplyMessageSnapshot,
  type MessageStatus,
  type PreviewSecs,
  type ReplyVia,
  type RoutableSession,
  type StickyTarget,
  type VoiceCaptureSnapshot,
} from './types';
import { encodeMonoWav16k } from './vad.svelte';
import {
  formatSwitchChatMatchQuery,
  isBareSessionAddress,
  isPotentialBareSessionAddress,
  isUnpinVoiceCommand,
  parseSwitchChatCommand,
  resolveMatchedSwitchSession,
} from './voiceCommands';

export type PttPhase = 'idle' | 'recording' | 'transcribing' | 'matching' | 'preview';

function computeMessageAgeSecs(createdAt: string, nowMs = Date.now()): number | null {
  const ts = Date.parse(createdAt);
  if (Number.isNaN(ts)) return null;
  return Math.max(0, Math.floor((nowMs - ts) / 1000));
}

export function formatMatchReason(
  res: DispatchMatchResponse | null,
  selectedTarget: RoutableSession | null,
): string | null {
  if (!res || !selectedTarget) return null;
  if (res.matched && res.matched.session.peer === selectedTarget.peer) {
    const reason = res.matched.reason?.trim() || res.routed_by?.trim();
    return reason ? reason.replace(/_/g, ' ') : null;
  }
  const cand = res.candidates?.find((c) => c.session.peer === selectedTarget.peer);
  if (cand?.reason?.trim()) {
    return cand.reason.trim().replace(/_/g, ' ');
  }
  return null;
}

const HOLD_THRESHOLD_MS = 260;
const MIN_AUDIO_MS = 180;
const MIN_AUDIO_BYTES = 600;
const RESTART_COOLDOWN_MS = 180;
const NATIVE_ANDROID_MIC_SETTLE_MS = 80;
const GET_USER_MEDIA_TIMEOUT_MS = 6000;
const RECORDER_STOP_TIMEOUT_MS = 2500;
const VU_INTERVAL_MS = 40;
const IDLE_VU = [0.16, 0.16, 0.16, 0.16, 0.16];

export interface PttControllerHooks {
  getBaseUrl: () => string;
  getPreviewSecs: () => PreviewSecs;
  getStripFillers: () => boolean;
  getVerifySpeaker?: () => boolean;
  captureVoiceTarget: () => VoiceCaptureSnapshot;
  canCommitReply: (target: LockedReplyMessageSnapshot | null) => boolean;
  getLockedReplyStatus?: (target: LockedReplyMessageSnapshot | null) => MessageStatus | null;
  onNotice?: (text: string, tone?: 'info' | 'ok' | 'error') => void;
  getSessions: () => RoutableSession[];
  refreshSessions: () => Promise<RoutableSession[]>;
  hasPendingAttachments?: () => boolean;
  canRecord: () => boolean;
  onBeforeRecord: () => void;
  onCommitReply: (
    text: string,
    via: ReplyVia,
    target: LockedReplyMessageSnapshot | null,
  ) => Promise<boolean>;
  onCommitDispatch: (
    target: RoutableSession,
    text: string,
    opts?: { routingNote?: string },
  ) => Promise<boolean>;
  onSwitchChat?: (session: RoutableSession) => void;
  onUnpinSession?: () => void;
}

function pickRecorderMime(): { mimeType: string; ext: string } {
  if (typeof MediaRecorder === 'undefined') {
    return { mimeType: '', ext: 'webm' };
  }
  const candidates: Array<{ mimeType: string; ext: string }> = [
    { mimeType: 'audio/webm;codecs=opus', ext: 'webm' },
    { mimeType: 'audio/ogg;codecs=opus', ext: 'ogg' },
    { mimeType: 'audio/webm', ext: 'webm' },
    { mimeType: 'audio/mp4', ext: 'm4a' },
  ];
  for (const c of candidates) {
    if (MediaRecorder.isTypeSupported(c.mimeType)) {
      return c;
    }
  }
  return { mimeType: '', ext: 'webm' };
}

export class PttController {
  phase = $state<PttPhase>('idle');
  vuBars = $state<number[]>([...IDLE_VU]);
  recordingMs = $state(0);
  toggleLocked = $state(false);

  previewMode = $state<ComposerMode>('reply');
  previewText = $state('');
  previewPaused = $state(false);
  previewRemainingMs = $state(0);
  previewTotalMs = $state(0);
  lockedCapture = $state<VoiceCaptureSnapshot | null>(null);
  dispatchMatch = $state<DispatchMatchResponse | null>(null);
  dispatchCandidates = $state<DispatchCandidate[]>([]);
  selectedTarget = $state<RoutableSession | null>(null);
  addressPhrase = $state<string | null>(null);
  autoRoutedFromNotify = $state(false);
  routedBySticky = $state(false);
  overrideSourcePeer = $state<string | null>(null);
  originalTranscript = $state('');
  lastInferenceMs = $state<number | null>(null);
  lastDetectedLang = $state<string | null>(null);
  submitting = $state(false);
  error = $state<string | null>(null);

  private hooks: PttControllerHooks;
  private recordingMode: ComposerMode = 'reply';
  private recorder: MediaRecorder | null = null;
  private stream: MediaStream | null = null;
  private audioCtx: AudioContext | null = null;
  private analyser: AnalyserNode | null = null;
  private pcmNode: ScriptProcessorNode | null = null;
  private pcmMuteGain: GainNode | null = null;
  private pcmChunks: Float32Array[] = [];
  private pcmSampleRate = 48000;
  private usingPcmFallback = false;
  private usingNativeCapture = false;
  private nativeWebMicClaimed = false;
  private nativeWebMicOwnerAttempt = 0;
  private nativeAudioSupported: boolean | null = null;
  private unlistenNativeLevel: (() => void) | null = null;
  private nativeLevelListenerPromise: Promise<void> | null = null;
  private nativeClosingPromise: Promise<void> | null = null;
  private recorderStopTimer: number | null = null;
  private stoppingRecorder = false;
  private vuTimerId: number | null = null;
  private wakeLock: WakeLockSentinel | null = null;
  private chunks: Blob[] = [];
  private recordStartedAt = 0;
  private pressStartedAt = 0;
  private recordExt = 'webm';
  private recordMime = 'audio/webm;codecs=opus';
  private discardRecording = false;
  private countdownTimer: number | null = null;
  private lastTickAt = 0;
  private recClockTimer: number | null = null;
  private closingPromise: Promise<void> | null = null;
  private lastStopAt = 0;
  private startingRecording = $state(false);
  private externalHeld = false;
  private startingExternal = false;
  private pendingStop = false;
  private pendingCancel = false;
  private startAttemptId = 0;

  constructor(hooks: PttControllerHooks) {
    this.hooks = hooks;
  }

  get isStartingRecording(): boolean {
    return this.startingRecording;
  }

  get isRecording(): boolean {
    return this.phase === 'recording' || this.startingRecording;
  }

  get previewProgress(): number {
    if (this.previewTotalMs <= 0) return 0;
    return Math.max(0, Math.min(1, this.previewRemainingMs / this.previewTotalMs));
  }

  async onPointerDown(event: PointerEvent): Promise<void> {
    if (event.button !== 0 && event.pointerType === 'mouse') return;
    if (!this.hooks.canRecord()) return;

    const target = event.currentTarget as HTMLElement | null;
    if (target && typeof target.setPointerCapture === 'function') {
      try {
        target.setPointerCapture(event.pointerId);
      } catch {
        // Ignore capture failures
      }
    }

    if (this.phase === 'recording') {
      // Second tap in toggle-locked mode stops recording
      if (this.toggleLocked) {
        this.stopRecording(false);
      }
      return;
    }

    if (this.phase === 'transcribing' || this.phase === 'matching' || this.stoppingRecorder) return;

    if (this.phase === 'preview') {
      this.cancelPreview();
    }

    this.pressStartedAt = performance.now();
    this.toggleLocked = false;
    this.pendingStop = false;
    this.pendingCancel = false;
    await this.startRecording();
    if (this.pendingCancel && (this.phase as PttPhase) === 'recording') {
      this.stopRecording(true);
    } else if (this.pendingStop && !this.toggleLocked && (this.phase as PttPhase) === 'recording') {
      this.stopRecording(false);
    }
  }

  onPointerUp(): void {
    if (this.stoppingRecorder) return;
    if (this.startingRecording && this.phase !== 'recording') {
      const heldMs = performance.now() - this.pressStartedAt;
      if (heldMs < HOLD_THRESHOLD_MS) {
        this.toggleLocked = true;
      } else {
        this.pendingStop = true;
      }
      return;
    }
    if (this.phase !== 'recording') return;
    if (this.toggleLocked) return;

    const heldMs = performance.now() - this.pressStartedAt;
    if (heldMs < HOLD_THRESHOLD_MS) {
      // Quick click/tap switches into hands-free toggle recording mode
      this.toggleLocked = true;
      return;
    }

    this.stopRecording(false);
  }

  onPointerCancel(): void {
    if (this.stoppingRecorder) return;
    if (this.startingRecording && !this.toggleLocked) {
      this.pendingStop = true;
      return;
    }
    if (this.phase !== 'recording') return;
    if (!this.toggleLocked) {
      this.stopRecording(false);
    }
  }

  async startExternal(): Promise<void> {
    if (!this.hooks.canRecord()) return;
    if (
      this.startingExternal ||
      this.startingRecording ||
      this.stoppingRecorder ||
      this.phase === 'recording' ||
      this.phase === 'transcribing' ||
      this.phase === 'matching'
    ) {
      return;
    }
    if (this.lastStopAt > 0 && performance.now() - this.lastStopAt < RESTART_COOLDOWN_MS) {
      return;
    }
    if (this.phase === 'preview') {
      this.cancelPreview();
    }
    this.toggleLocked = false;
    this.externalHeld = true;
    this.pendingStop = false;
    this.pendingCancel = false;
    this.startingExternal = true;
    try {
      await this.startRecording();
    } finally {
      this.startingExternal = false;
    }
    // If key was released or cancelled while getUserMedia was still opening, finish cleanly right away.
    if (this.pendingCancel && (this.phase as PttPhase) === 'recording') {
      this.stopRecording(true);
    } else if ((!this.externalHeld || this.pendingStop) && (this.phase as PttPhase) === 'recording') {
      this.stopRecording(false);
    }
  }

  stopExternal(): void {
    this.externalHeld = false;
    this.pendingStop = true;
    if (this.stoppingRecorder) return;
    if (this.phase === 'recording') {
      this.stopRecording(false);
      return;
    }
    if (this.startingRecording) {
      // Abort in-flight mic startup immediately so the HUD never stays stuck on "Listening".
      this.startAttemptId += 1;
      this.startingRecording = false;
      this.startingExternal = false;
      this.lockedCapture = null;
      if (this.nativeAudioSupported) {
        void cancelNativeRecording();
      }
    }
  }

  cancelRecording(): void {
    this.externalHeld = false;
    this.pendingCancel = true;
    this.pendingStop = false;
    if (this.phase === 'recording' || this.stoppingRecorder) {
      this.stopRecording(true);
      return;
    }
    if (this.startingRecording) {
      this.startAttemptId += 1;
      this.startingRecording = false;
      this.startingExternal = false;
      this.lockedCapture = null;
      this.error = null;
      if (this.nativeAudioSupported) {
        void cancelNativeRecording();
      }
    }
  }

  pausePreview(): void {
    if (this.phase !== 'preview') return;
    this.previewPaused = true;
    this.clearCountdownTimer();
  }

  updatePreviewText(next: string): void {
    this.previewText = next;
    this.pausePreview();
  }

  selectDispatchTarget(session: RoutableSession): void {
    this.selectedTarget = session;
    this.routedBySticky = false;
    this.error = null;
    this.pausePreview();
  }

  switchBackToReply(): void {
    if (this.phase !== 'preview' || !this.autoRoutedFromNotify) return;
    const restored = this.originalTranscript || this.previewText;
    this.previewMode = 'reply';
    this.previewText = restored;
    this.clearDispatchState();
    this.error = null;
    this.pausePreview();
  }

  async checkNotifyTextOverride(
    text: string,
    lockedReply: LockedReplyMessageSnapshot,
  ): Promise<boolean> {
    const trimmed = text.trim();
    if (!trimmed) return false;
    if (this.hooks.captureVoiceTarget().hardPinnedSession) {
      return false;
    }
    if (this.phase === 'recording' || this.phase === 'transcribing' || this.phase === 'matching') {
      return false;
    }
    if (this.phase === 'preview') {
      this.cancelPreview();
    }
    this.lastInferenceMs = null;
    this.lastDetectedLang = null;
    this.lockedCapture = {
      composerMode: 'reply',
      replyMessage: lockedReply,
      hardPinnedSession: null,
      pinnedDispatchTarget: null,
      stickyTarget: null,
      stickySession: null,
      capturedAt: Date.now(),
    };
    const override = await this.tryReplySmartOverride(
      trimmed,
      lockedReply,
      null,
      null,
      false,
      false,
      this.lockedCapture.capturedAt,
    );
    if (!override.handled) {
      this.lockedCapture = null;
      this.phase = 'idle';
      return false;
    }
    return true;
  }

  async previewTextDispatch(text: string): Promise<boolean> {
    const trimmed = text.trim();
    if (!trimmed) return false;
    if (this.phase === 'recording' || this.phase === 'transcribing' || this.phase === 'matching') {
      return false;
    }
    if (this.phase === 'preview') {
      this.cancelPreview();
    }
    this.lastInferenceMs = null;
    this.lastDetectedLang = null;
    const snapshot = this.hooks.captureVoiceTarget();
    const dispatchSnapshot: VoiceCaptureSnapshot = {
      ...snapshot,
      composerMode: 'dispatch',
      replyMessage: null,
    };
    this.lockedCapture = dispatchSnapshot;
    await this.resolveDispatchPreview(trimmed, false, dispatchSnapshot);
    if ((this.phase as PttPhase) !== 'preview') {
      this.lockedCapture = null;
    }
    return this.phase === 'preview';
  }

  cancelPreview(): void {
    this.clearCountdownTimer();
    this.previewText = '';
    this.previewPaused = false;
    this.previewRemainingMs = 0;
    this.previewTotalMs = 0;
    this.lockedCapture = null;
    this.clearDispatchState();
    this.error = null;
    if (this.phase === 'preview') {
      this.phase = 'idle';
    }
  }

  async commitPreview(): Promise<void> {
    if (this.phase !== 'preview' || this.submitting) return;
    const text = this.previewText.trim();
    const hasAttachments = this.hooks.hasPendingAttachments?.() ?? false;
    if (!text && !hasAttachments) {
      this.cancelPreview();
      return;
    }

    if (this.previewMode === 'dispatch' && !this.selectedTarget) {
      this.error = 'Choose a target agent session first.';
      this.pausePreview();
      return;
    }

    const lockedReply = this.lockedCapture?.replyMessage ?? null;
    if (this.previewMode === 'reply' && !this.hooks.canCommitReply(lockedReply)) {
      if (lockedReply && this.hooks.getLockedReplyStatus?.(lockedReply) === 'replied') {
        this.cancelPreview();
        this.hooks.onNotice?.('Answered on another device.', 'info');
        return;
      }
      await this.fallbackReplyToDispatchPreview(
        text,
        this.lockedCapture,
        'Original card was already resolved — ready to send as follow-up.',
      );
      return;
    }

    this.clearCountdownTimer();
    this.submitting = true;
    this.error = null;
    try {
      const routingNote =
        this.previewMode === 'dispatch'
          ? this.routedBySticky
            ? '5m lock'
            : this.autoRoutedFromNotify
              ? (formatMatchReason(this.dispatchMatch, this.selectedTarget) ?? 'explicit address')
              : undefined
          : undefined;
      const ok =
        this.previewMode === 'dispatch' && this.selectedTarget
          ? await this.hooks.onCommitDispatch(
              this.selectedTarget,
              text,
              routingNote ? { routingNote } : undefined,
            )
          : await this.hooks.onCommitReply(text, 'voice', lockedReply);
      if (ok) {
        this.previewText = '';
        this.previewPaused = false;
        this.previewRemainingMs = 0;
        this.previewTotalMs = 0;
        this.lockedCapture = null;
        this.clearDispatchState();
        this.phase = 'idle';
      } else {
        this.previewPaused = true;
      }
    } finally {
      this.submitting = false;
    }
  }

  async convertReplyPreviewToDispatch(
    notice = 'Original card was already resolved — ready to send as follow-up.',
  ): Promise<void> {
    if (this.phase !== 'preview' || this.previewMode !== 'reply') return;
    const text = this.previewText.trim();
    if (!text) {
      this.cancelPreview();
      return;
    }
    await this.fallbackReplyToDispatchPreview(text, this.lockedCapture, notice);
  }

  destroy(): void {
    this.clearCountdownTimer();
    this.clearRecorderStopTimer();
    this.stopRecording(true);
    this.lockedCapture = null;
    this.unlistenNativeLevel?.();
    this.unlistenNativeLevel = null;
    this.nativeLevelListenerPromise = null;
  }

  private async ensureNativeAudioSupport(): Promise<boolean> {
    if (this.nativeAudioSupported !== null) {
      return this.nativeAudioSupported;
    }
    if (!isTauri()) {
      this.nativeAudioSupported = false;
      return false;
    }
    this.nativeAudioSupported = await hasNativeAudioCapture();
    return this.nativeAudioSupported;
  }

  private async ensureNativeLevelListener(): Promise<void> {
    if (this.unlistenNativeLevel) return;
    if (!this.nativeLevelListenerPromise) {
      this.nativeLevelListenerPromise = subscribeNativeAudioLevel((level) => {
        if (!this.usingNativeCapture || this.phase !== 'recording') return;
        if (level.vuBars.length > 0) {
          this.vuBars = level.vuBars;
        }
        if (Number.isFinite(level.elapsedMs) && level.elapsedMs >= 0) {
          this.recordingMs = level.elapsedMs;
        }
      }).then((fn) => {
        this.unlistenNativeLevel = fn;
      });
    }
    await this.nativeLevelListenerPromise;
  }

  private claimNativeAndroidWebMic(attemptId: number): void {
    this.nativeWebMicOwnerAttempt = attemptId;
    if (this.nativeWebMicClaimed) return;
    this.nativeWebMicClaimed = true;
    setNativeAndroidWebMicActive(true);
  }

  private releaseNativeAndroidWebMic(attemptId?: number): void {
    if (!this.nativeWebMicClaimed) return;
    if (attemptId !== undefined && this.nativeWebMicOwnerAttempt !== attemptId) {
      return;
    }
    this.nativeWebMicClaimed = false;
    this.nativeWebMicOwnerAttempt = 0;
    setNativeAndroidWebMicActive(false);
  }

  private clearRecorderStopTimer(): void {
    if (this.recorderStopTimer !== null) {
      window.clearTimeout(this.recorderStopTimer);
      this.recorderStopTimer = null;
    }
  }

  private requestMicStream(): Promise<MediaStream> {
    return new Promise<MediaStream>((resolve, reject) => {
      let settled = false;
      const timer = window.setTimeout(() => {
        if (settled) return;
        settled = true;
        reject(
          new Error(
            'Microphone did not respond. Open VoxLoop and check microphone permissions.',
          ),
        );
      }, GET_USER_MEDIA_TIMEOUT_MS);

      navigator.mediaDevices
        .getUserMedia({
          audio: {
            echoCancellation: true,
            noiseSuppression: true,
            autoGainControl: true,
          },
        })
        .then(
          (stream) => {
            window.clearTimeout(timer);
            if (settled) {
              for (const track of stream.getTracks()) {
                track.stop();
              }
              return;
            }
            settled = true;
            resolve(stream);
          },
          (err) => {
            window.clearTimeout(timer);
            if (settled) return;
            settled = true;
            reject(err);
          },
        );
    });
  }

  private async startRecording(): Promise<void> {
    if (this.startingRecording) return;
    const attemptId = ++this.startAttemptId;
    this.startingRecording = true;
    this.stoppingRecorder = false;
    this.error = null;
    this.recordingMs = 0;
    this.vuBars = [...IDLE_VU];
    // Lock the reply/dispatch target synchronously at recording start before any async mic setup.
    const snapshot = this.hooks.captureVoiceTarget();
    this.lockedCapture = snapshot;
    this.recordingMode = snapshot.composerMode;
    this.hooks.onBeforeRecord();

    const useNative = await this.ensureNativeAudioSupport();
    if (
      attemptId !== this.startAttemptId ||
      this.pendingCancel ||
      this.pendingStop ||
      (this.startingExternal && !this.externalHeld)
    ) {
      if (attemptId === this.startAttemptId) {
        this.startingRecording = false;
        this.lockedCapture = null;
      }
      return;
    }

    if (useNative) {
      try {
        if (this.nativeClosingPromise) {
          await this.nativeClosingPromise;
        }
        if (
          attemptId !== this.startAttemptId ||
          this.pendingCancel ||
          this.pendingStop ||
          (this.startingExternal && !this.externalHeld)
        ) {
          return;
        }

        await this.ensureNativeLevelListener();
        await startNativeRecording();

        if (
          attemptId !== this.startAttemptId ||
          this.pendingCancel ||
          this.pendingStop ||
          (this.startingExternal && !this.externalHeld)
        ) {
          void cancelNativeRecording();
          return;
        }

        this.usingNativeCapture = true;
        this.usingPcmFallback = false;
        this.recorder = null;
        this.discardRecording = false;
        this.recordMime = 'audio/wav';
        this.recordExt = 'wav';
        this.recordStartedAt = performance.now();
        this.recordingMs = 0;
        this.phase = 'recording';
        this.startRecordingClock();
        void this.acquireWakeLock();
      } catch (err) {
        if (attemptId !== this.startAttemptId || this.pendingCancel) {
          return;
        }
        this.usingNativeCapture = false;
        this.lockedCapture = null;
        this.phase = 'idle';
        const msg = err instanceof Error ? err.message : String(err || 'Microphone capture failed.');
        this.error = msg || 'Microphone capture failed.';
      } finally {
        if (attemptId === this.startAttemptId) {
          this.startingRecording = false;
          if (this.phase === 'idle') {
            this.lockedCapture = null;
          }
        }
      }
      return;
    }

    if (typeof navigator === 'undefined' || !navigator.mediaDevices?.getUserMedia) {
      this.startingRecording = false;
      this.lockedCapture = null;
      this.error = 'Microphone capture is unavailable in this browser context.';
      return;
    }

    try {
      if (this.closingPromise) {
        await this.closingPromise;
      }
      if (this.lastStopAt > 0) {
        const remaining = RESTART_COOLDOWN_MS - (performance.now() - this.lastStopAt);
        if (remaining > 0) {
          await new Promise<void>((resolve) => {
            window.setTimeout(resolve, remaining);
          });
        }
      }
      if (
        attemptId !== this.startAttemptId ||
        this.pendingCancel ||
        this.pendingStop ||
        (this.startingExternal && !this.externalHeld)
      ) {
        return;
      }

      this.claimNativeAndroidWebMic(attemptId);
      if (isNativeAndroidShell()) {
        await new Promise<void>((resolve) => {
          window.setTimeout(resolve, NATIVE_ANDROID_MIC_SETTLE_MS);
        });
        if (
          attemptId !== this.startAttemptId ||
          this.pendingCancel ||
          this.pendingStop ||
          (this.startingExternal && !this.externalHeld)
        ) {
          this.releaseNativeAndroidWebMic(attemptId);
          return;
        }
      }

      const stream = await this.requestMicStream();
      if (
        attemptId !== this.startAttemptId ||
        this.pendingCancel ||
        this.pendingStop ||
        (this.startingExternal && !this.externalHeld)
      ) {
        for (const track of stream.getTracks()) {
          track.stop();
        }
        this.releaseNativeAndroidWebMic(attemptId);
        return;
      }
      this.stream = stream;

      const picked = pickRecorderMime();
      this.recordMime = picked.mimeType || 'audio/webm';
      this.recordExt = picked.ext;
      this.chunks = [];
      this.pcmChunks = [];
      this.usingPcmFallback = false;
      this.usingNativeCapture = false;
      this.discardRecording = false;
      this.recordStartedAt = performance.now();
      this.recordingMs = 0;

      let startedNativeRecorder = false;
      if (typeof MediaRecorder !== 'undefined') {
        try {
          const options: MediaRecorderOptions = picked.mimeType
            ? { mimeType: picked.mimeType }
            : {};
          const recorder = new MediaRecorder(stream, options);
          this.recorder = recorder;

          recorder.ondataavailable = (ev) => {
            if (this.recorder !== recorder) return;
            if (ev.data && ev.data.size > 0) {
              this.chunks.push(ev.data);
            }
          };

          recorder.onerror = () => {
            if (this.recorder !== recorder) return;
            const wasActive = this.phase === 'recording' || this.stoppingRecorder;
            this.clearRecorderStopTimer();
            this.stoppingRecorder = false;
            this.chunks = [];
            this.releaseMediaResources();
            if (wasActive) {
              this.lockedCapture = null;
              this.phase = 'idle';
              this.error = 'Microphone recording failed. Try again.';
            }
          };

          recorder.onstop = () => {
            if (this.recorder !== recorder) return;
            this.clearRecorderStopTimer();
            this.stoppingRecorder = false;
            const elapsed = performance.now() - this.recordStartedAt;
            const shouldDiscard = this.discardRecording;
            const mime = recorder.mimeType || this.recordMime;
            const blob = new Blob(this.chunks, { type: mime });
            this.chunks = [];
            this.releaseMediaResources();

            if (shouldDiscard) {
              this.lockedCapture = null;
              this.phase = 'idle';
              return;
            }
            if (blob.size === 0) {
              this.lockedCapture = null;
              this.phase = 'idle';
              this.error = 'No audio captured from microphone.';
              return;
            }
            if (elapsed < MIN_AUDIO_MS && blob.size < MIN_AUDIO_BYTES) {
              this.lockedCapture = null;
              this.phase = 'idle';
              this.error = 'Hold a bit longer or tap once to start and tap again to stop.';
              return;
            }
            void this.transcribeBlob(blob);
          };

          recorder.start(100);
          startedNativeRecorder = true;
        } catch {
          // WebKitGTK on Linux compiles without MediaRecorder; fall back to Web Audio PCM -> WAV
          this.recorder = null;
        }
      }

      if (!startedNativeRecorder) {
        this.usingPcmFallback = true;
        this.recordMime = 'audio/wav';
        this.recordExt = 'wav';
      }

      this.phase = 'recording';
      this.startVuMeter(stream, this.usingPcmFallback);
      this.startRecordingClock();
      void this.acquireWakeLock();
    } catch (err) {
      if (attemptId !== this.startAttemptId || this.pendingCancel) {
        this.releaseNativeAndroidWebMic(attemptId);
        return;
      }
      this.releaseMediaResources();
      this.lockedCapture = null;
      this.phase = 'idle';
      const msg = err instanceof Error ? err.message : 'Microphone permission denied.';
      this.error = msg.includes('Permission') || msg.includes('NotAllowed')
        ? 'Microphone permission denied. Allow microphone access to use Hold-to-Talk.'
        : msg;
    } finally {
      if (attemptId === this.startAttemptId) {
        this.startingRecording = false;
        if (this.phase === 'idle') {
          this.lockedCapture = null;
        }
      }
    }
  }

  private async finishNativeRecording(elapsed: number): Promise<void> {
    const stopOnly = stopNativeRecording().finally(() => {
      this.lastStopAt = performance.now();
    });
    const prevClosing = this.nativeClosingPromise;
    const nextClosing = (prevClosing ?? Promise.resolve())
      .then(() => stopOnly.then(() => undefined, () => undefined))
      .finally(() => {
        if (this.nativeClosingPromise === nextClosing) {
          this.nativeClosingPromise = null;
        }
      });
    this.nativeClosingPromise = nextClosing;

    try {
      const wavBuf = await stopOnly;
      if (this.discardRecording || this.pendingCancel) {
        this.lockedCapture = null;
        this.phase = 'idle';
        return;
      }
      const blob = new Blob([wavBuf], { type: 'audio/wav' });
      if (elapsed < MIN_AUDIO_MS && blob.size < MIN_AUDIO_BYTES) {
        this.lockedCapture = null;
        this.phase = 'idle';
        this.error = 'Hold a bit longer or tap once to start and tap again to stop.';
        return;
      }
      await this.transcribeBlob(blob);
    } catch (err) {
      this.lockedCapture = null;
      this.phase = 'idle';
      this.error =
        err instanceof Error && err.message
          ? err.message
          : 'Microphone capture stopped unexpectedly.';
    }
  }

  private stopRecording(discard: boolean): void {
    if (!discard && this.stoppingRecorder) {
      return;
    }
    const wasStoppingRecorder = this.stoppingRecorder;
    this.discardRecording = discard;
    this.toggleLocked = false;
    this.clearRecordingClock();

    if (this.usingNativeCapture && this.phase === 'recording') {
      const elapsed = performance.now() - this.recordStartedAt;
      this.usingNativeCapture = false;
      this.vuBars = [...IDLE_VU];
      if (this.wakeLock) {
        void this.wakeLock.release().catch(() => {});
        this.wakeLock = null;
      }
      if (discard) {
        this.lockedCapture = null;
        this.phase = 'idle';
        const cancelPromise = cancelNativeRecording().finally(() => {
          this.lastStopAt = performance.now();
        });
        this.nativeClosingPromise = cancelPromise;
        return;
      }
      // Transition out of 'recording' immediately so the HUD flips to "Transcribing…" without delay.
      this.phase = 'transcribing';
      this.error = null;
      void this.finishNativeRecording(elapsed);
      return;
    }

    if (this.recorder) {
      const rec = this.recorder;
      if (discard) {
        this.clearRecorderStopTimer();
        this.stoppingRecorder = false;
        this.chunks = [];
        this.recorder = null;
        if (rec.state !== 'inactive') {
          try {
            rec.stop();
          } catch {
            // Ignore stop error on discarded recorder
          }
        }
        this.releaseMediaResources();
        this.lockedCapture = null;
        this.phase = 'idle';
        return;
      }

      if (rec.state !== 'inactive') {
        const elapsed = performance.now() - this.recordStartedAt;
        this.stoppingRecorder = true;
        this.phase = 'transcribing';
        this.error = null;
        try {
          this.clearRecorderStopTimer();
          this.recorderStopTimer = window.setTimeout(() => {
            this.recorderStopTimer = null;
            if (!this.stoppingRecorder || this.recorder !== rec) return;
            this.stoppingRecorder = false;
            const mime = rec.mimeType || this.recordMime;
            const capturedChunks = this.chunks;
            this.chunks = [];
            this.releaseMediaResources();
            if (this.discardRecording) {
              this.lockedCapture = null;
              this.phase = 'idle';
              return;
            }
            if (capturedChunks.length > 0) {
              const blob = new Blob(capturedChunks, { type: mime });
              if (blob.size > 0) {
                if (elapsed < MIN_AUDIO_MS && blob.size < MIN_AUDIO_BYTES) {
                  this.lockedCapture = null;
                  this.phase = 'idle';
                  this.error = 'Hold a bit longer or tap once to start and tap again to stop.';
                  return;
                }
                void this.transcribeBlob(blob);
                return;
              }
            }
            this.lockedCapture = null;
            this.phase = 'idle';
            this.error = 'Recording did not finalize cleanly. Try again.';
          }, RECORDER_STOP_TIMEOUT_MS);
          rec.stop();
        } catch {
          this.clearRecorderStopTimer();
          this.stoppingRecorder = false;
          const mime = rec.mimeType || this.recordMime;
          const capturedChunks = this.chunks;
          this.chunks = [];
          this.releaseMediaResources();
          if (capturedChunks.length > 0) {
            const blob = new Blob(capturedChunks, { type: mime });
            if (blob.size > 0) {
              if (elapsed < MIN_AUDIO_MS && blob.size < MIN_AUDIO_BYTES) {
                this.lockedCapture = null;
                this.phase = 'idle';
                this.error = 'Hold a bit longer or tap once to start and tap again to stop.';
                return;
              }
              void this.transcribeBlob(blob);
              return;
            }
          }
          this.lockedCapture = null;
          this.phase = 'idle';
          this.error = 'Microphone stopped unexpectedly — please try again.';
        }
        return;
      }

      // Recorder became inactive unexpectedly before stopRecording() was called.
      this.clearRecorderStopTimer();
      const mime = rec.mimeType || this.recordMime;
      const capturedChunks = this.chunks;
      this.chunks = [];
      this.releaseMediaResources();
      if (capturedChunks.length > 0) {
        const blob = new Blob(capturedChunks, { type: mime });
        if (blob.size > 0) {
          void this.transcribeBlob(blob);
          return;
        }
      }
      this.lockedCapture = null;
      this.phase = 'idle';
      this.error = 'Microphone stopped unexpectedly — please try again.';
      return;
    }

    if (this.usingPcmFallback && this.phase === 'recording') {
      const elapsed = performance.now() - this.recordStartedAt;
      const chunks = this.pcmChunks;
      const sampleRate = this.pcmSampleRate;
      this.pcmChunks = [];
      this.usingPcmFallback = false;
      this.releaseMediaResources();

      if (discard) {
        this.lockedCapture = null;
        this.phase = 'idle';
        return;
      }
      const blob = encodeMonoWav16k(chunks, sampleRate);
      if (elapsed < MIN_AUDIO_MS && blob.size < MIN_AUDIO_BYTES) {
        this.lockedCapture = null;
        this.phase = 'idle';
        this.error = 'Hold a bit longer or tap once to start and tap again to stop.';
        return;
      }
      void this.transcribeBlob(blob);
      return;
    }

    this.clearRecorderStopTimer();
    this.stoppingRecorder = false;
    this.releaseMediaResources();
    if (this.phase === 'recording' || (discard && wasStoppingRecorder)) {
      this.lockedCapture = null;
      this.phase = 'idle';
      if (!discard) {
        this.error = 'Microphone stopped unexpectedly — please try again.';
      }
    }
  }

  private async transcribeBlob(blob: Blob): Promise<void> {
    this.phase = 'transcribing';
    this.error = null;
    try {
      const resp = await transcribeAudio(
        this.hooks.getBaseUrl(),
        blob,
        `reply.${this.recordExt}`,
        this.hooks.getStripFillers(),
        this.hooks.getVerifySpeaker?.() ?? false,
        true,
      );
      if (resp.speaker_rejected) {
        this.lockedCapture = null;
        this.phase = 'idle';
        const scorePart =
          typeof resp.speaker_score === 'number' ? ` (${resp.speaker_score.toFixed(2)})` : '';
        this.error = `Ignored · other voice${scorePart}`;
        return;
      }
      const trimmed = resp.text.trim();
      this.lastInferenceMs = resp.inference_ms;
      this.lastDetectedLang = resp.language ?? null;

      if (!trimmed) {
        this.lockedCapture = null;
        this.phase = 'idle';
        this.error = 'No speech detected. Speak closer to the microphone and try again.';
        return;
      }

      const locked = this.lockedCapture;
      const hardPin = locked?.hardPinnedSession ?? null;

      if (hardPin && isUnpinVoiceCommand(trimmed)) {
        this.lockedCapture = null;
        this.clearDispatchState();
        this.phase = 'idle';
        this.hooks.onUnpinSession?.();
        return;
      }

      if (hardPin) {
        const recordingMode = locked?.composerMode ?? this.recordingMode;
        const lockedReply = locked?.replyMessage ?? null;
        if (recordingMode === 'reply' && lockedReply && lockedReply.agent_peer === hardPin.peer) {
          if (!this.hooks.canCommitReply(lockedReply)) {
            const status = this.hooks.getLockedReplyStatus?.(lockedReply) ?? null;
            const notice =
              status === 'replied'
                ? 'Original card was already answered — ready to send as follow-up.'
                : 'Original card was already resolved — ready to send as follow-up.';
            await this.fallbackReplyToDispatchPreview(trimmed, locked, notice);
            return;
          }

          this.previewMode = 'reply';
          this.clearDispatchState();

          const previewSecs = this.hooks.getPreviewSecs();
          if (previewSecs === 0) {
            const ok = await this.hooks.onCommitReply(trimmed, 'voice', lockedReply);
            if (ok) {
              this.lockedCapture = null;
              this.phase = 'idle';
              return;
            }
            this.enterPreview(trimmed, -1);
            return;
          }

          this.enterPreview(trimmed, previewSecs);
          return;
        }

        await this.resolveDispatchPreview(trimmed, true, locked);
        return;
      }

      const switchQuery = parseSwitchChatCommand(trimmed);
      if (switchQuery) {
        await this.handleSwitchChatCommand(switchQuery);
        return;
      }

      const recordingMode = locked?.composerMode ?? this.recordingMode;
      const lockedReply = locked?.replyMessage ?? null;
      const capturedAt = locked?.capturedAt ?? Date.now();
      const isStaleNotify = Boolean(
        lockedReply &&
          lockedReply.mode === 'notify' &&
          !isNotifyFreshForAutoReply(lockedReply, capturedAt),
      );
      if (recordingMode === 'dispatch' || isStaleNotify) {
        await this.resolveDispatchPreview(trimmed, true, locked);
        return;
      }

      let replyText = trimmed;
      if (lockedReply) {
        const override = await this.tryReplySmartOverride(
          trimmed,
          lockedReply,
          locked?.stickyTarget ?? null,
          locked?.stickySession ?? null,
          true,
          lockedReply.mode === 'notify',
          capturedAt,
        );
        if (override.handled) {
          return;
        }
        replyText = override.replyText;
      } else if (
        !(this.hooks.hasPendingAttachments?.() ?? false) &&
        isPotentialBareSessionAddress(trimmed)
      ) {
        const switched = await this.tryBareSessionSwitch(trimmed);
        if (switched) {
          return;
        }
      }

      if (!this.hooks.canCommitReply(lockedReply)) {
        const status = lockedReply ? this.hooks.getLockedReplyStatus?.(lockedReply) : null;
        const notice =
          status === 'replied'
            ? 'Original card was already answered — ready to send as follow-up.'
            : 'Original card was already resolved — ready to send as follow-up.';
        await this.fallbackReplyToDispatchPreview(replyText, locked, notice);
        return;
      }

      this.previewMode = 'reply';
      this.clearDispatchState();

      const previewSecs = this.hooks.getPreviewSecs();
      if (previewSecs === 0) {
        const ok = await this.hooks.onCommitReply(replyText, 'voice', lockedReply);
        if (ok) {
          this.lockedCapture = null;
          this.phase = 'idle';
          return;
        }
        // If send failed, fall back to manual preview so the transcript is not lost
        this.enterPreview(replyText, -1);
        return;
      }

      this.enterPreview(replyText, previewSecs);
    } catch (err) {
      this.lockedCapture = null;
      this.phase = 'idle';
      if (err instanceof Error && err.message) {
        this.error = /transcri/i.test(err.message)
          ? err.message
          : `Transcription failed: ${err.message}`;
      } else {
        this.error = 'Transcription failed.';
      }
    }
  }

  private async handleSwitchChatCommand(query: string): Promise<void> {
    this.phase = 'matching';
    this.error = null;
    try {
      const matchQuery = formatSwitchChatMatchQuery(query);
      if (!matchQuery) {
        this.lockedCapture = null;
        this.clearDispatchState();
        this.phase = 'idle';
        this.hooks.onNotice?.(`No session matched "${query}"`, 'info');
        return;
      }
      const res = await matchDispatchTarget(this.hooks.getBaseUrl(), matchQuery);
      const matchedSession = resolveMatchedSwitchSession(res);
      this.lockedCapture = null;
      this.clearDispatchState();
      this.phase = 'idle';
      if (matchedSession) {
        this.hooks.onSwitchChat?.(matchedSession);
      } else {
        this.hooks.onNotice?.(`No session matched "${query}"`, 'info');
      }
    } catch {
      this.lockedCapture = null;
      this.clearDispatchState();
      this.phase = 'idle';
      this.hooks.onNotice?.(`No session matched "${query}"`, 'error');
    }
  }

  private async tryBareSessionSwitch(transcript: string): Promise<boolean> {
    if (this.hooks.hasPendingAttachments?.()) return false;
    if (!isPotentialBareSessionAddress(transcript)) return false;
    this.phase = 'matching';
    this.error = null;
    try {
      const res = await matchDispatchTarget(this.hooks.getBaseUrl(), transcript);
      const bareTarget = isBareSessionAddress(res, false);
      if (!bareTarget) return false;
      this.lockedCapture = null;
      this.clearDispatchState();
      this.phase = 'idle';
      this.hooks.onSwitchChat?.(bareTarget);
      return true;
    } catch {
      return false;
    }
  }

  private async tryReplySmartOverride(
    transcript: string,
    lockedReply: LockedReplyMessageSnapshot,
    lockedSticky: StickyTarget | null,
    lockedStickySession: RoutableSession | null,
    allowAutoSendZero: boolean,
    allowStickyOverride: boolean,
    capturedAt: number,
  ): Promise<{ handled: boolean; replyText: string }> {
    this.phase = 'matching';
    this.error = null;

    try {
      const hadSessions = this.hooks.getSessions().length > 0;
      const sessionsPromise = this.hooks.refreshSessions();
      const stickyOverrides =
        allowStickyOverride && shouldStickyOverrideNotify(lockedSticky, lockedReply, capturedAt);
      const passActiveNotify =
        lockedReply.mode === 'notify' &&
        isNotifyFreshForAutoReply(lockedReply, capturedAt) &&
        !stickyOverrides;
      const res = await matchDispatchTarget(
        this.hooks.getBaseUrl(),
        transcript,
        passActiveNotify
          ? {
              activeNotifyPeer: lockedReply.agent_peer,
              activeNotifyAgeSecs: computeMessageAgeSecs(lockedReply.created_at, capturedAt),
            }
          : undefined,
      );

      const hasAttachments = this.hooks.hasPendingAttachments?.() ?? false;
      if (allowAutoSendZero && !hasAttachments && isPotentialBareSessionAddress(transcript)) {
        const bareTarget = isBareSessionAddress(res, false);
        if (bareTarget) {
          this.lockedCapture = null;
          this.clearDispatchState();
          this.phase = 'idle';
          this.hooks.onSwitchChat?.(bareTarget);
          return { handled: true, replyText: transcript };
        }
      }

      if (
        res.explicit_address &&
        res.matched &&
        res.matched.session.peer === lockedReply.agent_peer
      ) {
        const cleaned = (res.cleaned_body ?? '').trim();
        const strippedBody = hasAttachments ? cleaned : cleaned || transcript;
        return { handled: false, replyText: strippedBody };
      }

      let targetSession: RoutableSession | null = null;
      let body = '';
      let isSticky = false;

      if (
        res.explicit_address &&
        res.matched &&
        res.matched.session.peer !== lockedReply.agent_peer
      ) {
        targetSession = res.matched.session;
        body = (res.cleaned_body ?? '').trim();
      } else if (!res.explicit_address && stickyOverrides && lockedStickySession) {
        targetSession = lockedStickySession;
        body = transcript;
        isSticky = true;
      }

      if (!targetSession) {
        return { handled: false, replyText: transcript };
      }

      if (!hadSessions) {
        await sessionsPromise;
        if (isSticky && lockedSticky) {
          const refreshed = this.hooks.getSessions().find((s) => s.peer === lockedSticky.peer);
          if (refreshed) {
            targetSession = refreshed;
          }
        }
      }

      this.previewMode = 'dispatch';
      this.dispatchMatch = res;
      this.dispatchCandidates = res.candidates ?? [];
      this.addressPhrase = isSticky ? null : (res.address_phrase ?? null);
      this.selectedTarget = targetSession;
      this.autoRoutedFromNotify = true;
      this.routedBySticky = isSticky;
      this.overrideSourcePeer = lockedReply.agent_peer;
      this.originalTranscript = transcript;

      const previewSecs = this.hooks.getPreviewSecs();
      const routingNote = isSticky
        ? '5m lock'
        : (formatMatchReason(res, targetSession) ?? 'explicit address');
      const canSendBody = Boolean(body) || hasAttachments;

      if (allowAutoSendZero && previewSecs === 0 && canSendBody) {
        const ok = await this.hooks.onCommitDispatch(targetSession, body, {
          routingNote,
        });
        if (ok) {
          this.lockedCapture = null;
          this.clearDispatchState();
          this.phase = 'idle';
          return { handled: true, replyText: transcript };
        }
        this.enterPreview(body, -1);
        return { handled: true, replyText: transcript };
      }

      if (canSendBody) {
        const durationSecs: PreviewSecs =
          !allowAutoSendZero && previewSecs === 0 ? DEFAULT_PREVIEW_SECS : previewSecs;
        this.enterPreview(body, durationSecs);
      } else {
        this.enterPreview('', -1);
      }
      return { handled: true, replyText: transcript };
    } catch {
      // Matcher error should never break replying to a locked card
      return { handled: false, replyText: transcript };
    }
  }

  private resolveFallbackDispatchTarget(
    locked: VoiceCaptureSnapshot | null,
  ): RoutableSession | null {
    if (locked?.hardPinnedSession) {
      return locked.hardPinnedSession;
    }
    const lockedReply = locked?.replyMessage ?? null;
    if (lockedReply) {
      const sessions = this.hooks.getSessions();
      const live =
        sessions.find(
          (s) => s.peer === lockedReply.agent_peer && s.source === lockedReply.source,
        ) ?? sessions.find((s) => s.peer === lockedReply.agent_peer);
      if (live) return live;
      return {
        id: `${lockedReply.source}:${lockedReply.agent_peer}`,
        peer: lockedReply.agent_peer,
        harness: 'other',
        host: '',
        project: '',
        title:
          lockedReply.label && lockedReply.label !== lockedReply.agent_peer
            ? lockedReply.label
            : undefined,
        source: lockedReply.source,
        listening: true,
        last_seen_at: new Date().toISOString(),
      };
    }
    return locked?.pinnedDispatchTarget ?? null;
  }

  private async fallbackReplyToDispatchPreview(
    text: string,
    locked: VoiceCaptureSnapshot | null,
    notice: string,
  ): Promise<void> {
    const fallbackTarget = this.resolveFallbackDispatchTarget(locked);
    const dispatchSnapshot: VoiceCaptureSnapshot = {
      composerMode: 'dispatch',
      replyMessage: null,
      hardPinnedSession: locked?.hardPinnedSession ?? null,
      pinnedDispatchTarget: fallbackTarget,
      pinnedDispatchTargetIsAuto: false,
      pinnedDispatchTargetSetAt: null,
      stickyTarget: locked?.stickyTarget ?? null,
      stickySession: locked?.stickySession ?? null,
      capturedAt: locked?.capturedAt ?? Date.now(),
    };
    this.lockedCapture = dispatchSnapshot;

    if (fallbackTarget) {
      this.clearDispatchState();
      this.previewMode = 'dispatch';
      this.selectedTarget = fallbackTarget;
      this.error = null;
      if (this.hooks.getSessions().length === 0) {
        void this.hooks.refreshSessions();
      }
      this.enterPreview(text, -1);
      this.hooks.onNotice?.(notice, 'info');
      return;
    }

    await this.resolveDispatchPreview(text, false, dispatchSnapshot, true);
    this.hooks.onNotice?.(notice, 'info');
  }

  private async resolveDispatchPreview(
    transcript: string,
    allowAutoSendZero: boolean,
    lockedSnapshot: VoiceCaptureSnapshot | null,
    forcePaused = false,
  ): Promise<void> {
    this.phase = 'matching';
    this.error = null;
    this.previewMode = 'dispatch';
    this.autoRoutedFromNotify = false;
    this.routedBySticky = false;
    this.overrideSourcePeer = null;
    this.originalTranscript = '';

    const previewSecs = this.hooks.getPreviewSecs();
    const hardPin = lockedSnapshot?.hardPinnedSession ?? null;
    const pinned = lockedSnapshot?.pinnedDispatchTarget ?? null;
    const lockedSticky = lockedSnapshot?.stickyTarget ?? null;
    const effectivePinned =
      pinned &&
      !isAutoPinSupersededBySticky(
        pinned,
        lockedSnapshot?.pinnedDispatchTargetIsAuto,
        lockedSnapshot?.pinnedDispatchTargetSetAt,
        lockedSticky,
      )
        ? pinned
        : null;
    const hasAttachments = this.hooks.hasPendingAttachments?.() ?? false;

    if (hardPin) {
      this.dispatchMatch = null;
      this.dispatchCandidates = [];
      this.addressPhrase = null;
      this.selectedTarget = hardPin;
      this.routedBySticky = false;
      if (this.hooks.getSessions().length === 0) {
        void this.hooks.refreshSessions();
      }

      const canSendBody = Boolean(transcript) || hasAttachments;
      if (!forcePaused && allowAutoSendZero && previewSecs === 0 && canSendBody) {
        const ok = await this.hooks.onCommitDispatch(hardPin, transcript);
        if (ok) {
          this.lockedCapture = null;
          this.clearDispatchState();
          this.phase = 'idle';
          return;
        }
        this.enterPreview(transcript, -1);
        return;
      }

      if (!forcePaused && canSendBody) {
        const durationSecs: PreviewSecs =
          !allowAutoSendZero && previewSecs === 0 ? DEFAULT_PREVIEW_SECS : previewSecs;
        this.enterPreview(transcript, durationSecs);
      } else {
        this.enterPreview(transcript, -1);
      }
      return;
    }

    if (effectivePinned && forcePaused) {
      this.dispatchMatch = null;
      this.dispatchCandidates = [];
      this.addressPhrase = null;
      this.selectedTarget = effectivePinned;
      if (this.hooks.getSessions().length === 0) {
        void this.hooks.refreshSessions();
      }
      this.enterPreview(transcript, -1);
      return;
    }

    try {
      const hadSessions = this.hooks.getSessions().length > 0;
      const sessionsPromise = this.hooks.refreshSessions();
      let res: DispatchMatchResponse | null = null;
      try {
        res = await matchDispatchTarget(this.hooks.getBaseUrl(), transcript);
      } catch (matchErr) {
        if (!effectivePinned && !lockedSnapshot?.stickySession) {
          throw matchErr;
        }
        // Matcher error should never block dispatching to a pinned chat/target or active sticky target
        res = null;
      }
      if (!hadSessions && !effectivePinned) {
        await sessionsPromise;
      }

      if (res && !forcePaused && allowAutoSendZero) {
        const bareTarget = isBareSessionAddress(res, hasAttachments);
        if (bareTarget) {
          this.lockedCapture = null;
          this.clearDispatchState();
          this.phase = 'idle';
          this.hooks.onSwitchChat?.(bareTarget);
          return;
        }
      }

      let body: string;
      let sticky = !res?.explicit_address ? (lockedSnapshot?.stickySession ?? null) : null;
      if (sticky && lockedSticky && !hadSessions && !effectivePinned) {
        const refreshed = this.hooks.getSessions().find((s) => s.peer === lockedSticky.peer);
        if (refreshed) {
          sticky = refreshed;
        }
      }

      if (res?.explicit_address && res.matched) {
        this.dispatchMatch = res;
        this.dispatchCandidates = res.candidates ?? [];
        this.addressPhrase = res.address_phrase ?? null;
        this.selectedTarget = res.matched.session;
        this.routedBySticky = false;
        body = (res.cleaned_body ?? '').trim();
      } else if (effectivePinned) {
        this.dispatchMatch = null;
        this.dispatchCandidates = [];
        this.addressPhrase = null;
        this.selectedTarget = effectivePinned;
        this.routedBySticky = false;
        body = transcript;
      } else if (sticky) {
        this.dispatchMatch = res;
        this.dispatchCandidates = res?.candidates ?? [];
        this.addressPhrase = null;
        this.selectedTarget = sticky;
        this.routedBySticky = true;
        body = transcript;
      } else {
        this.dispatchMatch = res;
        this.dispatchCandidates = res?.candidates ?? [];
        this.addressPhrase = res?.address_phrase ?? null;
        this.selectedTarget = res?.matched?.session ?? null;
        this.routedBySticky = false;
        const cleaned = (res?.cleaned_body ?? '').trim();
        body = cleaned || (res?.matched ? '' : transcript);
      }

      if (!this.selectedTarget && this.dispatchCandidates.length === 0) {
        await sessionsPromise;
      }

      const finalBody = forcePaused ? body || transcript : body;
      const canSendBody = Boolean(finalBody) || hasAttachments;

      if (!forcePaused && allowAutoSendZero && previewSecs === 0 && this.selectedTarget && canSendBody) {
        const ok = await this.hooks.onCommitDispatch(
          this.selectedTarget,
          finalBody,
          this.routedBySticky ? { routingNote: '5m lock' } : undefined,
        );
        if (ok) {
          this.lockedCapture = null;
          this.clearDispatchState();
          this.phase = 'idle';
          return;
        }
        this.enterPreview(finalBody, -1);
        return;
      }

      if (!forcePaused && this.selectedTarget && canSendBody) {
        const durationSecs: PreviewSecs =
          !allowAutoSendZero && previewSecs === 0 ? DEFAULT_PREVIEW_SECS : previewSecs;
        this.enterPreview(finalBody, durationSecs);
      } else {
        this.enterPreview(finalBody, -1);
      }
    } catch (err) {
      await this.hooks.refreshSessions();
      this.clearDispatchState();
      this.error =
        err instanceof Error
          ? `Could not auto-match agent (${err.message}). Pick a target below.`
          : 'Could not auto-match agent. Pick a target below.';
      this.enterPreview(transcript, -1);
    }
  }

  private clearDispatchState(): void {
    this.dispatchMatch = null;
    this.dispatchCandidates = [];
    this.selectedTarget = null;
    this.addressPhrase = null;
    this.autoRoutedFromNotify = false;
    this.routedBySticky = false;
    this.overrideSourcePeer = null;
    this.originalTranscript = '';
  }

  private enterPreview(text: string, previewSecs: PreviewSecs): void {
    this.clearCountdownTimer();
    this.previewText = text;
    this.phase = 'preview';

    if (previewSecs <= 0) {
      this.previewPaused = true;
      this.previewTotalMs = 0;
      this.previewRemainingMs = 0;
      return;
    }

    this.previewPaused = false;
    this.previewTotalMs = previewSecs * 1000;
    this.previewRemainingMs = this.previewTotalMs;
    this.lastTickAt = performance.now();

    this.countdownTimer = window.setInterval(() => {
      if (this.previewPaused || this.phase !== 'preview') return;
      const now = performance.now();
      const delta = now - this.lastTickAt;
      this.lastTickAt = now;
      this.previewRemainingMs = Math.max(0, this.previewRemainingMs - delta);

      if (this.previewRemainingMs <= 0) {
        this.clearCountdownTimer();
        void this.commitPreview();
      }
    }, 50);
  }

  private startVuMeter(stream: MediaStream, capturePcm: boolean): void {
    try {
      const AudioContextCtor =
        window.AudioContext ||
        (window as unknown as { webkitAudioContext?: typeof AudioContext })
          .webkitAudioContext;
      if (!AudioContextCtor) return;
      const ctx = new AudioContextCtor();
      if (ctx.state === 'suspended') {
        void ctx.resume().catch(() => {});
      }
      const source = ctx.createMediaStreamSource(stream);
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 64;
      analyser.smoothingTimeConstant = 0.68;
      source.connect(analyser);

      if (capturePcm) {
        this.pcmSampleRate = ctx.sampleRate;
        const processor = ctx.createScriptProcessor(4096, 1, 1);
        const muteGain = ctx.createGain();
        muteGain.gain.value = 0;
        processor.onaudioprocess = (ev) => {
          if (this.phase !== 'recording') return;
          const input = ev.inputBuffer.getChannelData(0);
          this.pcmChunks.push(new Float32Array(input));
        };
        source.connect(processor);
        processor.connect(muteGain);
        muteGain.connect(ctx.destination);
        this.pcmNode = processor;
        this.pcmMuteGain = muteGain;
      }

      this.audioCtx = ctx;
      this.analyser = analyser;

      const data = new Uint8Array(analyser.frequencyBinCount);
      // Use setInterval rather than requestAnimationFrame so live VU levels keep streaming
      // to the floating Recording HUD even while the "main" window stays hidden.
      const sampleVu = () => {
        if (!this.analyser || this.phase !== 'recording') return;
        if (this.audioCtx?.state === 'suspended') {
          void this.audioCtx.resume().catch(() => {});
        }
        this.analyser.getByteFrequencyData(data);
        const step = Math.max(1, Math.floor(data.length / 5));
        const levels: number[] = [];
        for (let b = 0; b < 5; b += 1) {
          let sum = 0;
          for (let j = 0; j < step; j += 1) {
            sum += data[b * step + j] ?? 0;
          }
          const avg = sum / step / 255;
          levels.push(Math.max(0.16, Math.min(1, 0.16 + avg * 1.45)));
        }
        this.vuBars = levels;
      };
      sampleVu();
      this.vuTimerId = window.setInterval(sampleVu, VU_INTERVAL_MS);
    } catch {
      this.vuBars = [...IDLE_VU];
    }
  }

  private startRecordingClock(): void {
    this.clearRecordingClock();
    this.recClockTimer = window.setInterval(() => {
      if (this.phase === 'recording') {
        this.recordingMs = Math.max(0, performance.now() - this.recordStartedAt);
      }
    }, 100);
  }

  private clearRecordingClock(): void {
    if (this.recClockTimer !== null) {
      window.clearInterval(this.recClockTimer);
      this.recClockTimer = null;
    }
  }

  private clearCountdownTimer(): void {
    if (this.countdownTimer !== null) {
      window.clearInterval(this.countdownTimer);
      this.countdownTimer = null;
    }
  }

  private async acquireWakeLock(): Promise<void> {
    if (typeof navigator === 'undefined' || !('wakeLock' in navigator)) return;
    try {
      this.wakeLock = await navigator.wakeLock.request('screen');
    } catch {
      this.wakeLock = null;
    }
  }

  private releaseMediaResources(): void {
    const hadMedia = Boolean(
      this.audioCtx || this.stream || this.recorder || this.pcmNode || this.pcmMuteGain,
    );
    this.clearRecordingClock();

    if (this.vuTimerId !== null) {
      window.clearInterval(this.vuTimerId);
      this.vuTimerId = null;
    }
    this.vuBars = [...IDLE_VU];

    if (this.pcmNode) {
      this.pcmNode.onaudioprocess = null;
      try {
        this.pcmNode.disconnect();
      } catch {
        // Ignore disconnect errors
      }
      this.pcmNode = null;
    }
    if (this.pcmMuteGain) {
      try {
        this.pcmMuteGain.disconnect();
      } catch {
        // Ignore disconnect errors
      }
      this.pcmMuteGain = null;
    }

    if (this.audioCtx) {
      const ctx = this.audioCtx;
      this.audioCtx = null;
      this.analyser = null;
      const prevClosing = this.closingPromise;
      const nextClosing = (prevClosing ?? Promise.resolve())
        .then(() => ctx.close().catch(() => {}))
        .finally(() => {
          if (this.closingPromise === nextClosing) {
            this.closingPromise = null;
          }
        });
      this.closingPromise = nextClosing;
    }

    if (this.stream) {
      for (const track of this.stream.getTracks()) {
        track.stop();
      }
      this.stream = null;
    }

    this.releaseNativeAndroidWebMic();

    this.recorder = null;
    this.stoppingRecorder = false;

    if (hadMedia) {
      this.lastStopAt = performance.now();
    }

    if (this.wakeLock) {
      void this.wakeLock.release().catch(() => {});
      this.wakeLock = null;
    }
  }
}
