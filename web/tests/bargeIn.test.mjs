import assert from 'node:assert/strict';
import { after, afterEach, before, beforeEach, describe, it } from 'node:test';
import { createServer } from 'vite';

const memoryStorage = new Map();
globalThis.localStorage = {
  getItem: (k) => (memoryStorage.has(k) ? memoryStorage.get(k) : null),
  setItem: (k, v) => {
    memoryStorage.set(k, String(v));
  },
  removeItem: (k) => {
    memoryStorage.delete(k);
  },
  clear: () => {
    memoryStorage.clear();
  },
};

globalThis.document = {
  title: '',
  visibilityState: 'visible',
  documentElement: { dataset: {} },
  addEventListener: () => {},
  removeEventListener: () => {},
};

globalThis.window = globalThis;
globalThis.location = {
  search: '',
  origin: 'http://127.0.0.1:8787',
  href: 'http://127.0.0.1:8787/',
};

class FakeAudio {
  constructor() {
    this.listeners = new Map();
    this.preload = '';
    this.volume = 1;
    this.playbackRate = 1;
    this.defaultPlaybackRate = 1;
    this.preservesPitch = true;
    this.src = '';
    this.currentTime = 0;
    this.duration = 10;
    this.paused = true;
    this.ended = false;
    this.readyState = 4;
    this.playCalls = 0;
    this.pauseCalls = 0;
    FakeAudio.last = this;
  }

  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }

  emit(type) {
    for (const fn of this.listeners.get(type) ?? []) fn();
  }

  play() {
    this.playCalls += 1;
    this.paused = false;
    this.ended = false;
    this.emit('play');
    return Promise.resolve();
  }

  pause() {
    this.pauseCalls += 1;
    this.paused = true;
    this.emit('pause');
  }
}
FakeAudio.last = null;

function makeMessage(id, peer, opts = {}) {
  return {
    id,
    mode: opts.mode ?? 'ask',
    status: opts.status ?? 'waiting',
    agent_peer: peer,
    harness: 'agy',
    host: 'dev-box',
    project: 'demo',
    session_title: peer,
    spoken_text: `Message ${id}`,
    lang: 'en',
    voice_id: 'en-GB-Chirp3-HD-Enceladus',
    choices: [],
    audio_url: opts.audio_url ?? `/api/v1/voice/audio/${id}.opus`,
    duration_ms: opts.duration_ms ?? 10000,
    intro_audio_url: opts.intro_audio_url ?? null,
    intro_duration_ms: opts.intro_duration_ms ?? null,
    created_at: opts.created_at ?? '2026-12-23T20:00:00.000Z',
  };
}

/**
 * Generates a speech-like 16 kHz sine frame (~220 Hz, ZCR ≈ 0.0275, crest ≈ 1.41)
 * with exact target RMS amplitude so it passes `isSpeechLikeOnsetFrame` whenever
 * `targetRms >= startThreshold`.
 */
function makeSpeechFrame(targetRms, length = 1024, sampleRate = 16000) {
  const out = new Float32Array(length);
  const peak = targetRms * Math.SQRT2;
  const freq = 220;
  for (let i = 0; i < length; i += 1) {
    out[i] = peak * Math.sin((2 * Math.PI * freq * i) / sampleRate);
  }
  return out;
}

function makeQuietFrame(length = 1024) {
  return new Float32Array(length);
}

/**
 * Generates an impulsive single-subframe click/pop (e.g. keyboard clack or mouse click):
 * high peak localized to ~6 ms (96 samples) within a 1024-sample (64 ms) frame so only 1 of 4
 * subframes has energy.
 */
function makeImpulsiveClickFrame(peak = 0.6, length = 1024, sampleRate = 16000) {
  const out = new Float32Array(length);
  const burstLen = Math.min(96, Math.floor(length / 8));
  for (let i = 0; i < burstLen; i += 1) {
    const env = Math.sin((Math.PI * i) / burstLen);
    out[32 + i] = peak * env * Math.sin((2 * Math.PI * 1400 * i) / sampleRate);
  }
  return out;
}

/**
 * Generates a sine frame at a specific frequency and RMS amplitude (useful for testing
 * sub-100 Hz desk thumps or high-frequency hiss).
 */
function makeToneFrame(targetRms, freq, length = 1024, sampleRate = 16000) {
  const out = new Float32Array(length);
  const peak = targetRms * Math.SQRT2;
  for (let i = 0; i < length; i += 1) {
    out[i] = peak * Math.sin((2 * Math.PI * freq * i) / sampleRate);
  }
  return out;
}

