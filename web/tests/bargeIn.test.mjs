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

async function waitMs(ms) {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

let viteServer;
let AudioQueue;
let ContinuousVadEngine;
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

  it('ContinuousVadEngine gates agent speech when barge-in is off, and requires stricter threshold & 320ms onset when barge-in is on', async () => {
    let processorCallback = null;

    class FakeAudioContext {
      constructor() {
        this.sampleRate = 16000;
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
        const node = {
          connect() {},
          disconnect() {},
          set onaudioprocess(fn) {
            processorCallback = fn;
          },
          get onaudioprocess() {
            return processorCallback;
          },
        };
        return node;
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

    const pushFrame = (samples) => {
      assert.equal(typeof processorCallback, 'function');
      processorCallback({ inputBuffer: { getChannelData: () => samples } });
    };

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

    // --- Case 2: Barge-in ON -> stays listening during agent speech, requires >= 1.5x threshold & >= 320ms ---
    agentSpeaking = true;
    bargeIn = true;
    speechStarts = 0;

    const vadOn = new ContinuousVadEngine({
      getSilenceMs: () => 2000,
      getSensitivity: () => 'medium', // baseStartThreshold = max(0.024, 0.008 * 2.8) = 0.024 -> 1.5x = 0.036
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

    // Moderate bleed frame (RMS 0.030): above normal 0.024 threshold, below 1.5x (0.036) barge-in threshold
    const softBleedFrame = makeSpeechFrame(0.03);
    for (let i = 0; i < 8; i += 1) {
      pushFrame(softBleedFrame);
    }
    assert.equal(vadOn.phase, 'listening', 'soft speech/bleed below 1.5x threshold must not trigger barge-in');
    assert.equal(speechStarts, 0);

    // Reset with quiet frame, then send 4 loud frames = 256ms (passes normal 256ms, below 320ms barge-in min)
    pushFrame(makeQuietFrame());
    for (let i = 0; i < 4; i += 1) {
      pushFrame(loudFrame);
    }
    assert.equal(vadOn.phase, 'listening', '256ms must not yet confirm barge-in (needs 320ms)');
    assert.equal(speechStarts, 0);

    // 5th loud frame reaches 320ms -> confirms barge-in onset!
    pushFrame(loudFrame);
    assert.equal(vadOn.phase, 'speaking');
    assert.equal(speechStarts, 1);
    assert.equal(agentSpeaking, false);

    vadOn.destroy();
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
