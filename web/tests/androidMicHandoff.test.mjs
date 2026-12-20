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
  documentElement: { dataset: {} },
};

globalThis.window = globalThis;
globalThis.location = { search: '', origin: 'http://127.0.0.1:8787', href: 'http://127.0.0.1:8787/' };

class FakeMediaRecorder {
  static isTypeSupported() {
    return true;
  }
  constructor(stream, opts = {}) {
    this.stream = stream;
    this.mimeType = opts.mimeType || 'audio/webm;codecs=opus';
    this.state = 'inactive';
    this.ondataavailable = null;
    this.onerror = null;
    this.onstop = null;
    FakeMediaRecorder.lastInstance = this;
  }
  start() {
    this.state = 'recording';
  }
  stop() {
    this.state = 'inactive';
    const payload = new Uint8Array(1024).fill(1);
    this.ondataavailable?.({ data: new Blob([payload], { type: this.mimeType }) });
    this.onstop?.();
  }
}
FakeMediaRecorder.lastInstance = null;
globalThis.MediaRecorder = FakeMediaRecorder;

class FakeScriptProcessorNode {
  constructor() {
    this.onaudioprocess = null;
  }
  connect() {}
  disconnect() {}
}

class FakeAudioContext {
  constructor(opts = {}) {
    this.sampleRate = opts.sampleRate || 16000;
    this.state = 'running';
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
  createAnalyser() {
    return {
      fftSize: 64,
      smoothingTimeConstant: 0.68,
      frequencyBinCount: 32,
      connect() {},
      disconnect() {},
      getByteFrequencyData(arr) {
        arr.fill(40);
      },
    };
  }
  createScriptProcessor() {
    return new FakeScriptProcessorNode();
  }
  createGain() {
    return { gain: { value: 0 }, connect() {}, disconnect() {} };
  }
  get destination() {
    return {};
  }
}
globalThis.AudioContext = FakeAudioContext;

function makePttHooks() {
  return {
    getBaseUrl: () => 'http://127.0.0.1:8787',
    getPreviewSecs: () => 3,
    getStripFillers: () => false,
    captureVoiceTarget: () => ({
      composerMode: 'reply',
      replyMessage: null,
      pinnedDispatchTarget: null,
      stickyTarget: null,
      stickySession: null,
      capturedAt: Date.now(),
    }),
    canCommitReply: () => false,
    getSessions: () => [],
    refreshSessions: async () => [],
    canRecord: () => true,
    onBeforeRecord: () => {},
    onCommitReply: async () => true,
    onCommitDispatch: async () => true,
  };
}

let viteServer;
let PttController;
let recordWavClip;
let ContinuousVadEngine;

describe('Native Android WebView mic handoff', () => {
  const originalFetch = globalThis.fetch;
  let events = [];
  let getUserMediaImpl = null;

  function makeTrackedStream(label = 'track') {
    const track = {
      stop() {
        events.push(`track.stop:${label}`);
      },
      addEventListener() {},
    };
    return {
      getTracks: () => [track],
      getAudioTracks: () => [track],
    };
  }

  before(async () => {
    Object.defineProperty(globalThis, 'navigator', {
      configurable: true,
      value: {
        onLine: true,
        userAgent: 'Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36',
        mediaDevices: {
          getUserMedia: (...args) => {
            events.push('getUserMedia');
            return getUserMediaImpl(...args);
          },
        },
      },
    });

    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      server: { middlewareMode: true },
      appType: 'custom',
      logLevel: 'silent',
    });

    const pttMod = await viteServer.ssrLoadModule('/src/lib/ptt.svelte.ts');
    const vadMod = await viteServer.ssrLoadModule('/src/lib/vad.svelte.ts');
    PttController = pttMod.PttController;
    recordWavClip = vadMod.recordWavClip;
    ContinuousVadEngine = vadMod.ContinuousVadEngine;
  });

  after(async () => {
    if (viteServer) {
      await viteServer.close();
    }
  });

