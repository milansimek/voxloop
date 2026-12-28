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

  it('triggers faster per sensitivity preset (high 128ms < medium 160ms < low 192ms < very_low 224ms) while still rejecting impulsive clicks and honoring barge-in onset floor', async () => {
    const prevNavigator = globalThis.navigator;
    const prevAudioContext = globalThis.AudioContext;

    const installContext = (sampleRate) => {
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
          userAgent: 'Mozilla/5.0 (X11; Linux x86_64)',
          mediaDevices: {
            getUserMedia: async () => ({
              getTracks: () => [{ stop() {} }],
              getAudioTracks: () => [{ addEventListener() {}, stop() {} }],
            }),
          },
        },
      });
      return (samples) => {
        assert.equal(typeof processorCallback, 'function');
        processorCallback({ inputBuffer: { getChannelData: () => samples } });
      };
    };

    const makeImpulsiveClickFrame = (peak = 0.7, length = 1024, sampleRate = 16000) => {
      const out = new Float32Array(length);
      const burstLen = Math.min(96, Math.floor(length / 8));
      for (let i = 0; i < burstLen; i += 1) {
        const env = Math.sin((Math.PI * i) / burstLen);
        out[32 + i] = peak * env * Math.sin((2 * Math.PI * 1400 * i) / sampleRate);
      }
      return out;
    };

    try {
      // 48 kHz (21.333 ms/frame) distinguishes all 4 per-sensitivity onset thresholds cleanly:
      // high=128ms (6 frames), medium=160ms (8 frames), low=192ms (9 frames), very_low=224ms (11 frames).
      const pushFrame48k = installContext(48000);
      const frameMs48k = (1024 / 48000) * 1000;
      const speech48k = makeSpeechFrame(0.09, 1024, 48000);

      const measureOnsetFrames = async (preset, { agentSpeaking = false } = {}) => {
        const vad = new ContinuousVadEngine({
          getSilenceMs: () => 2000,
          getSensitivity: () => preset,
          isAgentSpeaking: () => agentSpeaking,
          isBargeInEnabled: () => true,
          onUtterance: () => {},
        });
        await vad.start();
        let frames = 0;
        while (vad.phase !== 'speaking' && frames < 20) {
          pushFrame48k(speech48k);
          frames += 1;
        }
        const reachedSpeaking = vad.phase === 'speaking';
        vad.destroy();
        assert.equal(reachedSpeaking, true, `${preset} should reach speaking`);
        return frames;
      };

      const quietFrames = {
        high: await measureOnsetFrames('high'),
        medium: await measureOnsetFrames('medium'),
        low: await measureOnsetFrames('low'),
        very_low: await measureOnsetFrames('very_low'),
      };

      assert.equal(quietFrames.high, Math.ceil(128 / frameMs48k));
      assert.equal(quietFrames.medium, Math.ceil(160 / frameMs48k));
      assert.equal(quietFrames.low, Math.ceil(192 / frameMs48k));
      assert.equal(quietFrames.very_low, Math.ceil(224 / frameMs48k));
      assert.ok(
        quietFrames.high < quietFrames.medium &&
          quietFrames.medium < quietFrames.low &&
          quietFrames.low < quietFrames.very_low,
        `expected strictly increasing onset frames across sensitivities, got ${JSON.stringify(quietFrames)}`,
      );

      // During barge-in, onsetMinMs = Math.max(sensitivity.onsetMinMs, 180):
      // high & medium step up to 180ms (9 frames), while low (192ms, 9 frames) and very_low (224ms, 11 frames) keep their stricter threshold.
      const bargeInFrames = {
        high: await measureOnsetFrames('high', { agentSpeaking: true }),
        medium: await measureOnsetFrames('medium', { agentSpeaking: true }),
        low: await measureOnsetFrames('low', { agentSpeaking: true }),
        very_low: await measureOnsetFrames('very_low', { agentSpeaking: true }),
      };
      assert.equal(bargeInFrames.high, Math.ceil(180 / frameMs48k));
      assert.equal(bargeInFrames.medium, Math.ceil(180 / frameMs48k));
      assert.equal(bargeInFrames.low, Math.ceil(192 / frameMs48k));
      assert.equal(bargeInFrames.very_low, Math.ceil(224 / frameMs48k));

      // Impulsive clicks and single-frame pops are still rejected even on the fastest preset ('high', 128ms)
      const pushFrame16k = installContext(16000);
      const click16k = makeImpulsiveClickFrame(0.7, 1024, 16000);
      const quiet16k = new Float32Array(1024);
      const speech16k = makeSpeechFrame(0.09, 1024, 16000);

      let highStarts = 0;
      const vadHigh = new ContinuousVadEngine({
        getSilenceMs: () => 2000,
        getSensitivity: () => 'high',
        isAgentSpeaking: () => false,
        onSpeechStart: () => {
          highStarts += 1;
        },
        onUtterance: () => {},
      });
      await vadHigh.start();
      for (let i = 0; i < 8; i += 1) {
        pushFrame16k(click16k);
      }
      // Single 64ms speech-like pop followed by silence must not trigger 128ms high onset
      pushFrame16k(speech16k);
      pushFrame16k(quiet16k);
      pushFrame16k(quiet16k);
      assert.equal(vadHigh.phase, 'listening', 'impulsive clicks and single-frame pops must not trigger high sensitivity');
      assert.equal(highStarts, 0);

      // Two consecutive 64ms speech frames (128ms) trigger high sensitivity immediately
      pushFrame16k(speech16k);
      assert.equal(vadHigh.phase, 'listening');
      pushFrame16k(speech16k);
      assert.equal(vadHigh.phase, 'speaking');
      assert.equal(highStarts, 1);
      vadHigh.destroy();
    } finally {
      globalThis.AudioContext = prevAudioContext;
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