/**
 * Computes audio duration in milliseconds from a 16 kHz 16-bit mono WAV Blob.
 */
function wavDurationMs16k(blob) {
  const pcmBytes = Math.max(0, blob.size - 44);
  const samples = pcmBytes / 2;
  return (samples / 16000) * 1000;
}

function installFakeMicAudioContext(sampleRate = 16000) {
  let processorCallback = null;

  class FakeAudioContext {
    constructor() {
      this.sampleRate = sampleRate;
      this.state = 'running';
      this.destination = {};
    }
    resume() {
      return Promise.resolve();
    }
    close() {
      return Promise.resolve();
    }
    createMediaStreamSource() {
      return { connect() {}, disconnect() {} };
    }
    createScriptProcessor() {
      return {
        connect() {},
        disconnect() {},
        set onaudioprocess(fn) {
          processorCallback = fn;
        },
        get onaudioprocess() {
          return processorCallback;
        },
      };
    }
    createGain() {
      return { gain: { value: 0 }, connect() {}, disconnect() {} };
    }
  }

  globalThis.AudioContext = FakeAudioContext;
  Object.defineProperty(globalThis, 'navigator', {
    configurable: true,
    value: {
      mediaDevices: {
        getUserMedia: async () => ({
          getTracks: () => [{ stop() {} }],
          getAudioTracks: () => [{ addEventListener() {}, stop() {} }],
        }),
      },
    },
  });

  return {
    pushFrame(samples) {
      assert.equal(typeof processorCallback, 'function');
      processorCallback({ inputBuffer: { getChannelData: () => samples } });
    },
  };
}