  beforeEach(() => {
    memoryStorage.clear();
    events = [];
    getUserMediaImpl = async () => makeTrackedStream('default');
    globalThis.__VOXLOOP_NATIVE_ANDROID__ = true;
    globalThis.VoxLoopAndroid = {
      setWebMicActive(active) {
        events.push(`setWebMicActive:${active}`);
      },
    };
    globalThis.fetch = async () =>
      new Response(
        JSON.stringify({
          text: 'hello',
          duration_ms: 500,
          inference_ms: 40,
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
  });

  afterEach(() => {
    globalThis.fetch = originalFetch;
    delete globalThis.__VOXLOOP_NATIVE_ANDROID__;
    delete globalThis.VoxLoopAndroid;
  });

  it('PttController claims native mic before getUserMedia and releases exactly once after tracks stop', async () => {
    const ptt = new PttController(makePttHooks());
    let claimedAt = 0;
    let gumAt = 0;
    globalThis.VoxLoopAndroid = {
      setWebMicActive(active) {
        if (active) claimedAt = performance.now();
        events.push(`setWebMicActive:${active}`);
      },
    };
    getUserMediaImpl = async () => {
      gumAt = performance.now();
      return makeTrackedStream('ptt');
    };

    await ptt.startExternal();
    assert.equal(ptt.phase, 'recording');
    assert.ok(gumAt - claimedAt >= 65, `expected settle delay before getUserMedia, got ${gumAt - claimedAt}ms`);

    ptt.cancelRecording();
    assert.equal(ptt.phase, 'idle');

    // Calling destroy/cancel again must never double-release
    ptt.destroy();

    assert.deepEqual(events, [
      'setWebMicActive:true',
      'getUserMedia',
      'track.stop:ptt',
      'setWebMicActive:false',
    ]);
  });

  it('PttController releases native mic when getUserMedia rejects', async () => {
    const ptt = new PttController(makePttHooks());
    getUserMediaImpl = async () => {
      throw new Error('NotAllowedError: Permission denied');
    };

    await ptt.startExternal();
    assert.equal(ptt.phase, 'idle');
    assert.match(ptt.error ?? '', /permission denied/i);

    assert.deepEqual(events, [
      'setWebMicActive:true',
      'getUserMedia',
      'setWebMicActive:false',
    ]);
  });

  it('PttController stops late tracks before releasing native mic when cancelled during getUserMedia', async () => {
    const ptt = new PttController(makePttHooks());
    let resolveStream;
    getUserMediaImpl = () =>
      new Promise((resolve) => {
        resolveStream = resolve;
      });

    const startPromise = ptt.startExternal();
    // Wait for settle delay + getUserMedia call
    await new Promise((r) => setTimeout(r, 110));
    assert.deepEqual(events, ['setWebMicActive:true', 'getUserMedia']);

    ptt.cancelRecording();
    // Must not release before the in-flight getUserMedia settles and stops its tracks
    assert.deepEqual(events, ['setWebMicActive:true', 'getUserMedia']);

    resolveStream(makeTrackedStream('late-ptt'));
    await startPromise;

    assert.deepEqual(events, [
      'setWebMicActive:true',
      'getUserMedia',
      'track.stop:late-ptt',
      'setWebMicActive:false',
    ]);
  });

  it('recordWavClip claims before getUserMedia and releases after tracks stop on completion and error', async () => {
    getUserMediaImpl = async () => makeTrackedStream('clip');
    const blob = await recordWavClip(40);
    assert.equal(blob.type, 'audio/wav');
    assert.deepEqual(events, [
      'setWebMicActive:true',
      'getUserMedia',
      'track.stop:clip',
      'setWebMicActive:false',
    ]);

    events = [];
    getUserMediaImpl = async () => {
      throw new Error('NotReadableError: mic busy');
    };
    await assert.rejects(() => recordWavClip(40), /mic busy/);
    assert.deepEqual(events, [
      'setWebMicActive:true',
      'getUserMedia',
      'setWebMicActive:false',
    ]);

    events = [];
    getUserMediaImpl = async () => makeTrackedStream('abort-clip');
    const ac = new AbortController();
    const recPromise = recordWavClip(2000, { signal: ac.signal });
    await new Promise((r) => setTimeout(r, 110));
    ac.abort();
    await assert.rejects(() => recPromise, /Recording cancelled/);
    assert.deepEqual(events, [
      'setWebMicActive:true',
      'getUserMedia',
      'track.stop:abort-clip',
      'setWebMicActive:false',
    ]);
  });

  it('ContinuousVadEngine.start is a safe no-op on native Android', async () => {
    const vad = new ContinuousVadEngine({
      getSilenceMs: () => 1800,
      getSensitivity: () => 'medium',
      isAgentSpeaking: () => false,
      onUtterance: () => {},
    });

    await vad.start();
    assert.equal(vad.active, false);
    assert.equal(vad.phase, 'off');
    assert.deepEqual(events, []);
  });
});
