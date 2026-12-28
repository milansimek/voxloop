import { isNativeAndroidShell, setNativeAndroidWebMicActive } from './tauri';
import type { HandsFreeSensitivity, HandsFreeSilenceMs } from './types';

export type VadPhase = 'off' | 'starting' | 'listening' | 'speaking' | 'gated' | 'paused';

const TARGET_SAMPLE_RATE = 16000;
const NATIVE_ANDROID_MIC_SETTLE_MS = 80;
const PROCESSOR_BUFFER_SIZE = 1024;
const PRE_ROLL_MS = 750;
const BARGE_IN_PRE_ROLL_MS = 120;
const BARGE_IN_ONSET_MIN_MS = 180;
const BARGE_IN_THRESHOLD_MULT = 1.15;
const BARGE_IN_MAX_START_THRESHOLD = 0.18;
const MAX_ONSET_DIP_FRAMES = 1;
const ONSET_SUBFRAME_COUNT = 4;
const ONSET_SUBFRAME_MIN_ACTIVE = 2;
const ONSET_SUBFRAME_RATIO = 0.45;
const ONSET_MAX_CREST_FACTOR = 6.5;
const ONSET_MIN_ZCR_16K = 0.015;
const ONSET_MAX_ZCR_16K = 0.36;
const ECHO_COOLDOWN_MS = 450;
const CANCEL_COOLDOWN_MS = 550;
const ECHO_GATE_FLUSH_MIN_MS = 350;
const MAX_UTTERANCE_MS = 180_000;
const TRAILING_SILENCE_KEEP_MS = 260;
const MIN_UTTERANCE_MS = 220;
const EARLY_PROBE_MS = 1600;
const GET_USER_MEDIA_TIMEOUT_MS = 6000;
const EXTERNAL_RESUME_DELAY_MS = 220;
const GATE_POLL_INTERVAL_MS = 120;

interface SensitivityConfig {
  absFloor: number;
  floorMult: number;
  continueRatio: number;
  onsetMinMs: number;
}

const SENSITIVITY_CONFIG: Record<HandsFreeSensitivity, SensitivityConfig> = {
  very_low: { absFloor: 0.056, floorMult: 4.8, continueRatio: 0.70, onsetMinMs: 224 },
  low: { absFloor: 0.034, floorMult: 3.8, continueRatio: 0.65, onsetMinMs: 192 },
  medium: { absFloor: 0.018, floorMult: 2.8, continueRatio: 0.60, onsetMinMs: 160 },
  high: { absFloor: 0.010, floorMult: 2.1, continueRatio: 0.56, onsetMinMs: 128 },
};

