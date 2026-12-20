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

class FakeAudioElement {
  static instances = [];

  constructor() {
    this._src = '';
    this.defaultPlaybackRate = 1;
    this.playbackRate = 1;
    this.preservesPitch = false;
    this.webkitPreservesPitch = false;
    this.volume = 1;
    this.preload = '';
    this.currentTime = 0;
    this.duration = 4;
    this.paused = true;
    this.ended = false;
    this.readyState = 4;
    this.listeners = new Map();
    this.playCalls = [];
    this.simulateEngineResetOnPlay = false;
    FakeAudioElement.instances.push(this);
  }

  get src() {
    return this._src;
  }

  set src(value) {
    this._src = String(value);
    // Spec behavior in Chromium/WebKit: changing src resets playbackRate to defaultPlaybackRate.
    this.playbackRate = this.defaultPlaybackRate;
    this.ended = false;
  }

  addEventListener(type, fn) {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(fn);
  }

  removeEventListener(type, fn) {
    this.listeners.get(type)?.delete(fn);
  }

  dispatch(type) {
    for (const fn of [...(this.listeners.get(type) ?? [])]) {
      fn({ type });
    }
  }

  play() {
    this.paused = false;
    this.ended = false;
    const rateAtPlayCall = this.playbackRate;
    const defaultRateAtPlayCall = this.defaultPlaybackRate;
    this.playCalls.push({
      src: this._src,
      playbackRate: rateAtPlayCall,
      defaultPlaybackRate: defaultRateAtPlayCall,
      preservesPitch: this.preservesPitch,
    });

    if (this.simulateEngineResetOnPlay) {
      // Simulate WebKit/Chromium pipeline resetting playbackRate to 1.0 across media transitions.
      this.playbackRate = 1;
    }
    this.dispatch('loadedmetadata');
    if (this.simulateEngineResetOnPlay) {
      this.playbackRate = 1;
    }
    this.dispatch('play');
    if (this.simulateEngineResetOnPlay) {
      this.playbackRate = 1;
    }
    this.dispatch('playing');
    if (this.simulateEngineResetOnPlay) {
      this.playbackRate = 1;
    }
    return Promise.resolve();
  }

  pause() {
    this.paused = true;
    this.dispatch('pause');
  }

  finish() {
    this.paused = true;
    this.ended = true;
    this.dispatch('ended');
  }
}

async function flushMicrotasks(rounds = 4) {
  for (let i = 0; i < rounds; i += 1) {
    await new Promise((r) => setTimeout(r, 0));
  }
}

function makeMessage(id, overrides = {}) {
  return {
    id,
    mode: 'notify',
    status: 'waiting',
    agent_peer: 'agent-alpha',
    harness: 'agy',
    host: 'dev-box',
    project: 'demo',
    session_title: 'Alpha',
    spoken_text: `Message ${id}`,
    lang: 'en',
    voice_id: 'us_warm_female',
    choices: [],
    audio_url: `/api/v1/voice/audio/${id}.opus`,
    duration_ms: 4000,
    created_at: '2026-12-20T20:00:00.000Z',
    ...overrides,
  };
}

let viteServer;
let VoxLoopStore;
let AudioQueue;
const originalAudio = globalThis.Audio;
const originalFetch = globalThis.fetch;

