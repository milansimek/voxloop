import assert from 'node:assert/strict';
import { after, before, beforeEach, describe, it } from 'node:test';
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

function makeSpeechFrame(targetRms, length = 1024, sampleRate = 16000) {
  const out = new Float32Array(length);
  const peak = targetRms * Math.SQRT2;
  const freq = 220;
  for (let i = 0; i < length; i += 1) {
    out[i] = peak * Math.sin((2 * Math.PI * freq * i) / sampleRate);
  }
  return out;
}

describe('VAD sensitivity (very_low)', () => {
  let vite;
  let ContinuousVadEngine;
  let VoxLoopStore;
  let readAndroidNativeSettings;
  let writeAndroidNativeSetting;

  before(async () => {
    vite = await createServer({
      root: new URL('..', import.meta.url).pathname,
      server: { middlewareMode: true, hmr: false },
      appType: 'custom',
      logLevel: 'error',
    });

    ({ ContinuousVadEngine } = await vite.ssrLoadModule('/src/lib/vad.svelte.ts'));
    ({ VoxLoopStore } = await vite.ssrLoadModule('/src/lib/store.svelte.ts'));
    ({ readAndroidNativeSettings, writeAndroidNativeSetting } = await vite.ssrLoadModule(
      '/src/lib/androidBridge.ts',
    ));
  });

  after(async () => {
    await vite?.close();
  });

  beforeEach(() => {
    memoryStorage.clear();
    delete globalThis.VoxLoopAndroid;
  });

  it('requires stronger speech on very_low than low while still triggering on direct speech', async () => {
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
    const prevNavigator = globalThis.navigator;
    Object.defineProperty(globalThis, 'navigator', {
      configurable: true,
      value: {
        userAgent: 'Mozilla/5.0 (X11; Linux x86_64)',
        mediaDevices: {
          getUserMedia: async () => ({
            getTracks: () => [{ stop() {} }],
            getAudioTracks: () => [{ addEventListener() {}, stop() {} }],
          }),
        },
      },
    });
    try {

    const pushFrame = (samples) => {
      assert.equal(typeof processorCallback, 'function');
      processorCallback({ inputBuffer: { getChannelData: () => samples } });
    };

    // Frame at RMS 0.052: triggers on 'low' (>= 0.034) but must NOT trigger on 'very_low' (< 0.056)
    const moderateFrame = makeSpeechFrame(0.052);
    const directSpeechFrame = makeSpeechFrame(0.09);

    let lowStarts = 0;
    const vadLow = new ContinuousVadEngine({
      getSilenceMs: () => 2000,
      getSensitivity: () => 'low',
      isAgentSpeaking: () => false,
      onSpeechStart: () => {
        lowStarts += 1;
      },
      onUtterance: () => {},
    });

    await vadLow.start();
    for (let i = 0; i < 6; i += 1) {
      pushFrame(moderateFrame);
    }
    assert.equal(vadLow.phase, 'speaking', 'moderate speech frame should trigger onset on low');
    assert.equal(lowStarts, 1);
    vadLow.destroy();

    let veryLowStarts = 0;
    const vadVeryLow = new ContinuousVadEngine({
      getSilenceMs: () => 2000,
      getSensitivity: () => 'very_low',
      isAgentSpeaking: () => false,
      onSpeechStart: () => {
        veryLowStarts += 1;
      },
      onUtterance: () => {},
    });

    await vadVeryLow.start();
    for (let i = 0; i < 8; i += 1) {
      pushFrame(moderateFrame);
    }
    assert.equal(
      vadVeryLow.phase,
      'listening',
      'moderate ambient/keyboard-level frame must not trigger onset on very_low',
    );
    assert.equal(veryLowStarts, 0);

    for (let i = 0; i < 6; i += 1) {
      pushFrame(directSpeechFrame);
    }
    assert.equal(
      vadVeryLow.phase,
      'speaking',
      'direct speech frame should trigger onset on very_low',
    );
    assert.equal(veryLowStarts, 1);
    vadVeryLow.destroy();

    // Verify monotonic separation across all 4 sensitivity presets in a settled quiet room
    const presets = ['high', 'medium', 'low', 'very_low'];
    const quietFrame = new Float32Array(1024);
    const probeCases = [
      { rms: 0.014, expectedTrigger: ['high'] },
      { rms: 0.024, expectedTrigger: ['high', 'medium'] },
      { rms: 0.044, expectedTrigger: ['high', 'medium', 'low'] },
      { rms: 0.070, expectedTrigger: ['high', 'medium', 'low', 'very_low'] },
    ];

    for (const { rms, expectedTrigger } of probeCases) {
      const probeFrame = makeSpeechFrame(rms);
      const triggered = [];
      for (const preset of presets) {
        const vad = new ContinuousVadEngine({
          getSilenceMs: () => 2000,
          getSensitivity: () => preset,
          isAgentSpeaking: () => false,
          onUtterance: () => {},
        });
        await vad.start();
        // Settle noise floor in a quiet room (~40 frames -> noiseFloor ≈ 0.003)
        for (let i = 0; i < 40; i += 1) {
          pushFrame(quietFrame);
        }
        for (let i = 0; i < 5; i += 1) {
          pushFrame(probeFrame);
        }
        if (vad.phase === 'speaking') {
          triggered.push(preset);
        }
        vad.destroy();
      }
      assert.deepEqual(
        triggered,
        expectedTrigger,
        `RMS ${rms} should trigger presets [${expectedTrigger.join(', ')}], got [${triggered.join(', ')}]`,
      );
    }
    } finally {
      Object.defineProperty(globalThis, 'navigator', {
        configurable: true,
        value: prevNavigator,
      });
    }
  });

  it('persists and reloads very_low in VoxLoopStore localStorage and rejects invalid values', () => {
    const store = new VoxLoopStore();
    store.updateSettings({ handsFreeSensitivity: 'very_low' });
    assert.equal(store.settings.handsFreeSensitivity, 'very_low');

    // Invalid patch value does not overwrite current valid setting
    store.updateSettings({ handsFreeSensitivity: 'bogus' });
    assert.equal(store.settings.handsFreeSensitivity, 'very_low');
    store.destroy();

    const reloaded = new VoxLoopStore();
    assert.equal(reloaded.settings.handsFreeSensitivity, 'very_low');
    reloaded.destroy();

    // Persisted mixed-case value normalizes cleanly on load
    localStorage.setItem(
      'voxloop.settings',
      JSON.stringify({ handsFreeSensitivity: ' VERY_LOW ' }),
    );
    const normalizedStore = new VoxLoopStore();
    assert.equal(normalizedStore.settings.handsFreeSensitivity, 'very_low');
    normalizedStore.destroy();
  });

  it('reads and writes very_low cleanly through the Android native settings bridge', () => {
    let nativeSensitivity = 'very_low';
    const writes = [];
    globalThis.VoxLoopAndroid = {
      getNativeSettings: () =>
        JSON.stringify({
          autoPlayAudio: true,
          pauseDuringMediaPlayback: true,
          floatingBubbleEnabled: false,
          floatingBubbleOpacity: 85,
          bubbleReplyPopoverEnabled: true,
          allowRemoteOpen: true,
          backgroundServiceEnabled: true,
          silenceTimeoutMs: 3000,
          vadSensitivity: nativeSensitivity,
          permissions: { mic: true, notifications: true, battery: true, overlay: false },
        }),
      updateNativeSetting: (key, value) => {
        writes.push([key, value]);
        if (key === 'vadSensitivity') {
          nativeSensitivity = value;
        }
        return true;
      },
    };

    const initial = readAndroidNativeSettings();
    assert.equal(initial?.vadSensitivity, 'very_low');

    nativeSensitivity = ' VERY_LOW ';
    assert.equal(readAndroidNativeSettings()?.vadSensitivity, 'very_low');

    nativeSensitivity = 'invalid_level';
    assert.equal(readAndroidNativeSettings()?.vadSensitivity, 'medium');

    const ok = writeAndroidNativeSetting('vadSensitivity', 'very_low');
    assert.equal(ok, true);
    assert.deepEqual(writes, [['vadSensitivity', 'very_low']]);
    assert.equal(readAndroidNativeSettings()?.vadSensitivity, 'very_low');
  });
});