function getAudioContextCtor(): typeof AudioContext | null {
  if (typeof window === 'undefined') return null;
  return (
    window.AudioContext ??
    (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext ??
    null
  );
}

function createAudioContext16k(): AudioContext {
  const Ctor = getAudioContextCtor();
  if (!Ctor) {
    throw new Error('Web Audio API is unavailable in this browser.');
  }
  try {
    return new Ctor({ sampleRate: TARGET_SAMPLE_RATE });
  } catch {
    return new Ctor();
  }
}

function requestMonoMicStream(timeoutMs = GET_USER_MEDIA_TIMEOUT_MS): Promise<MediaStream> {
  if (typeof navigator === 'undefined' || !navigator.mediaDevices?.getUserMedia) {
    return Promise.reject(new Error('Microphone capture is unavailable in this browser context.'));
  }

  return new Promise<MediaStream>((resolve, reject) => {
    let settled = false;
    const timer = window.setTimeout(() => {
      if (settled) return;
      settled = true;
      reject(new Error('Microphone did not respond. Check microphone permissions and try again.'));
    }, timeoutMs);

    navigator.mediaDevices
      .getUserMedia({
        audio: {
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
          channelCount: 1,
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

function computeRms(samples: Float32Array): number {
  if (samples.length === 0) return 0;
  let sumSq = 0;
  for (let i = 0; i < samples.length; i += 1) {
    const s = samples[i];
    sumSq += s * s;
  }
  return Math.sqrt(sumSq / samples.length);
}

/**
 * Pure onset classifier that separates sustained speech frames from impulsive
 * mechanical clicks (keyboard/mouse), sub-100 Hz desk thumps, and high-frequency hisses.
 */
export function isSpeechLikeOnsetFrame(
  samples: Float32Array,
  rms: number,
  startThreshold: number,
  sampleRate: number,
): boolean {
  if (
    samples.length < ONSET_SUBFRAME_COUNT ||
    !Number.isFinite(rms) ||
    rms <= 0 ||
    rms < startThreshold ||
    !Number.isFinite(sampleRate) ||
    sampleRate <= 0
  ) {
    return false;
  }

  // 1. Sub-frame steadiness: isolated clicks spike only 1 of 4 sub-frames
  const subLen = Math.floor(samples.length / ONSET_SUBFRAME_COUNT);
  const subThreshold = startThreshold * ONSET_SUBFRAME_RATIO;
  let activeSubFrames = 0;
  for (let s = 0; s < ONSET_SUBFRAME_COUNT; s += 1) {
    const start = s * subLen;
    const end = start + subLen;
    let sumSq = 0;
    for (let i = start; i < end; i += 1) {
      const v = samples[i];
      sumSq += v * v;
    }
    if (Math.sqrt(sumSq / subLen) >= subThreshold) {
      activeSubFrames += 1;
    }
  }
  if (activeSubFrames < ONSET_SUBFRAME_MIN_ACTIVE) {
    return false;
  }

  // 2. Crest factor gate + 3. Speech-band zero-crossing rate (normalized to 16 kHz)
  let peak = Math.abs(samples[0]);
  let crossings = 0;
  let prevNonNeg = samples[0] >= 0;
  for (let i = 1; i < samples.length; i += 1) {
    const v = samples[i];
    const absV = v < 0 ? -v : v;
    if (absV > peak) {
      peak = absV;
    }
    const curNonNeg = v >= 0;
    if (curNonNeg !== prevNonNeg) {
      crossings += 1;
      prevNonNeg = curNonNeg;
    }
  }

  if (peak / rms >= ONSET_MAX_CREST_FACTOR) {
    return false;
  }

  const scaledZcr = (crossings / samples.length) * (sampleRate / TARGET_SAMPLE_RATE);
  return scaledZcr >= ONSET_MIN_ZCR_16K && scaledZcr <= ONSET_MAX_ZCR_16K;
}

function rmsToMeterLevel(rms: number): number {
  if (rms <= 0.001) return 0;
  return Math.max(0, Math.min(1, Math.pow(rms * 6.5, 0.72)));
}

/**
 * Encodes mono Float32 PCM chunks into a standard 44-byte 16 kHz mono 16-bit PCM WAV Blob.
 * Resamples cleanly via linear interpolation whenever inputRate !== 16000.
 */
export function encodeMonoWav16k(chunks: Float32Array[], inputRate: number): Blob {
  let totalLen = 0;
  for (const c of chunks) totalLen += c.length;
  const merged = new Float32Array(totalLen);
  let offset = 0;
  for (const c of chunks) {
    merged.set(c, offset);
    offset += c.length;
  }

  let samples: Float32Array;
  if (inputRate === TARGET_SAMPLE_RATE || totalLen === 0) {
    samples = merged;
  } else {
    const ratio = inputRate / TARGET_SAMPLE_RATE;
    const outLen = Math.max(1, Math.floor(totalLen / ratio));
    samples = new Float32Array(outLen);
    for (let i = 0; i < outLen; i += 1) {
      const pos = i * ratio;
      const idx = Math.floor(pos);
      const frac = pos - idx;
      const a = merged[idx] ?? 0;
      const b = merged[Math.min(idx + 1, totalLen - 1)] ?? a;
      samples[i] = a + (b - a) * frac;
    }
  }

  const dataBytes = samples.length * 2;
  const buf = new ArrayBuffer(44 + dataBytes);
  const view = new DataView(buf);
  const writeStr = (pos: number, s: string) => {
    for (let i = 0; i < s.length; i += 1) {
      view.setUint8(pos + i, s.charCodeAt(i));
    }
  };

  writeStr(0, 'RIFF');
  view.setUint32(4, 36 + dataBytes, true);
  writeStr(8, 'WAVE');
  writeStr(12, 'fmt ');
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true); // PCM
  view.setUint16(22, 1, true); // mono
  view.setUint32(24, TARGET_SAMPLE_RATE, true);
  view.setUint32(28, TARGET_SAMPLE_RATE * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  writeStr(36, 'data');
  view.setUint32(40, dataBytes, true);

  let bytePos = 44;
  for (let i = 0; i < samples.length; i += 1) {
    const clamped = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(bytePos, clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff, true);
    bytePos += 2;
  }

  return new Blob([buf], { type: 'audio/wav' });
}

/**
 * Records a fixed-duration mono 16 kHz WAV clip using Web Audio ScriptProcessorNode.
 * Works reliably across Chrome, Safari, WebKitGTK, WebView2, and Android WebView.
 */
export async function recordWavClip(
  durationMs: number,
  opts?: {
    onProgress?: (remainingMs: number, level: number) => void;
    signal?: AbortSignal;
    finishSignal?: AbortSignal;
  },
): Promise<Blob> {
  if (opts?.signal?.aborted) {
    throw new DOMException('Recording cancelled.', 'AbortError');
  }

  let nativeWebMicClaimed = false;
  let stream: MediaStream | null = null;
  let ctx: AudioContext | null = null;
  let source: MediaStreamAudioSourceNode | null = null;
  let processor: ScriptProcessorNode | null = null;
  let muteGain: GainNode | null = null;
  let tickTimer: number | null = null;
  let doneTimer: number | null = null;

  const cleanup = () => {
    if (tickTimer !== null) {
      window.clearInterval(tickTimer);
      tickTimer = null;
    }
    if (doneTimer !== null) {
      window.clearTimeout(doneTimer);
      doneTimer = null;
    }
    if (processor) {
      processor.onaudioprocess = null;
      try {
        processor.disconnect();
      } catch {
        // Ignore disconnect error
      }
      processor = null;
    }
    if (source) {
      try {
        source.disconnect();
      } catch {
        // Ignore disconnect error
      }
      source = null;
    }
    if (muteGain) {
      try {
        muteGain.disconnect();
      } catch {
        // Ignore disconnect error
      }
      muteGain = null;
    }
    if (ctx) {
      const closing = ctx;
      ctx = null;
      void closing.close().catch(() => {});
    }
    if (stream) {
      for (const track of stream.getTracks()) {
        track.stop();
      }
      stream = null;
    }
  };

  try {
    nativeWebMicClaimed = true;
    setNativeAndroidWebMicActive(true);
    if (isNativeAndroidShell()) {
      await new Promise<void>((resolve) => {
        window.setTimeout(resolve, NATIVE_ANDROID_MIC_SETTLE_MS);
      });
      if (opts?.signal?.aborted) {
        throw new DOMException('Recording cancelled.', 'AbortError');
      }
    }

    stream = await requestMonoMicStream();
    if (opts?.signal?.aborted) {
      throw new DOMException('Recording cancelled.', 'AbortError');
    }

    const activeStream = stream;
    return await new Promise<Blob>((resolve, reject) => {
      let finished = false;
      let latestLevel = 0;
      let sampleRate = TARGET_SAMPLE_RATE;
      const chunks: Float32Array[] = [];

      const detachSignals = () => {
        opts?.signal?.removeEventListener('abort', onAbort);
        opts?.finishSignal?.removeEventListener('abort', onFinishEarly);
      };

      const completeRecording = () => {
        if (finished) return;
        finished = true;
        detachSignals();
        cleanup();
        opts?.onProgress?.(0, 0);
        resolve(encodeMonoWav16k(chunks, sampleRate));
      };

      const onAbort = () => {
        if (finished) return;
        finished = true;
        detachSignals();
        cleanup();
        reject(new DOMException('Recording cancelled.', 'AbortError'));
      };

      const onFinishEarly = () => {
        completeRecording();
      };

      opts?.signal?.addEventListener('abort', onAbort, { once: true });
      opts?.finishSignal?.addEventListener('abort', onFinishEarly, { once: true });

      try {
        ctx = createAudioContext16k();
        if (ctx.state === 'suspended') {
          void ctx.resume().catch(() => {});
        }
        sampleRate = ctx.sampleRate;
        source = ctx.createMediaStreamSource(activeStream);
        processor = ctx.createScriptProcessor(PROCESSOR_BUFFER_SIZE, 1, 1);
        muteGain = ctx.createGain();
        muteGain.gain.value = 0;

        processor.onaudioprocess = (ev) => {
          if (finished) return;
          const input = ev.inputBuffer.getChannelData(0);
          chunks.push(new Float32Array(input));
          const lvl = rmsToMeterLevel(computeRms(input));
          latestLevel = lvl > latestLevel ? lvl : latestLevel * 0.72 + lvl * 0.28;
        };

        source.connect(processor);
        processor.connect(muteGain);
        muteGain.connect(ctx.destination);

        const startedAt = performance.now();
        opts?.onProgress?.(durationMs, 0);

        tickTimer = window.setInterval(() => {
          if (finished) return;
          const elapsed = performance.now() - startedAt;
          const remaining = Math.max(0, durationMs - elapsed);
          opts?.onProgress?.(remaining, latestLevel);
        }, 80);

        doneTimer = window.setTimeout(() => {
          completeRecording();
        }, durationMs);
      } catch (err) {
        if (!finished) {
          finished = true;
          detachSignals();
          cleanup();
          reject(err instanceof Error ? err : new Error('Could not start audio recording.'));
        }
      }
    });
  } finally {
    cleanup();
    if (nativeWebMicClaimed) {
      nativeWebMicClaimed = false;
      setNativeAndroidWebMicActive(false);
    }
  }
}

export interface ContinuousVadHooks {
  getSilenceMs: () => HandsFreeSilenceMs;
  getSensitivity: () => HandsFreeSensitivity;
  isAgentSpeaking: () => boolean;
  isBargeInEnabled?: () => boolean;
  onSpeechStart?: () => void;
  onEarlySpeechSample?: (wavBlob: Blob) => void;
  onSpeechCancel?: () => void;
  onUtterance: (wavBlob: Blob) => void;
}

export class ContinuousVadEngine {
  active = $state(false);
  phase = $state<VadPhase>('off');
  micLevel = $state(0);
  speakingMs = $state(0);
  error = $state<string | null>(null);

  private hooks: ContinuousVadHooks;
  private stream: MediaStream | null = null;
  private audioCtx: AudioContext | null = null;
  private sourceNode: MediaStreamAudioSourceNode | null = null;
  private processorNode: ScriptProcessorNode | null = null;
  private muteGainNode: GainNode | null = null;
  private wakeLock: WakeLockSentinel | null = null;
  private sampleRate = TARGET_SAMPLE_RATE;

  private preRollFrames: Float32Array[] = [];
  private preRollSamples = 0;
  private onsetFrames: Float32Array[] = [];
  private onsetMs = 0;
  private onsetDipFrames = 0;
  private speechFrames: Float32Array[] = [];
  private speechDurationMs = 0;
  private silenceMs = 0;
  private earlyProbeEmitted = false;
  private noiseFloor = 0.008;
  private echoGateUntil = 0;
  private cancelCooldownUntil = 0;

  private externalPaused = false;
  private resumeTimer: number | null = null;
  private gatePollTimer: number | null = null;
  private startAttemptId = 0;
  private disposed = false;

  constructor(hooks: ContinuousVadHooks) {
    this.hooks = hooks;
  }

  async start(): Promise<void> {
    if (this.disposed || isNativeAndroidShell()) return;
    if (this.active && (this.phase === 'listening' || this.phase === 'speaking' || this.phase === 'starting')) {
      return;
    }

    this.active = true;
    this.error = null;
    this.clearResumeTimer();

    if (this.externalPaused) {
      this.phase = 'paused';
      return;
    }

    await this.openAudioPipeline();
  }

  stop(): void {
    this.startAttemptId += 1;
    this.active = false;
    this.clearResumeTimer();
    this.teardownAudioPipeline();
    this.releaseWakeLock();
    this.phase = 'off';
    this.micLevel = 0;
    this.speakingMs = 0;
    this.error = null;
  }

  flushCurrentUtterance(): boolean {
    if (!this.active || this.phase !== 'speaking' || this.speechFrames.length === 0) {
      return false;
    }
    const frameMs =
      this.sampleRate > 0 ? (PROCESSOR_BUFFER_SIZE / this.sampleRate) * 1000 : 64;
    this.finalizeUtterance(frameMs);
    return true;
  }

  cancelCurrentUtterance(): boolean {
    if (!this.active) {
      return false;
    }
    const hasActiveSpeech =
      this.phase === 'speaking' || (this.phase === 'listening' && this.onsetFrames.length > 0);
    if (!hasActiveSpeech) {
      return false;
    }
    this.resetSpeechBuffers();
    this.cancelCooldownUntil = performance.now() + CANCEL_COOLDOWN_MS;
    this.phase =
      this.hooks.isAgentSpeaking() && !this.isBargeInEnabled() ? 'gated' : 'listening';
    this.hooks.onSpeechCancel?.();
    return true;
  }

  async toggle(): Promise<void> {
    if (this.active) {
      this.stop();
    } else {
      await this.start();
    }
  }

  setExternalPause(paused: boolean): void {
    if (this.externalPaused === paused) return;
    this.externalPaused = paused;

    if (!this.active) return;

    if (paused) {
      this.startAttemptId += 1;
      this.clearResumeTimer();
      this.teardownAudioPipeline();
      this.phase = 'paused';
      this.micLevel = 0;
      return;
    }

    // Resume mic capture cleanly after PTT or enrollment finishes
    this.clearResumeTimer();
    this.resumeTimer = window.setTimeout(() => {
      this.resumeTimer = null;
      if (this.disposed || !this.active || this.externalPaused) return;
      void this.openAudioPipeline();
    }, EXTERNAL_RESUME_DELAY_MS);
  }

  destroy(): void {
    this.disposed = true;
    this.stop();
  }

  private async openAudioPipeline(): Promise<void> {
    if (this.disposed || isNativeAndroidShell()) {
      this.stop();
      return;
    }
    const attemptId = ++this.startAttemptId;
    this.teardownAudioPipeline();
    this.phase = 'starting';
    this.error = null;
    this.resetSpeechBuffers();
    this.noiseFloor = 0.008;
    this.echoGateUntil = 0;
    this.cancelCooldownUntil = 0;

    try {
      const stream = await requestMonoMicStream();
      if (attemptId !== this.startAttemptId || this.disposed || !this.active || this.externalPaused) {
        for (const track of stream.getTracks()) track.stop();
        return;
      }

      const ctx = createAudioContext16k();
      if (ctx.state === 'suspended') {
        await ctx.resume().catch(() => {});
      }
      if (attemptId !== this.startAttemptId || this.disposed || !this.active || this.externalPaused) {
        void ctx.close().catch(() => {});
        for (const track of stream.getTracks()) track.stop();
        return;
      }

      const source = ctx.createMediaStreamSource(stream);
      const processor = ctx.createScriptProcessor(PROCESSOR_BUFFER_SIZE, 1, 1);
      const muteGain = ctx.createGain();
      muteGain.gain.value = 0;

      this.stream = stream;
      this.audioCtx = ctx;
      this.sourceNode = source;
      this.processorNode = processor;
      this.muteGainNode = muteGain;
      this.sampleRate = ctx.sampleRate;

      for (const track of stream.getAudioTracks()) {
        track.addEventListener('ended', () => {
          if (this.stream !== stream || !this.active || this.externalPaused) return;
          this.stop();
          this.error = 'Microphone disconnected. Tap Hands-Free to restart.';
        });
      }

      processor.onaudioprocess = (ev) => {
        if (this.disposed || !this.active || this.externalPaused || this.processorNode !== processor) {
          return;
        }
        const input = ev.inputBuffer.getChannelData(0);
        this.processAudioFrame(input);
      };

      source.connect(processor);
      processor.connect(muteGain);
      muteGain.connect(ctx.destination);

      this.startGatePoller();
      void this.acquireWakeLock();

      if (this.hooks.isAgentSpeaking() && !this.isBargeInEnabled()) {
        this.echoGateUntil = performance.now() + ECHO_COOLDOWN_MS;
        this.phase = 'gated';
      } else {
        this.phase = 'listening';
      }
    } catch (err) {
      if (attemptId !== this.startAttemptId || this.disposed) return;
      this.teardownAudioPipeline();
      this.active = false;
      this.phase = 'off';
      this.micLevel = 0;
      const msg = err instanceof Error ? err.message : 'Microphone permission denied.';
      this.error =
        msg.includes('Permission') || msg.includes('NotAllowed')
          ? 'Microphone permission denied. Allow microphone access to use Hands-Free mode.'
          : msg;
    }
  }

  private isBargeInEnabled(): boolean {
    return Boolean(this.hooks.isBargeInEnabled?.());
  }

  private processAudioFrame(input: Float32Array): void {
    const now = performance.now();
    const frameMs = (input.length / this.sampleRate) * 1000;
    const agentSpeaking = this.hooks.isAgentSpeaking();
    const bargeIn = this.isBargeInEnabled();

    // Self-playback echo gate + 450 ms cooldown only when barge-in is disabled
    if (agentSpeaking && !bargeIn) {
      this.enterEchoGate(now, frameMs, true);
      return;
    }

    if (!bargeIn && now < this.echoGateUntil) {
      this.enterEchoGate(now, frameMs, false);
      return;
    }

    if (now < this.cancelCooldownUntil) {
      this.micLevel = 0;
      return;
    }

    if (this.phase === 'gated') {
      this.phase = 'listening';
    }

    if (this.audioCtx && this.audioCtx.state === 'suspended') {
      void this.audioCtx.resume().catch(() => {});
    }

    const frame = new Float32Array(input);
    const rms = computeRms(frame);
    const meter = rmsToMeterLevel(rms);
    this.micLevel = meter > this.micLevel ? meter : this.micLevel * 0.72 + meter * 0.28;

    const sensitivity = SENSITIVITY_CONFIG[this.hooks.getSensitivity()] ?? SENSITIVITY_CONFIG.medium;
    const baseStartThreshold = Math.max(sensitivity.absFloor, this.noiseFloor * sensitivity.floorMult);
    const bargeInGuard = agentSpeaking && bargeIn;
    const startThreshold = bargeInGuard
      ? Math.min(BARGE_IN_MAX_START_THRESHOLD, baseStartThreshold * BARGE_IN_THRESHOLD_MULT)
      : baseStartThreshold;
    const onsetMinMs = bargeInGuard
      ? Math.max(sensitivity.onsetMinMs, BARGE_IN_ONSET_MIN_MS)
      : sensitivity.onsetMinMs;
    const keepThreshold = baseStartThreshold * sensitivity.continueRatio;

    if (this.phase === 'listening') {
      if (isSpeechLikeOnsetFrame(frame, rms, startThreshold, this.sampleRate)) {
        this.onsetDipFrames = 0;
        this.onsetFrames.push(frame);
        this.onsetMs += frameMs;

        if (this.onsetMs + 1e-3 >= onsetMinMs) {
          this.phase = 'speaking';
          const keptPreRoll = bargeInGuard
            ? this.slicePreRollTail(BARGE_IN_PRE_ROLL_MS)
            : this.preRollFrames;
          this.speechFrames = [...keptPreRoll, ...this.onsetFrames];
          this.speechDurationMs = this.onsetMs;
          this.speakingMs = this.onsetMs;
          this.silenceMs = 0;
          this.earlyProbeEmitted = false;
          this.preRollFrames = [];
          this.preRollSamples = 0;
          this.onsetFrames = [];
          this.onsetMs = 0;
          this.onsetDipFrames = 0;
          this.hooks.onSpeechStart?.();
        }
      } else if (this.onsetFrames.length > 0 && this.onsetDipFrames < MAX_ONSET_DIP_FRAMES) {
        // Tolerate a single brief consonant/plosive dip during onset confirmation without advancing onsetMs.
        this.onsetDipFrames += 1;
        this.onsetFrames.push(frame);
      } else {
        if (this.onsetFrames.length > 0) {
          for (const f of this.onsetFrames) {
            this.pushPreRollFrame(f);
          }
          this.onsetFrames = [];
          this.onsetMs = 0;
          this.onsetDipFrames = 0;
        }
        this.pushPreRollFrame(frame);
        // Adapt ambient noise floor slowly only on quiet background frames while agent is quiet
        if (!agentSpeaking && rms < baseStartThreshold) {
          const clampedRms = Math.min(rms, 0.04);
          this.noiseFloor = Math.max(0.003, Math.min(0.035, this.noiseFloor * 0.97 + clampedRms * 0.03));
        }
      }
      return;
    }

    if (this.phase === 'speaking') {
      this.speechFrames.push(frame);
      this.speechDurationMs += frameMs;
      this.speakingMs = this.speechDurationMs;

      if (rms >= keepThreshold) {
        this.silenceMs = 0;
      } else {
        this.silenceMs += frameMs;
      }

      const targetSilenceMs = this.hooks.getSilenceMs();
      const willFinalize =
        this.silenceMs >= targetSilenceMs || this.speechDurationMs >= MAX_UTTERANCE_MS;
      if (
        !willFinalize &&
        !this.earlyProbeEmitted &&
        this.speechDurationMs >= EARLY_PROBE_MS &&
        this.hooks.onEarlySpeechSample
      ) {
        this.earlyProbeEmitted = true;
        const probeBlob = encodeMonoWav16k(this.speechFrames.slice(), this.sampleRate);
        this.hooks.onEarlySpeechSample(probeBlob);
      }

      if (willFinalize) {
        this.finalizeUtterance(frameMs);
      }
    }
  }

  private enterEchoGate(now: number, frameMs: number, extendCooldown: boolean): void {
    if (extendCooldown) {
      this.echoGateUntil = now + ECHO_COOLDOWN_MS;
    }
    const wasSpeaking = this.phase === 'speaking';
    const shouldFlush =
      wasSpeaking &&
      this.speechFrames.length > 0 &&
      this.speechDurationMs >= ECHO_GATE_FLUSH_MIN_MS;

    this.micLevel = 0;
    if (shouldFlush) {
      this.finalizeUtterance(frameMs, 'gated');
      return;
    }

    this.resetSpeechBuffers();
    if (this.phase !== 'gated' && this.phase !== 'starting') {
      this.phase = 'gated';
    }
    if (wasSpeaking) {
      this.hooks.onSpeechCancel?.();
    }
  }

  private finalizeUtterance(frameMs: number, nextPhase: VadPhase = 'listening'): void {
    const capturedFrames = this.speechFrames;
    const totalSpeechMs = this.speechDurationMs;
    const trailingSilenceMs = this.silenceMs;

    // Reset immediately so we seamlessly capture the next sentence without dropping audio
    this.speechFrames = [];
    this.speechDurationMs = 0;
    this.speakingMs = 0;
    this.silenceMs = 0;
    this.earlyProbeEmitted = false;
    this.preRollFrames = [];
    this.preRollSamples = 0;
    this.onsetFrames = [];
    this.onsetMs = 0;
    this.onsetDipFrames = 0;
    this.phase = nextPhase;

    if (capturedFrames.length === 0 || totalSpeechMs < MIN_UTTERANCE_MS) {
      this.hooks.onSpeechCancel?.();
      return;
    }

    // Trim long trailing silence down to ~260 ms so Whisper finishes faster and cleaner
    const excessSilenceMs = Math.max(0, trailingSilenceMs - TRAILING_SILENCE_KEEP_MS);
    const framesToDrop =
      frameMs > 0 ? Math.min(capturedFrames.length - 1, Math.floor(excessSilenceMs / frameMs)) : 0;
    const trimmedFrames =
      framesToDrop > 0 ? capturedFrames.slice(0, capturedFrames.length - framesToDrop) : capturedFrames;

    const wavBlob = encodeMonoWav16k(trimmedFrames, this.sampleRate);
    this.hooks.onUtterance(wavBlob);
  }

  private pushPreRollFrame(frame: Float32Array): void {
    const maxSamples = Math.ceil((this.sampleRate * PRE_ROLL_MS) / 1000);
    this.preRollFrames.push(frame);
    this.preRollSamples += frame.length;
    while (
      this.preRollFrames.length > 1 &&
      this.preRollSamples - this.preRollFrames[0].length >= maxSamples
    ) {
      const removed = this.preRollFrames.shift();
      if (removed) {
        this.preRollSamples -= removed.length;
      }
    }
  }

  private slicePreRollTail(maxMs: number): Float32Array[] {
    if (this.preRollFrames.length === 0 || maxMs <= 0) {
      return [];
    }
    const maxSamples = Math.floor((this.sampleRate * maxMs) / 1000);
    if (maxSamples <= 0) {
      return [];
    }
    const kept: Float32Array[] = [];
    let keptSamples = 0;
    for (let i = this.preRollFrames.length - 1; i >= 0; i -= 1) {
      const frame = this.preRollFrames[i];
      if (keptSamples + frame.length <= maxSamples) {
        kept.push(frame);
        keptSamples += frame.length;
      } else {
        break;
      }
    }
    kept.reverse();
    return kept;
  }

  private resetSpeechBuffers(): void {
    this.preRollFrames = [];
    this.preRollSamples = 0;
    this.onsetFrames = [];
    this.onsetMs = 0;
    this.onsetDipFrames = 0;
    this.speechFrames = [];
    this.speechDurationMs = 0;
    this.speakingMs = 0;
    this.silenceMs = 0;
    this.earlyProbeEmitted = false;
  }

  private startGatePoller(): void {
    this.clearGatePoller();
    this.gatePollTimer = window.setInterval(() => {
      if (this.disposed || !this.active || this.externalPaused) return;
      const now = performance.now();
      const bargeIn = this.isBargeInEnabled();
      if (this.hooks.isAgentSpeaking() && !bargeIn) {
        const approxFrameMs = (PROCESSOR_BUFFER_SIZE / this.sampleRate) * 1000;
        this.enterEchoGate(now, approxFrameMs, true);
      } else if (this.phase === 'gated' && (bargeIn || now >= this.echoGateUntil)) {
        this.phase = 'listening';
      }
    }, GATE_POLL_INTERVAL_MS);
  }

  private clearGatePoller(): void {
    if (this.gatePollTimer !== null) {
      window.clearInterval(this.gatePollTimer);
      this.gatePollTimer = null;
    }
  }

  private clearResumeTimer(): void {
    if (this.resumeTimer !== null) {
      window.clearTimeout(this.resumeTimer);
      this.resumeTimer = null;
    }
  }

  private teardownAudioPipeline(): void {
    const wasSpeaking = this.phase === 'speaking';
    this.clearGatePoller();
    this.resetSpeechBuffers();
    if (wasSpeaking) {
      this.hooks.onSpeechCancel?.();
    }

    if (this.processorNode) {
      this.processorNode.onaudioprocess = null;
      try {
        this.processorNode.disconnect();
      } catch {
        // Ignore disconnect errors
      }
      this.processorNode = null;
    }

    if (this.sourceNode) {
      try {
        this.sourceNode.disconnect();
      } catch {
        // Ignore disconnect errors
      }
      this.sourceNode = null;
    }

    if (this.muteGainNode) {
      try {
        this.muteGainNode.disconnect();
      } catch {
        // Ignore disconnect errors
      }
      this.muteGainNode = null;
    }

    if (this.audioCtx) {
      const ctx = this.audioCtx;
      this.audioCtx = null;
      void ctx.close().catch(() => {});
    }

    if (this.stream) {
      for (const track of this.stream.getTracks()) {
        track.stop();
      }
      this.stream = null;
    }
  }

  private async acquireWakeLock(): Promise<void> {
    if (typeof navigator === 'undefined' || !('wakeLock' in navigator)) return;
    if (this.wakeLock) return;
    try {
      this.wakeLock = await navigator.wakeLock.request('screen');
    } catch {
      this.wakeLock = null;
    }
  }

  private releaseWakeLock(): void {
    if (this.wakeLock) {
      void this.wakeLock.release().catch(() => {});
      this.wakeLock = null;
    }
  }
}