describe('Playback rate Android bridge sync and Web incoming auto-play', () => {
  before(async () => {
    Object.defineProperty(globalThis, 'navigator', {
      configurable: true,
      value: {
        onLine: true,
        userAgent: 'Linux x86_64',
      },
    });
    globalThis.Audio = FakeAudioElement;

    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      logLevel: 'error',
      server: { middlewareMode: true, hmr: false },
    });

    const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
    const audioMod = await viteServer.ssrLoadModule('/src/lib/audio.svelte.ts');
    VoxLoopStore = storeMod.VoxLoopStore;
    AudioQueue = audioMod.AudioQueue;
  });

  after(async () => {
    globalThis.Audio = originalAudio;
    globalThis.fetch = originalFetch;
    await viteServer?.close();
  });

  beforeEach(() => {
    memoryStorage.clear();
    FakeAudioElement.instances = [];
    delete globalThis.VoxLoopAndroid;
    globalThis.fetch = async () => new Response(new Uint8Array([1, 2, 3]), { status: 200 });
  });

  afterEach(() => {
    delete globalThis.VoxLoopAndroid;
    globalThis.fetch = originalFetch;
  });

  it('pushes saved localStorage playbackRate to window.VoxLoopAndroid.setPlaybackRate on init', () => {
    localStorage.setItem('voxloop.settings', JSON.stringify({ playbackRate: 1.3 }));
    const setCalls = [];
    let getCalled = false;

    globalThis.VoxLoopAndroid = {
      getPlaybackRate: () => {
        getCalled = true;
        return 1;
      },
      setPlaybackRate: (rate) => {
        setCalls.push(rate);
      },
    };

    const store = new VoxLoopStore();
    assert.equal(store.settings.playbackRate, 1.3);
    assert.deepEqual(setCalls, [1.3]);
    assert.equal(getCalled, false);
    store.destroy();
  });

  it('adopts valid native playbackRate (including 32-bit float precision) when localStorage has no saved rate', () => {
    const setCalls = [];

    globalThis.VoxLoopAndroid = {
      getPlaybackRate: () => Math.fround(1.15),
      setPlaybackRate: (rate) => {
        setCalls.push(rate);
      },
    };

    const store = new VoxLoopStore();
    assert.equal(store.settings.playbackRate, 1.15);
    assert.deepEqual(setCalls, []);
    store.destroy();
  });

  it('syncs default playbackRate to Android when localStorage has no saved rate and native rate is invalid', () => {
    localStorage.setItem('voxloop.settings', JSON.stringify({ theme: 'dark' }));
    const setCalls = [];

    globalThis.VoxLoopAndroid = {
      getPlaybackRate: () => 2.5,
      setPlaybackRate: (rate) => {
        setCalls.push(rate);
      },
    };

    const store = new VoxLoopStore();
    assert.equal(store.settings.playbackRate, 1);
    assert.deepEqual(setCalls, [1]);
    store.destroy();
  });

  it('delegates updateSettings({ playbackRate }) and cyclePlaybackRate() to window.VoxLoopAndroid.setPlaybackRate', () => {
    const setCalls = [];

    globalThis.VoxLoopAndroid = {
      getPlaybackRate: () => 1,
      setPlaybackRate: (rate) => {
        setCalls.push(rate);
      },
    };

    const store = new VoxLoopStore();
    assert.equal(store.settings.playbackRate, 1);
    assert.deepEqual(setCalls, []);

    // Unrelated settings update must not call setPlaybackRate
    store.updateSettings({ theme: 'dark' });
    assert.deepEqual(setCalls, []);

    // Explicit updateSettings({ playbackRate }) pushes immediately
    store.updateSettings({ playbackRate: 1.3 });
    assert.equal(store.settings.playbackRate, 1.3);
    assert.deepEqual(setCalls, [1.3]);

    // cyclePlaybackRate() advances 1.3 -> 1.5 -> 1 and pushes each change
    assert.equal(store.cyclePlaybackRate(), 1.5);
    assert.equal(store.cyclePlaybackRate(), 1);
    assert.deepEqual(setCalls, [1.3, 1.5, 1]);

    store.destroy();
  });

  it('applies configured playbackRate on Web/Desktop incoming auto-play across intro, body, ready, queued clips, and mid-playback changes', async () => {
    let configuredRate = 1.3;
    const messages = new Map();

    const msg1 = makeMessage('msg-1', {
      intro_audio_url: '/api/v1/voice/intro/alpha.opus',
      intro_duration_ms: 1200,
      audio_url: '/api/v1/voice/audio/msg-1.opus',
    });
    const msg2 = makeMessage('msg-2', {
      intro_audio_url: null,
      audio_url: null,
    });
    messages.set(msg1.id, msg1);
    messages.set(msg2.id, msg2);

    const queue = new AudioQueue({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getMessage: (id) => messages.get(id),
      getSelectedMessage: () => msg1,
      getPlaybackRate: () => configuredRate,
      getVolume: () => 1,
      getBluetoothWakeMs: () => 0,
      onAutoFocusMessage: () => {},
    });

    const el = FakeAudioElement.instances[0];
    assert.ok(el, 'AudioQueue should instantiate an HTMLAudioElement');
    el.simulateEngineResetOnPlay = true;

    // 1. Incoming clip with intro + body auto-plays at 1.3x
    queue.enqueueIncoming(msg1);
    queue.enqueueIncoming(msg2);
    await flushMicrotasks();

    assert.equal(el.playCalls.length, 1);
    assert.equal(el.playCalls[0].playbackRate, 1.3);
    assert.equal(el.playCalls[0].defaultPlaybackRate, 1.3);
    assert.equal(el.playCalls[0].preservesPitch, true);
    assert.equal(el.playbackRate, 1.3, 'rate survives simulated engine reset on play/playing');
    assert.equal(el.defaultPlaybackRate, 1.3);

    // 2. Mid-playback speed change updates active element immediately
    configuredRate = 1.5;
    queue.setPlaybackRate(1.5);
    assert.equal(el.playbackRate, 1.5);
    assert.equal(el.defaultPlaybackRate, 1.5);

    // 3. Intro ends -> transitions to body at 1.5x
    el.finish();
    await flushMicrotasks();

    assert.equal(el.playCalls.length, 2);
    assert.equal(queue.currentMessageId, 'msg-1');
    assert.equal(queue.currentPhase, 'body');
    assert.ok(el.playCalls[1].src.length > 0);
    assert.equal(el.playCalls[1].playbackRate, 1.5);
    assert.equal(el.playCalls[1].defaultPlaybackRate, 1.5);
    assert.equal(el.playbackRate, 1.5);

    // 4. Body ends -> advances to msg-2 (awaiting_body), then rate changes before audio_ready arrives
    el.finish();
    assert.equal(queue.currentMessageId, 'msg-2');
    assert.equal(queue.currentPhase, 'awaiting_body');

    // Simulate store rate change before $effect runs: AudioQueue picks up updated hook rate on next play
    configuredRate = 1.15;
    msg2.audio_url = '/api/v1/voice/audio/msg-2.opus';
    queue.handleMessageAudioReady('msg-2', msg2.audio_url, 3200);
    await flushMicrotasks();

    assert.equal(el.playCalls.length, 3);
    assert.equal(queue.currentMessageId, 'msg-2');
    assert.equal(queue.currentPhase, 'body');
    assert.ok(el.playCalls[2].src.length > 0);
    assert.equal(el.playCalls[2].playbackRate, 1.15);
    assert.equal(el.playCalls[2].defaultPlaybackRate, 1.15);
    assert.equal(el.playbackRate, 1.15);
    assert.equal(el.defaultPlaybackRate, 1.15);

    queue.destroy();
  });
});