async function waitMs(ms) {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

let viteServer;
let AudioQueue;
let ContinuousVadEngine;
let isSpeechLikeOnsetFrame;
let VoxLoopStore;

describe('Voice Barge-In (AudioQueue, ContinuousVadEngine, VoxLoopStore)', () => {
  const origAudio = globalThis.Audio;
  const origNavigator = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  const origAudioContext = globalThis.AudioContext;

  before(async () => {
    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      server: { middlewareMode: true, hmr: false },
      appType: 'custom',
      logLevel: 'silent',
    });
    const audioMod = await viteServer.ssrLoadModule('/src/lib/audio.svelte.ts');
    AudioQueue = audioMod.AudioQueue;
    const vadMod = await viteServer.ssrLoadModule('/src/lib/vad.svelte.ts');
    ContinuousVadEngine = vadMod.ContinuousVadEngine;
    isSpeechLikeOnsetFrame = vadMod.isSpeechLikeOnsetFrame;
    const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
    VoxLoopStore = storeMod.VoxLoopStore;
  });

  after(async () => {
    await viteServer?.close();
  });

  beforeEach(() => {
    memoryStorage.clear();
    FakeAudio.last = null;
    globalThis.Audio = FakeAudio;
    delete globalThis.VoxLoopAndroid;
    delete globalThis.__VOXLOOP_NATIVE_ANDROID__;
    Object.defineProperty(globalThis, 'navigator', {
      configurable: true,
      value: {
        onLine: true,
        userAgent: 'Linux x86_64',
        mediaSession: {
          playbackState: 'none',
          setActionHandler() {},
          setPositionState() {},
        },
      },
    });
  });

  afterEach(() => {
    globalThis.Audio = origAudio;
    globalThis.AudioContext = origAudioContext;
    delete globalThis.VoxLoopAndroid;
    delete globalThis.__VOXLOOP_NATIVE_ANDROID__;
    if (origNavigator) {
      Object.defineProperty(globalThis, 'navigator', origNavigator);
    }
  });

  it('pauses mid-body on setUserSpeaking(true), holds queueIds, and resumes with 0.7s rewind after breath delay', async () => {
    const msgA = makeMessage('msg-a', 'agent-a');
    const msgB = makeMessage('msg-b', 'agent-b');
    const msgs = new Map([
      [msgA.id, msgA],
      [msgB.id, msgB],
    ]);
    const finished = [];

    const queue = new AudioQueue({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getMessage: (id) => msgs.get(id),
      getSelectedMessage: () => msgA,
      onAutoFocusMessage: () => {},
      onPlaybackFinished: (id) => finished.push(id),
    });

    queue.enqueueIncoming(msgA);
    queue.enqueueIncoming(msgB);
    assert.equal(queue.currentMessageId, 'msg-a');
    assert.equal(queue.currentPhase, 'body');
    assert.equal(queue.isPlaying, true);
    assert.deepEqual(queue.queueIds, ['msg-b']);

    // Simulate playback reaching 4.2s
    FakeAudio.last.currentTime = 4.2;
    FakeAudio.last.emit('timeupdate');
    assert.equal(queue.currentTime, 4.2);

    // User speaks -> immediate pause preserving position and queue
    queue.setUserSpeaking(true);
    assert.equal(queue.pausedForUserSpeech, true);
    assert.equal(queue.isPlaying, false);
    assert.equal(FakeAudio.last.paused, true);
    assert.equal(queue.currentMessageId, 'msg-a');
    assert.equal(queue.currentPhase, 'body');
    assert.equal(FakeAudio.last.currentTime, 4.2);
    assert.deepEqual(queue.queueIds, ['msg-b']);
    assert.equal(queue.getPendingPlaybackIds().has('msg-a'), true);
    assert.equal(queue.getPendingPlaybackIds().has('msg-b'), true);

    // User finishes speaking -> does NOT resume immediately before breath delay
    queue.setUserSpeaking(false);
    assert.equal(queue.isPlaying, false);
    assert.equal(queue.pausedForUserSpeech, true);

    // After 250ms breath delay -> resumes msg-a rewound by 0.7s (3.5s), still holding msg-b
    await waitMs(300);
    assert.equal(queue.pausedForUserSpeech, false);
    assert.equal(queue.currentMessageId, 'msg-a');
    assert.equal(queue.currentPhase, 'body');
    assert.equal(queue.isPlaying, true);
    assert.equal(FakeAudio.last.paused, false);
    assert.ok(
      Math.abs(FakeAudio.last.currentTime - 3.5) < 0.001,
      `expected ~3.5s rewind, got ${FakeAudio.last.currentTime}`,
    );
    assert.deepEqual(queue.queueIds, ['msg-b']);

    // Once resumed msg-a finishes, queue advances to msg-b
    FakeAudio.last.ended = true;
    FakeAudio.last.emit('ended');
    assert.deepEqual(finished, ['msg-a']);
    assert.equal(queue.currentMessageId, 'msg-b');
    assert.equal(queue.isPlaying, true);
    assert.deepEqual(queue.queueIds, []);

    queue.destroy();
  });

  it('pauses mid-intro into awaiting_body and resumes cleanly into message body', async () => {
    const msgA = makeMessage('msg-intro', 'agent-a', {
      intro_audio_url: '/api/v1/voice/audio/intro-a.opus',
      intro_duration_ms: 1500,
    });
    const msgs = new Map([[msgA.id, msgA]]);

    const queue = new AudioQueue({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getMessage: (id) => msgs.get(id),
      getSelectedMessage: () => msgA,
      onAutoFocusMessage: () => {},
    });

    queue.enqueueIncoming(msgA);
    assert.equal(queue.currentPhase, 'intro');
    assert.equal(queue.isPlaying, true);

    queue.setUserSpeaking(true);
    assert.equal(queue.pausedForUserSpeech, true);
    assert.equal(queue.currentPhase, 'awaiting_body');
    assert.equal(FakeAudio.last.paused, true);

    queue.setUserSpeaking(false);
    await waitMs(300);

    assert.equal(queue.pausedForUserSpeech, false);
    assert.equal(queue.currentMessageId, 'msg-intro');
    assert.equal(queue.currentPhase, 'body');
    assert.equal(queue.isPlaying, true);
    assert.match(FakeAudio.last.src, /msg-intro\.opus$/);

    queue.destroy();
  });

  it('cancelIfCurrent(id) while paused mid-body discards paused clip and advances to next queued clip once userSpeaking clears', async () => {
    const msgA = makeMessage('msg-a', 'agent-a');
    const msgB = makeMessage('msg-b', 'agent-b');
    const msgs = new Map([
      [msgA.id, msgA],
      [msgB.id, msgB],
    ]);

    const queue = new AudioQueue({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getMessage: (id) => msgs.get(id),
      getSelectedMessage: () => msgA,
      onAutoFocusMessage: () => {},
    });

    queue.enqueueIncoming(msgA);
    queue.enqueueIncoming(msgB);
    FakeAudio.last.currentTime = 3.0;

    // User barges in on msg-a
    queue.setUserSpeaking(true);
    assert.equal(queue.pausedForUserSpeech, true);
    assert.equal(queue.currentMessageId, 'msg-a');
    const playCallsBeforeCancel = FakeAudio.last.playCalls;

    // User's reply resolves msg-a while userSpeaking (e.g. sending/preview) is still active
    msgA.status = 'replied';
    queue.cancelIfCurrent('msg-a');

    assert.equal(queue.pausedForUserSpeech, false);
    assert.equal(queue.currentMessageId, null);
    assert.equal(queue.currentPhase, 'idle');
    assert.equal(queue.isPlaying, false);
    assert.equal(FakeAudio.last.paused, true);
    assert.equal(FakeAudio.last.currentTime, 0);
    assert.deepEqual(queue.queueIds, ['msg-b']);
    assert.equal(FakeAudio.last.playCalls, playCallsBeforeCancel, 'must hold msg-b while userSpeaking is true');

    // Once userSpeaking clears + breath delay -> plays msg-b directly, never msg-a
    queue.setUserSpeaking(false);
    await waitMs(300);

    assert.equal(queue.currentMessageId, 'msg-b');
    assert.equal(queue.currentPhase, 'body');
    assert.equal(queue.isPlaying, true);
    assert.match(FakeAudio.last.src, /msg-b\.opus$/);
    assert.deepEqual(queue.queueIds, []);

    queue.destroy();
  });

  it('setRecordingHold(true) pauses mid-body and holds resume across PTT preview until userSpeaking clears; manual pause clears pausedForUserSpeech', async () => {
    const msgA = makeMessage('msg-a', 'agent-a');
    const msgs = new Map([[msgA.id, msgA]]);

    const queue = new AudioQueue({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getMessage: (id) => msgs.get(id),
      getSelectedMessage: () => msgA,
      onAutoFocusMessage: () => {},
    });

    queue.enqueueIncoming(msgA);
    FakeAudio.last.currentTime = 2.5;

    // PTT press starts recording + sets userSpeaking
    queue.setRecordingHold(true);
    queue.setUserSpeaking(true);
    assert.equal(queue.pausedForUserSpeech, true);
    assert.equal(FakeAudio.last.paused, true);

    // PTT recording stops, enters transcribing/preview (recordingHold=false, userSpeaking=true)
    queue.setRecordingHold(false);
    await waitMs(300);
    assert.equal(queue.isPlaying, false, 'must NOT resume while PTT transcribing/preview keeps userSpeaking=true');
    assert.equal(queue.pausedForUserSpeech, true);

    // PTT preview cancelled -> userSpeaking=false -> resumes with 0.7s rewind (1.8s)
    queue.setUserSpeaking(false);
    await waitMs(300);
    assert.equal(queue.isPlaying, true);
    assert.equal(queue.pausedForUserSpeech, false);
    assert.ok(Math.abs(FakeAudio.last.currentTime - 1.8) < 0.001);

    // Manual pause during userSpeaking clears pausedForUserSpeech so it won't auto-resume
    queue.setUserSpeaking(true);
    assert.equal(queue.pausedForUserSpeech, true);
    queue.pause();
    assert.equal(queue.pausedForUserSpeech, false);
    queue.setUserSpeaking(false);
    await waitMs(300);
    assert.equal(queue.isPlaying, false, 'manual pause must not auto-resume after speech ends');

    queue.destroy();
  });

  it('ContinuousVadEngine gates agent speech when barge-in is off, and triggers responsive barge-in (~180-200ms) with 1.15x threshold and 1-frame dip tolerance when on', async () => {
    const { pushFrame } = installFakeMicAudioContext(16000);

    // --- Case 1: Barge-in OFF -> enters echo gate while agent speaks + enforces 450ms cooldown ---
    let agentSpeaking = true;
    let bargeIn = false;
    let speechStarts = 0;

    const vadOff = new ContinuousVadEngine({
      getSilenceMs: () => 2000,
      getSensitivity: () => 'medium',
      isAgentSpeaking: () => agentSpeaking,
      isBargeInEnabled: () => bargeIn,
      onSpeechStart: () => {
        speechStarts += 1;
      },
      onUtterance: () => {},
    });

    await vadOff.start();
    assert.equal(vadOff.phase, 'gated');

    const loudFrame = makeSpeechFrame(0.08);
    for (let i = 0; i < 8; i += 1) {
      pushFrame(loudFrame);
    }
    assert.equal(vadOff.phase, 'gated');
    assert.equal(speechStarts, 0);

    // Right after agent stops speaking, 450ms echo cooldown still gates frames
    agentSpeaking = false;
    for (let i = 0; i < 6; i += 1) {
      pushFrame(loudFrame);
    }
    assert.equal(vadOff.phase, 'gated', 'should remain gated during 450ms cooldown when barge-in is off');
    assert.equal(speechStarts, 0);
    vadOff.destroy();

    // --- Case 2: Barge-in ON -> responsive 180ms onset + 1.15x threshold + 1-frame consonant dip tolerance ---
    agentSpeaking = true;
    bargeIn = true;
    speechStarts = 0;

    const vadOn = new ContinuousVadEngine({
      getSilenceMs: () => 2000,
      getSensitivity: () => 'medium', // startup base = max(0.018, 0.008 * 2.8) = 0.0224 -> 1.15x = 0.02576
      isAgentSpeaking: () => agentSpeaking,
      isBargeInEnabled: () => bargeIn,
      onSpeechStart: () => {
        speechStarts += 1;
        // Simulate MainApp immediately pausing audio on speech start
        agentSpeaking = false;
      },
      onUtterance: () => {},
    });

    await vadOn.start();
    assert.equal(vadOn.phase, 'listening', 'barge-in on must stay listening even when agent is speaking');

    // Soft bleed frame (RMS 0.024): above normal 0.0224 threshold, below 1.15x (0.02576) barge-in threshold
    const softBleedFrame = makeSpeechFrame(0.024);
    for (let i = 0; i < 8; i += 1) {
      pushFrame(softBleedFrame);
    }
    assert.equal(vadOn.phase, 'listening', 'soft bleed below 1.15x threshold must not trigger barge-in');
    assert.equal(speechStarts, 0);

    // Normal speaking voice (RMS 0.032) with a 1-frame consonant dip inside the onset window:
    // 1 speech (64ms) + 1 dip (still 64ms) + 1 speech (128ms) -> not yet >= 180ms;
    // 3rd speech frame reaches 192ms -> triggers barge-in!
    const normalVoiceFrame = makeSpeechFrame(0.032);
    pushFrame(makeQuietFrame());
    pushFrame(makeQuietFrame());
    pushFrame(normalVoiceFrame); // 64ms
    pushFrame(makeQuietFrame()); // 1-frame consonant dip (tolerated)
    pushFrame(normalVoiceFrame); // 128ms
    assert.equal(vadOn.phase, 'listening', '128ms accumulated speech must not yet confirm barge-in (< 180ms)');
    assert.equal(speechStarts, 0);

    pushFrame(normalVoiceFrame); // 192ms >= 180ms -> barge-in confirmed!
    assert.equal(vadOn.phase, 'speaking');
    assert.equal(speechStarts, 1);
    assert.equal(agentSpeaking, false);

    // Two consecutive non-speech frames must still reset onset rather than accumulating across silence
    vadOn.cancelCurrentUtterance();
    // Fresh instance to avoid cancel cooldown
    vadOn.destroy();

    agentSpeaking = true;
    speechStarts = 0;
    const vadReset = new ContinuousVadEngine({
      getSilenceMs: () => 2000,
      getSensitivity: () => 'medium',
      isAgentSpeaking: () => agentSpeaking,
      isBargeInEnabled: () => true,
      onSpeechStart: () => {
        speechStarts += 1;
      },
      onUtterance: () => {},
    });
    await vadReset.start();

    pushFrame(normalVoiceFrame); // 64ms
    pushFrame(normalVoiceFrame); // 128ms
    pushFrame(makeQuietFrame()); // dip 1 (tolerated)
    pushFrame(makeQuietFrame()); // dip 2 -> resets onset!
    pushFrame(normalVoiceFrame); // fresh 64ms (would have triggered if onset had not reset)
    assert.equal(vadReset.phase, 'listening', 'two consecutive quiet frames must reset onset accumulator');
    assert.equal(speechStarts, 0);
    pushFrame(normalVoiceFrame); // 128ms
    assert.equal(vadReset.phase, 'listening');
    pushFrame(normalVoiceFrame); // 192ms -> triggers now
    assert.equal(vadReset.phase, 'speaking');
    assert.equal(speechStarts, 1);
    vadReset.destroy();
  });

  it('ContinuousVadEngine trims pre-roll to <= 120ms on barge-in while keeping >= 750ms pre-roll in quiet-room speech (preserving opening short words across a 450ms pause)', async () => {
    const readWavSamples16k = async (blob) => {
      const buf = await blob.arrayBuffer();
      const view = new DataView(buf);
      const count = Math.max(0, Math.floor((buf.byteLength - 44) / 2));
      const out = new Float32Array(count);
      for (let i = 0; i < count; i += 1) {
        out[i] = view.getInt16(44 + i * 2, true) / 0x8000;
      }
      return out;
    };
    const windowRms = (samples, startIdx, endIdx) => {
      let sumSq = 0;
      const len = Math.max(1, endIdx - startIdx);
      for (let i = startIdx; i < endIdx; i += 1) {
        sumSq += samples[i] * samples[i];
      }
      return Math.sqrt(sumSq / len);
    };

    // --- 16 kHz sample rate (64 ms/frame) ---
    {
      const { pushFrame } = installFakeMicAudioContext(16000);
      const agentBleedFrame = makeSpeechFrame(0.012); // below startThreshold, accumulates in pre-roll
      const speechFrame = makeSpeechFrame(0.08);

      // 1) Barge-in utterance: 16 bleed pre-roll frames (1024ms) + 3 onset frames (192ms) + 2 speech frames (128ms)
      let agentSpeaking = true;
      const bargeInBlobs = [];
      const vadBargeIn = new ContinuousVadEngine({
        getSilenceMs: () => 2000,
        getSensitivity: () => 'medium',
        isAgentSpeaking: () => agentSpeaking,
        isBargeInEnabled: () => true,
        onSpeechStart: () => {
          agentSpeaking = false;
        },
        onUtterance: (blob) => bargeInBlobs.push(blob),
      });
      await vadBargeIn.start();
      for (let i = 0; i < 16; i += 1) {
        pushFrame(agentBleedFrame);
      }
      for (let i = 0; i < 3; i += 1) {
        pushFrame(speechFrame);
      }
      assert.equal(vadBargeIn.phase, 'speaking');
      pushFrame(speechFrame);
      pushFrame(speechFrame);
      assert.equal(vadBargeIn.flushCurrentUtterance(), true);
      assert.equal(bargeInBlobs.length, 1);

      const bargeInSpeechMs = 5 * 64; // 320ms
      const bargeInPreRollMs = wavDurationMs16k(bargeInBlobs[0]) - bargeInSpeechMs;
      assert.ok(
        bargeInPreRollMs > 0 && bargeInPreRollMs <= 120,
        `expected barge-in pre-roll in (0, 120] ms, got ${bargeInPreRollMs} ms`,
      );
      vadBargeIn.destroy();

      // 2) Quiet-room utterance: 16 pre-roll frames (1024ms -> capped to >= 750ms) + 3 onset frames (192ms on medium) + 2 speech frames (128ms)
      const quietBlobs = [];
      const vadQuiet = new ContinuousVadEngine({
        getSilenceMs: () => 2000,
        getSensitivity: () => 'medium',
        isAgentSpeaking: () => false,
        isBargeInEnabled: () => true,
        onUtterance: (blob) => quietBlobs.push(blob),
      });
      await vadQuiet.start();
      for (let i = 0; i < 16; i += 1) {
        pushFrame(makeQuietFrame());
      }
      for (let i = 0; i < 3; i += 1) {
        pushFrame(speechFrame);
      }
      assert.equal(vadQuiet.phase, 'speaking');
      pushFrame(speechFrame);
      pushFrame(speechFrame);
      assert.equal(vadQuiet.flushCurrentUtterance(), true);
      assert.equal(quietBlobs.length, 1);

      const quietSpeechMs = 5 * 64; // 320ms
      const quietPreRollMs = wavDurationMs16k(quietBlobs[0]) - quietSpeechMs;
      assert.ok(
        quietPreRollMs >= 750,
        `expected quiet-room pre-roll >= 750 ms, got ${quietPreRollMs} ms`,
      );
      vadQuiet.destroy();

      // 3) Opening short word (2 frames = 128ms, below medium 160ms onset) + 448ms pause (7 quiet frames)
      //    followed by rest of sentence (5 speech frames = 320ms): opening word MUST remain in emitted WAV.
      const openingWordBlobs = [];
      const vadOpening = new ContinuousVadEngine({
        getSilenceMs: () => 2000,
        getSensitivity: () => 'medium',
        isAgentSpeaking: () => false,
        isBargeInEnabled: () => true,
        onUtterance: (blob) => openingWordBlobs.push(blob),
      });
      await vadOpening.start();
      // Background quiet lead-in
      for (let i = 0; i < 4; i += 1) {
        pushFrame(makeQuietFrame());
      }
      // Short opening name/word (2 frames = 128ms < 160ms medium onset)
      const openingWordFrame = makeSpeechFrame(0.07);
      pushFrame(openingWordFrame);
      pushFrame(openingWordFrame);
      assert.equal(vadOpening.phase, 'listening', '128ms opening word alone should still be in onset/listening on medium');
      // ~450ms natural pause after name (7 frames = 448ms)
      for (let i = 0; i < 7; i += 1) {
        pushFrame(makeQuietFrame());
      }
      assert.equal(vadOpening.phase, 'listening');
      // Rest of sentence (3 onset frames = 192ms >= 160ms, plus 2 more speech frames)
      for (let i = 0; i < 5; i += 1) {
        pushFrame(speechFrame);
      }
      assert.equal(vadOpening.phase, 'speaking');
      assert.equal(vadOpening.flushCurrentUtterance(), true);
      assert.equal(openingWordBlobs.length, 1);

      const wavSamples = await readWavSamples16k(openingWordBlobs[0]);
      // Total pre-roll kept is capped to 12 frames (768ms). The 9 frames immediately before the main sentence
      // are [2 opening-word frames, 7 pause frames], so the opening word starts at (totalFrames - 14) * 1024.
      const totalFrames = Math.round(wavSamples.length / 1024);
      assert.ok(totalFrames >= 14, `expected >= 14 frames (opening word + 448ms pause + sentence), got ${totalFrames}`);
      const openingStartFrame = totalFrames - 14;
      const openingRms = windowRms(
        wavSamples,
        openingStartFrame * 1024,
        (openingStartFrame + 2) * 1024,
      );
      const pauseRms = windowRms(
        wavSamples,
        (openingStartFrame + 2) * 1024,
        (openingStartFrame + 9) * 1024,
      );
      const sentenceRms = windowRms(
        wavSamples,
        (openingStartFrame + 9) * 1024,
        totalFrames * 1024,
      );
      assert.ok(openingRms > 0.05, `opening word energy should be preserved in WAV pre-roll, got RMS ${openingRms.toFixed(4)}`);
      assert.ok(pauseRms < 0.005, `448ms pause between opening word and sentence should remain quiet, got RMS ${pauseRms.toFixed(4)}`);
      assert.ok(sentenceRms > 0.06, `main sentence energy should be present, got RMS ${sentenceRms.toFixed(4)}`);
      vadOpening.destroy();
    }

    // --- 48 kHz sample rate (21.33 ms/frame): confirms multi-frame tail stays <= 120 ms on barge-in and >= 750 ms in quiet room ---
    {
      const { pushFrame } = installFakeMicAudioContext(48000);
      const frameMs = (1024 / 48000) * 1000;
      const agentBleedFrame = makeSpeechFrame(0.012, 1024, 48000);
      const speechFrame = makeSpeechFrame(0.08, 1024, 48000);

      let agentSpeaking = true;
      const bargeInBlobs = [];
      const vad48k = new ContinuousVadEngine({
        getSilenceMs: () => 2000,
        getSensitivity: () => 'medium',
        isAgentSpeaking: () => agentSpeaking,
        isBargeInEnabled: () => true,
        onSpeechStart: () => {
          agentSpeaking = false;
        },
        onUtterance: (blob) => bargeInBlobs.push(blob),
      });
      await vad48k.start();
      for (let i = 0; i < 40; i += 1) {
        pushFrame(agentBleedFrame);
      }
      const onsetFramesNeeded = Math.ceil(180 / frameMs); // 9 frames = 192ms
      const extraSpeechFrames = 3; // total 12 frames = 256ms >= 220ms MIN_UTTERANCE_MS
      for (let i = 0; i < onsetFramesNeeded; i += 1) {
        pushFrame(speechFrame);
      }
      assert.equal(vad48k.phase, 'speaking');
      for (let i = 0; i < extraSpeechFrames; i += 1) {
        pushFrame(speechFrame);
      }
      assert.equal(vad48k.flushCurrentUtterance(), true);
      assert.equal(bargeInBlobs.length, 1);

      const speechMs = (onsetFramesNeeded + extraSpeechFrames) * frameMs;
      const preRollMs = wavDurationMs16k(bargeInBlobs[0]) - speechMs;
      assert.ok(
        preRollMs >= 80 && preRollMs <= 120.5,
        `expected 48 kHz barge-in pre-roll in [80, 120] ms, got ${preRollMs.toFixed(1)} ms`,
      );
      vad48k.destroy();
    }
  });

  it('still rejects impulsive single-frame clicks, desk thumps, and high-frequency hiss in both barge-in and quiet-room modes', async () => {
    const clickFrame = makeImpulsiveClickFrame(0.7, 1024, 16000);
    const deskThumpFrame = makeToneFrame(0.12, 40, 1024, 16000); // ZCR ≈ 0.005 < 0.015
    const hissFrame = makeToneFrame(0.12, 4000, 1024, 16000); // ZCR ≈ 0.50 > 0.36

    const computeRms = (arr) => {
      let s = 0;
      for (let i = 0; i < arr.length; i += 1) s += arr[i] * arr[i];
      return Math.sqrt(s / arr.length);
    };

    assert.equal(
      isSpeechLikeOnsetFrame(clickFrame, computeRms(clickFrame), 0.018, 16000),
      false,
      'single-subframe impulsive click must be rejected by onset classifier',
    );
    assert.equal(
      isSpeechLikeOnsetFrame(deskThumpFrame, computeRms(deskThumpFrame), 0.018, 16000),
      false,
      'sub-100 Hz desk thump must be rejected by ZCR floor',
    );
    assert.equal(
      isSpeechLikeOnsetFrame(hissFrame, computeRms(hissFrame), 0.018, 16000),
      false,
      'high-frequency hiss must be rejected by ZCR ceiling',
    );

    // Speech starting halfway through a frame (2 of 4 subframes active) passes with relaxed 2/4 steadiness
    const halfFrameSpeech = new Float32Array(1024);
    const tail = makeToneFrame(0.08, 440, 512, 16000);
    halfFrameSpeech.set(tail, 512);
    assert.equal(
      isSpeechLikeOnsetFrame(halfFrameSpeech, computeRms(halfFrameSpeech), 0.018, 16000),
      true,
      'speech starting mid-frame (2/4 active subframes) should pass onset classifier',
    );

    // Feed bursts of clicks/thumps/hiss into ContinuousVadEngine under both barge-in and quiet-room modes
    for (const agentSpeaking of [true, false]) {
      const { pushFrame } = installFakeMicAudioContext(16000);
      let speechStarts = 0;
      const vad = new ContinuousVadEngine({
        getSilenceMs: () => 2000,
        getSensitivity: () => 'high',
        isAgentSpeaking: () => agentSpeaking,
        isBargeInEnabled: () => true,
        onSpeechStart: () => {
          speechStarts += 1;
        },
        onUtterance: () => {},
      });
      await vad.start();

      for (let i = 0; i < 8; i += 1) {
        pushFrame(clickFrame);
      }
      for (let i = 0; i < 8; i += 1) {
        pushFrame(deskThumpFrame);
      }
      for (let i = 0; i < 8; i += 1) {
        pushFrame(hissFrame);
      }
      // Single isolated speech-like pop followed by silence must also never trigger
      pushFrame(makeSpeechFrame(0.09));
      pushFrame(makeQuietFrame());
      pushFrame(makeQuietFrame());

      assert.equal(
        vad.phase,
        'listening',
        `impulsive noise must not trigger speaking (agentSpeaking=${agentSpeaking})`,
      );
      assert.equal(speechStarts, 0);
      vad.destroy();
    }
  });

  it('VoxLoopStore persists bargeInEnabled to localStorage and syncs androidBargeInMode with VoxLoopAndroid bridge', () => {
    // Web / Desktop default = true
    const webStore = new VoxLoopStore();
    assert.equal(webStore.bargeInEnabled, true);
    assert.equal(webStore.androidBargeInMode, 'headphones');

    webStore.setBargeInEnabled(false);
    assert.equal(webStore.bargeInEnabled, false);
    assert.equal(localStorage.getItem('voxloop_barge_in_enabled'), 'false');
    webStore.destroy();

    // Reload picks up persisted value
    const reloaded = new VoxLoopStore();
    assert.equal(reloaded.bargeInEnabled, false);
    reloaded.setBargeInEnabled(true);
    assert.equal(localStorage.getItem('voxloop_barge_in_enabled'), 'true');
    reloaded.destroy();

    // Older Android APK without getBargeInMode defaults gracefully to 'headphones'
    globalThis.VoxLoopAndroid = { getVersion: () => '0.3.20' };
    const oldAndroidStore = new VoxLoopStore();
    assert.equal(oldAndroidStore.androidBargeInMode, 'headphones');
    oldAndroidStore.destroy();

    // New Android APK with getBargeInMode / setBargeInMode
    let nativeMode = 'always';
    const writes = [];
    globalThis.VoxLoopAndroid = {
      getBargeInMode: () => nativeMode,
      setBargeInMode: (mode) => {
        nativeMode = mode;
        writes.push(mode);
      },
    };
    const androidStore = new VoxLoopStore();
    assert.equal(androidStore.androidBargeInMode, 'always');

    androidStore.setAndroidBargeInMode('off');
    assert.equal(androidStore.androidBargeInMode, 'off');
    assert.deepEqual(writes, ['off']);

    nativeMode = 'headphones';
    androidStore.refreshAndroidBargeInMode();
    assert.equal(androidStore.androidBargeInMode, 'headphones');
    androidStore.destroy();
  });
});
