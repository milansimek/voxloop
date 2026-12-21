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

let viteServer;
let tvTouchpad;
let apiMod;
let VoxLoopStore;

function makeDevice(overrides = {}) {
  return {
    device_id: overrides.device_id ?? 'tv-living',
    label: overrides.label ?? 'Living Room',
    platform: overrides.platform ?? 'tv',
    is_active_speaker: overrides.is_active_speaker ?? false,
    dnd_enabled: overrides.dnd_enabled ?? false,
    last_seen_at: overrides.last_seen_at ?? '2026-12-20T12:00:00.000Z',
    online: overrides.online ?? true,
    ...overrides,
  };
}

describe('TV Remote touchpad, coalescing, API, and store state', () => {
  before(async () => {
    Object.defineProperty(globalThis, 'navigator', {
      configurable: true,
      value: {
        onLine: true,
        userAgent: 'Linux x86_64',
      },
    });

    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      logLevel: 'error',
      server: { middlewareMode: true, hmr: false },
    });

    tvTouchpad = await viteServer.ssrLoadModule('/src/lib/tvTouchpad.ts');
    apiMod = await viteServer.ssrLoadModule('/src/lib/api.ts');
    const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
    VoxLoopStore = storeMod.VoxLoopStore;
  });

  after(async () => {
    await viteServer?.close();
  });

  beforeEach(() => {
    memoryStorage.clear();
  });

  describe('normalizeTvUrl', () => {
    it('auto-prepends https:// for bare domains and host:port targets', () => {
      const bare = tvTouchpad.normalizeTvUrl('example.com');
      assert.equal(bare.ok, true);
      assert.equal(bare.url, 'https://example.com/');
      assert.equal(bare.hostname, 'example.com');

      const withPath = tvTouchpad.normalizeTvUrl('news.example.org/latest?tab=top');
      assert.equal(withPath.ok, true);
      assert.equal(withPath.url, 'https://news.example.org/latest?tab=top');

      const localPort = tvTouchpad.normalizeTvUrl('localhost:3000/dashboard');
      assert.equal(localPort.ok, true);
      assert.equal(localPort.url, 'https://localhost:3000/dashboard');
    });

    it('preserves explicit http:// and https:// URLs', () => {
      const httpRes = tvTouchpad.normalizeTvUrl('http://192.168.1.50:8080/status');
      assert.equal(httpRes.ok, true);
      assert.equal(httpRes.url, 'http://192.168.1.50:8080/status');

      const httpsRes = tvTouchpad.normalizeTvUrl('https://docs.example.com/guide');
      assert.equal(httpsRes.ok, true);
      assert.equal(httpsRes.url, 'https://docs.example.com/guide');
    });

    it('rejects empty, malformed, whitespace, and non-HTTP schemes', () => {
      for (const bad of [
        '',
        '   ',
        'javascript:alert(1)',
        'file:///etc/passwd',
        'data:text/html,hello',
        'ftp://files.example.com/a.zip',
        'https://example.com/has spaces',
        'justaword',
      ]) {
        const res = tvTouchpad.normalizeTvUrl(bad);
        assert.equal(res.ok, false, `Expected "${bad}" to be rejected`);
      }
    });
  });

  describe('delta normalization', () => {
    it('normalizes pointer deltas relative to pad dimensions with 1.8x default sensitivity', () => {
      const d = tvTouchpad.normalizePointerDelta(100, -50, 360, 200);
      assert.equal(d.dx, 0.5);
      assert.equal(d.dy, -0.45);

      const clamped = tvTouchpad.normalizePointerDelta(5000, -5000, 100, 100);
      assert.equal(clamped.dx, 2);
      assert.equal(clamped.dy, -2);
    });

    it('normalizes scroll deltas using direct scroll direction (2.6x) and clamps within bounds', () => {
      // Direct scroll: dragging finger DOWN (deltaPxY > 0) scrolls DOWN (positive dy)
      const down = tvTouchpad.normalizeScrollDelta(0, 100, 320, 200);
      assert.equal(down.dx, 0);
      assert.equal(down.dy, 1.3);

      // Direct scroll: dragging finger UP (deltaPxY < 0) scrolls UP (negative dy)
      const up = tvTouchpad.normalizeScrollDelta(0, -100, 320, 200);
      assert.equal(up.dx, 0);
      assert.equal(up.dy, -1.3);

      const clampedDown = tvTouchpad.normalizeScrollDelta(0, 10000, 100, 100);
      assert.equal(clampedDown.dy, 5);

      const clampedUp = tvTouchpad.normalizeScrollDelta(0, -10000, 100, 100);
      assert.equal(clampedUp.dy, -5);
    });
  });

  describe('TouchpadGestureTracker', () => {
    it('recognizes a quick low-movement single-finger tap as pointer_click', () => {
      const tracker = new tvTouchpad.TouchpadGestureTracker();
      tracker.pointerDown(1, 100, 120, 1000);
      tracker.pointerMove(1, 103, 122, 300, 240);
      const result = tracker.pointerUp(1, 103, 122, 1140);
      assert.deepEqual(result, { kind: 'pointer_click' });
    });

    it('does not classify a long press or a drag-and-return gesture as a tap', () => {
      const tracker = new tvTouchpad.TouchpadGestureTracker();

      // Long press (>= 240ms)
      tracker.pointerDown(1, 100, 100, 1000);
      assert.equal(tracker.pointerUp(1, 101, 100, 1260), null);

      // Drag away >= 10px then return to start within 200ms
      tracker.pointerDown(2, 100, 100, 2000);
      const move1 = tracker.pointerMove(2, 140, 100, 280, 240);
      assert.equal(move1?.kind, 'pointer_move');
      assert.ok(move1.dx > 0);
      tracker.pointerMove(2, 100, 100, 280, 240);
      assert.equal(tracker.pointerUp(2, 100, 100, 2150), null);
    });

    it('emits direct-direction scroll_by for 2-finger drag and suppresses cursor jump or tap on finger release', () => {
      const tracker = new tvTouchpad.TouchpadGestureTracker();
      tracker.pointerDown(1, 100, 150, 1000);
      tracker.pointerDown(2, 160, 150, 1010);

      // Both fingers move DOWN by 40px -> direct scroll DOWN (dy > 0)
      const scrollDown1 = tracker.pointerMove(1, 100, 190, 300, 200);
      assert.equal(scrollDown1?.kind, 'scroll_by');
      assert.ok(scrollDown1.dy > 0);

      const scrollDown2 = tracker.pointerMove(2, 160, 190, 300, 200);
      assert.equal(scrollDown2?.kind, 'scroll_by');
      assert.ok(scrollDown2.dy > 0);

      // Both fingers move UP by 40px -> direct scroll UP (dy < 0)
      const scrollUp1 = tracker.pointerMove(1, 100, 150, 300, 200);
      assert.equal(scrollUp1?.kind, 'scroll_by');
      assert.ok(scrollUp1.dy < 0);

      const scrollUp2 = tracker.pointerMove(2, 160, 150, 300, 200);
      assert.equal(scrollUp2?.kind, 'scroll_by');
      assert.ok(scrollUp2.dy < 0);

      // Lift first finger, residual move on second finger must NOT jump cursor
      assert.equal(tracker.pointerUp(1, 100, 150, 1080), null);
      assert.equal(tracker.pointerMove(2, 165, 152, 300, 200), null);
      // Lift second finger must NOT fire pointer_click
      assert.equal(tracker.pointerUp(2, 165, 152, 1100), null);
    });

    it('cleans up stale pointers on pointerCancel without blocking subsequent gestures', () => {
      const tracker = new tvTouchpad.TouchpadGestureTracker();
      tracker.pointerDown(10, 100, 100, 1000);
      tracker.pointerDown(11, 140, 100, 1005);
      tracker.pointerCancel(10);
      tracker.pointerCancel(11);
      assert.equal(tracker.activeCount, 0);

      // Subsequent single-finger move and quick tap work cleanly
      tracker.pointerDown(12, 80, 80, 1200);
      const move = tracker.pointerMove(12, 110, 80, 300, 200);
      assert.equal(move?.kind, 'pointer_move');
      assert.ok(move.dx > 0);
      tracker.pointerUp(12, 110, 80, 1300);

      tracker.pointerDown(13, 50, 50, 1400);
      assert.deepEqual(tracker.pointerUp(13, 51, 51, 1460), { kind: 'pointer_click' });
    });
  });

  describe('CoalescedActionDispatcher', () => {
    it('coalesces rapid deltas into 22ms batches without losing motion', async () => {
      let nowMs = 1000;
      const timers = [];
      const sent = [];

      const dispatcher = new tvTouchpad.CoalescedActionDispatcher({
        now: () => nowMs,
        setTimer: (fn, ms) => {
          const entry = { fn, fireAt: nowMs + ms, cancelled: false };
          timers.push(entry);
          return entry;
        },
        clearTimer: (entry) => {
          entry.cancelled = true;
        },
        send: async (delta) => {
          sent.push(delta);
        },
      });

      // First delta sends immediately
      dispatcher.enqueue('pointer_move', 0.1, 0.05);
      await new Promise((r) => setTimeout(r, 0));
      assert.deepEqual(sent, [{ kind: 'pointer_move', dx: 0.1, dy: 0.05 }]);

      // Three deltas inside the 22ms window coalesce into one batch
      nowMs = 1006;
      dispatcher.enqueue('pointer_move', 0.05, 0.02);
      nowMs = 1012;
      dispatcher.enqueue('pointer_move', 0.07, 0.03);
      nowMs = 1018;
      dispatcher.enqueue('pointer_move', 0.08, 0.05);
      assert.equal(sent.length, 1);

      // Advance clock to 1022ms and trigger the scheduled timer
      nowMs = 1022;
      const activeTimer = timers.find((t) => !t.cancelled);
      assert.ok(activeTimer);
      assert.equal(activeTimer.fireAt, 1022);
      activeTimer.fn();
      await new Promise((r) => setTimeout(r, 0));

      assert.deepEqual(sent, [
        { kind: 'pointer_move', dx: 0.1, dy: 0.05 },
        { kind: 'pointer_move', dx: 0.2, dy: 0.1 },
      ]);
      dispatcher.dispose();
    });

    it('never sends concurrent requests while one is in flight and flushes accumulated delta once resolved', async () => {
      let nowMs = 5000;
      const sent = [];
      let resolveFirst;

      const dispatcher = new tvTouchpad.CoalescedActionDispatcher({
        intervalMs: 22,
        now: () => nowMs,
        setTimer: (fn) => {
          fn();
          return 0;
        },
        clearTimer: () => {},
        send: (delta) => {
          sent.push(delta);
          if (sent.length === 1) {
            return new Promise((resolve) => {
              resolveFirst = resolve;
            });
          }
          return Promise.resolve();
        },
      });

      dispatcher.enqueue('scroll_by', 0, 0.2);
      assert.equal(sent.length, 1);

      // Even after 80ms (> 22ms), while request #1 is in flight, deltas accumulate instead of queuing concurrent HTTP calls
      nowMs = 5040;
      dispatcher.enqueue('scroll_by', 0, 0.3);
      nowMs = 5080;
      dispatcher.enqueue('scroll_by', 0, 0.4);
      assert.equal(sent.length, 1);

      // Resolve request #1 -> accumulated 0.7 flushes immediately as request #2
      resolveFirst();
      await new Promise((r) => setTimeout(r, 0));

      assert.deepEqual(sent, [
        { kind: 'scroll_by', dx: 0, dy: 0.2 },
        { kind: 'scroll_by', dx: 0, dy: 0.7 },
      ]);
      dispatcher.dispose();
    });

    it('resets inFlight cleanly after async rejection, timeout abort, or synchronous throw without stalling', async () => {
      let nowMs = 10000;
      const sent = [];
      let attempt = 0;

      const dispatcher = new tvTouchpad.CoalescedActionDispatcher({
        intervalMs: 22,
        now: () => nowMs,
        setTimer: (fn) => {
          fn();
          return 0;
        },
        clearTimer: () => {},
        send: (delta) => {
          attempt += 1;
          sent.push(delta);
          if (attempt === 1) {
            const abortErr = new Error('The operation was aborted');
            abortErr.name = 'AbortError';
            return Promise.reject(abortErr);
          }
          if (attempt === 2) {
            throw new Error('synchronous transport failure');
          }
          return Promise.resolve();
        },
      });

      // Attempt 1: async rejection (e.g. AbortController timeout)
      dispatcher.enqueue('scroll_by', 0, 0.4);
      nowMs = 10030;
      dispatcher.enqueue('scroll_by', 0, 0.5);
      await new Promise((r) => setTimeout(r, 0));

      // Attempt 2 threw synchronously when flushed after attempt 1; attempt 3 must still work cleanly!
      nowMs = 10060;
      dispatcher.enqueue('pointer_move', 0.25, -0.15);
      await new Promise((r) => setTimeout(r, 0));

      assert.deepEqual(sent, [
        { kind: 'scroll_by', dx: 0, dy: 0.4 },
        { kind: 'scroll_by', dx: 0, dy: 0.5 },
        { kind: 'pointer_move', dx: 0.25, dy: -0.15 },
      ]);
      dispatcher.dispose();
    });
  });

  describe('API client helpers', () => {
    it('posts openUrlOnDevice to /api/v1/voice/open and sendBrowserAction to /api/v1/voice/browser/action', async () => {
      const calls = [];
      const origFetch = globalThis.fetch;
      globalThis.fetch = async (url, init) => {
        calls.push({ url, method: init?.method, body: JSON.parse(String(init?.body ?? '{}')) });
        return {
          ok: true,
          status: 200,
          json: async () => ({ ok: true, id: 'evt-1', url: 'https://example.com/', target_device: 'tv-1', delivered_sse: true, push_sent: 0 }),
        };
      };

      try {
        await apiMod.openUrlOnDevice('https://vox.example.com', {
          url: 'https://example.com/',
          device: 'tv-1',
          label: 'Example',
        });
        await apiMod.sendBrowserAction('https://vox.example.com', {
          action: 'input_text',
          device: 'tv-1',
          text: 'weather',
          submit: true,
        });
      } finally {
        globalThis.fetch = origFetch;
      }

      assert.deepEqual(calls, [
        {
          url: 'https://vox.example.com/api/v1/voice/open',
          method: 'POST',
          body: { url: 'https://example.com/', device: 'tv-1', label: 'Example' },
        },
        {
          url: 'https://vox.example.com/api/v1/voice/browser/action',
          method: 'POST',
          body: { action: 'input_text', device: 'tv-1', text: 'weather', submit: true },
        },
      ]);
    });

    it('posts display_mode presets and picture settings via sendBrowserAction', async () => {
      const calls = [];
      const origFetch = globalThis.fetch;
      globalThis.fetch = async (url, init) => {
        calls.push({ url, method: init?.method, body: JSON.parse(String(init?.body ?? '{}')) });
        return {
          ok: true,
          status: 200,
          json: async () => ({ ok: true, id: 'evt-2', action: 'display_mode', target_device: 'tv-living', delivered_sse: true }),
        };
      };

      const tvRangeSettings = {
        contrast: 1.0,
        brightness: 0,
        saturation: 1.0,
        warmth: 0,
        black_level: 16,
        white_level: 235,
      };

      try {
        await apiMod.sendBrowserAction('https://vox.example.com', {
          action: 'display_mode',
          device: 'tv-living',
          text: 'tv_range',
          picture: tvRangeSettings,
        });
      } finally {
        globalThis.fetch = origFetch;
      }

      assert.deepEqual(calls, [
        {
          url: 'https://vox.example.com/api/v1/voice/browser/action',
          method: 'POST',
          body: {
            action: 'display_mode',
            device: 'tv-living',
            text: 'tv_range',
            picture: tvRangeSettings,
          },
        },
      ]);
    });

    it('aborts sendBrowserAction when timeoutMs elapses', async () => {
      const origFetch = globalThis.fetch;
      let receivedSignal = null;
      globalThis.fetch = (_url, init) => {
        receivedSignal = init?.signal ?? null;
        return new Promise((_resolve, reject) => {
          init?.signal?.addEventListener('abort', () => {
            const err = new Error('The operation was aborted');
            err.name = 'AbortError';
            reject(err);
          });
        });
      };

      try {
        await assert.rejects(
          () =>
            apiMod.sendBrowserAction(
              'https://vox.example.com',
              { action: 'scroll_by', device: 'tv-1', dx: 0, dy: 0.8 },
              { timeoutMs: 25 },
            ),
          (err) => err instanceof Error && err.name === 'AbortError',
        );
        assert.ok(receivedSignal?.aborted);
      } finally {
        globalThis.fetch = origFetch;
      }
    });
  });

  describe('VoxLoopStore TV device state', () => {
    it('filters tvDevices, prefers online/recent TV by default, persists selection, and toggles tvRemoteOpen', () => {
      const store = new VoxLoopStore();
      store.devices = [
        makeDevice({ device_id: 'phone-1', label: 'Phone', platform: 'android', online: true }),
        makeDevice({
          device_id: 'tv-offline',
          label: 'Guest Room',
          platform: 'tv',
          online: false,
          last_seen_at: '2026-12-20T12:10:00.000Z',
        }),
        makeDevice({
          device_id: 'tv-bedroom',
          label: 'Bedroom',
          platform: 'tv',
          online: true,
          last_seen_at: '2026-12-20T11:55:00.000Z',
        }),
        makeDevice({
          device_id: 'tv-living',
          label: 'Living Room',
          platform: 'tv',
          online: true,
          last_seen_at: '2026-12-20T12:05:00.000Z',
        }),
      ];

      assert.deepEqual(
        store.tvDevices.map((d) => d.device_id),
        ['tv-living', 'tv-bedroom', 'tv-offline'],
      );
      assert.equal(store.selectedTvDeviceId, 'tv-living');
      assert.equal(store.tvRemoteOpen, false);

      store.openTvRemote('tv-bedroom');
      assert.equal(store.tvRemoteOpen, true);
      assert.equal(store.selectedTvDeviceId, 'tv-bedroom');
      assert.equal(localStorage.getItem('voxloop.selectedTvDeviceId'), 'tv-bedroom');

      store.toggleTvRemote();
      assert.equal(store.tvRemoteOpen, false);
      store.toggleTvRemote();
      assert.equal(store.tvRemoteOpen, true);
      store.closeTvRemote();
      assert.equal(store.tvRemoteOpen, false);

      // Persisted TV selection survives store re-instantiation
      const restored = new VoxLoopStore();
      restored.devices = store.devices;
      assert.equal(restored.selectedTvDeviceId, 'tv-bedroom');

      // Falls back automatically if persisted TV disappears
      restored.devices = [
        makeDevice({ device_id: 'tv-living', label: 'Living Room', platform: 'tv', online: true }),
      ];
      assert.equal(restored.selectedTvDeviceId, 'tv-living');

      store.destroy();
      restored.destroy();
    });
  });

  describe('TV picture presets, clamping, detection, persistence, and throttling', () => {
    it('defines the 4 named TV display presets with exact shared contract values', () => {
      const byId = Object.fromEntries(tvTouchpad.TV_DISPLAY_PRESETS.map((p) => [p.id, p.settings]));
      assert.deepEqual(Object.keys(byId), ['standard', 'tv_range', 'soft', 'vivid']);
      assert.deepEqual(byId.standard, {
        contrast: 1.0,
        brightness: 0,
        saturation: 1.0,
        warmth: 0,
        black_level: 0,
        white_level: 255,
      });
      assert.deepEqual(byId.tv_range, {
        contrast: 1.0,
        brightness: 0,
        saturation: 1.0,
        warmth: 0,
        black_level: 16,
        white_level: 235,
      });
      assert.deepEqual(byId.soft, {
        contrast: 0.88,
        brightness: 0,
        saturation: 0.92,
        warmth: 8,
        black_level: 18,
        white_level: 234,
      });
      assert.deepEqual(byId.vivid, {
        contrast: 1.12,
        brightness: 0,
        saturation: 1.18,
        warmth: 0,
        black_level: 0,
        white_level: 255,
      });
    });

    it('clamps and rounds TV picture settings to exact bounds and defaults', () => {
      assert.deepEqual(tvTouchpad.clampTvPictureSettings(null), {
        contrast: 1.0,
        brightness: 0,
        saturation: 1.0,
        warmth: 0,
        black_level: 0,
        white_level: 255,
      });

      assert.deepEqual(
        tvTouchpad.clampTvPictureSettings({
          contrast: 0.1,
          brightness: -999,
          saturation: -0.5,
          warmth: -120,
          black_level: -10,
          white_level: 100,
        }),
        {
          contrast: 0.5,
          brightness: -60,
          saturation: 0,
          warmth: -50,
          black_level: 0,
          white_level: 200,
        },
      );

      assert.deepEqual(
        tvTouchpad.clampTvPictureSettings({
          contrast: 2.9,
          brightness: 120,
          saturation: 3.5,
          warmth: 88,
          black_level: 99,
          white_level: 300,
        }),
        {
          contrast: 1.5,
          brightness: 60,
          saturation: 1.6,
          warmth: 50,
          black_level: 40,
          white_level: 255,
        },
      );

      assert.deepEqual(
        tvTouchpad.clampTvPictureSettings({
          contrast: 0.884,
          brightness: -0.2,
          saturation: 1.176,
          warmth: 7.6,
          black_level: 17.4,
          white_level: 234.6,
        }),
        {
          contrast: 0.88,
          brightness: 0,
          saturation: 1.18,
          warmth: 8,
          black_level: 17,
          white_level: 235,
        },
      );

      assert.deepEqual(
        tvTouchpad.clampTvPictureSettings({
          contrast: Number.NaN,
          brightness: Number.POSITIVE_INFINITY,
          saturation: Number.NEGATIVE_INFINITY,
        }),
        {
          contrast: 1.0,
          brightness: 0,
          saturation: 1.0,
          warmth: 0,
          black_level: 0,
          white_level: 255,
        },
      );
    });

    it('detects matching presets within 0.005 tolerance and falls back to custom otherwise', () => {
      for (const preset of tvTouchpad.TV_DISPLAY_PRESETS) {
        assert.equal(tvTouchpad.detectTvPicturePreset(preset.settings), preset.id);
      }

      // Within 0.005 tolerance still detects soft
      assert.equal(
        tvTouchpad.detectTvPicturePreset({
          contrast: 0.884,
          brightness: 0,
          saturation: 0.916,
          warmth: 8,
          black_level: 18,
          white_level: 234,
        }),
        'soft',
      );

      // Diverging beyond 0.005 detects custom
      assert.equal(
        tvTouchpad.detectTvPicturePreset({
          contrast: 0.89,
          brightness: 0,
          saturation: 0.92,
          warmth: 8,
          black_level: 18,
          white_level: 234,
        }),
        'custom',
      );

      assert.equal(
        tvTouchpad.detectTvPicturePreset({
          contrast: 1.0,
          brightness: 4,
          saturation: 1.0,
          warmth: 0,
          black_level: 0,
          white_level: 255,
        }),
        'custom',
      );
    });

    it('persists full TV picture state per device ID under voxloop.tvPictureState', () => {
      assert.deepEqual(tvTouchpad.loadTvPictureState('tv-living'), {
        mode: 'standard',
        settings: {
          contrast: 1.0,
          brightness: 0,
          saturation: 1.0,
          warmth: 0,
          black_level: 0,
          white_level: 255,
        },
      });

      const customSettings = {
        contrast: 0.94,
        brightness: 6,
        saturation: 1.05,
        warmth: -10,
        black_level: 12,
        white_level: 240,
      };
      const softPreset = tvTouchpad.TV_DISPLAY_PRESETS.find((p) => p.id === 'soft');

      tvTouchpad.saveTvPictureState('tv-living', { mode: 'custom', settings: customSettings });
      tvTouchpad.saveTvPictureState('tv-bedroom', { mode: 'soft', settings: softPreset.settings });

      assert.deepEqual(tvTouchpad.loadTvPictureState('tv-living'), {
        mode: 'custom',
        settings: customSettings,
      });
      assert.deepEqual(tvTouchpad.loadTvPictureState('tv-bedroom'), {
        mode: 'soft',
        settings: softPreset.settings,
      });
      assert.equal(tvTouchpad.loadTvPictureState('tv-office').mode, 'standard');

      // Mutating returned object does not corrupt stored state
      const loaded = tvTouchpad.loadTvPictureState('tv-bedroom');
      loaded.settings.contrast = 0.5;
      assert.equal(tvTouchpad.loadTvPictureState('tv-bedroom').settings.contrast, 0.88);
    });

    it('handles malformed voxloop.tvPictureState cleanly and clamps out-of-range stored values', () => {
      localStorage.setItem('voxloop.tvPictureState', '{not valid json');
      assert.equal(tvTouchpad.loadTvPictureState('tv-living').mode, 'standard');

      localStorage.setItem(
        'voxloop.tvPictureState',
        JSON.stringify({
          'tv-living': { mode: 'custom', settings: { contrast: 9.9, black_level: -5, white_level: 235 } },
          'tv-bad': 'not-an-object',
        }),
      );
      assert.deepEqual(tvTouchpad.loadTvPictureState('tv-living'), {
        mode: 'custom',
        settings: {
          contrast: 1.5,
          brightness: 0,
          saturation: 1.0,
          warmth: 0,
          black_level: 0,
          white_level: 235,
        },
      });
      assert.equal(tvTouchpad.loadTvPictureState('tv-bad').mode, 'standard');
    });

    it('throttles rapid slider updates to latest state and flushes immediately on commit', async () => {
      let nowMs = 1000;
      const timers = [];
      const sent = [];

      const dispatcher = new tvTouchpad.ThrottledPictureDispatcher({
        intervalMs: tvTouchpad.PICTURE_DISPATCH_INTERVAL_MS,
        now: () => nowMs,
        setTimer: (fn, ms) => {
          const entry = { fn, fireAt: nowMs + ms, cancelled: false };
          timers.push(entry);
          return entry;
        },
        clearTimer: (entry) => {
          entry.cancelled = true;
        },
        send: async (state) => {
          sent.push(state);
        },
      });

      const base = tvTouchpad.createDefaultTvPictureState().settings;
      dispatcher.schedule({ mode: 'custom', settings: { ...base, contrast: 0.96 } });
      await new Promise((r) => setTimeout(r, 0));
      assert.equal(sent.length, 1);
      assert.equal(sent[0].settings.contrast, 0.96);

      // Rapid drags inside 55ms window coalesce to latest value only
      nowMs = 1015;
      dispatcher.schedule({ mode: 'custom', settings: { ...base, contrast: 0.92 } });
      nowMs = 1030;
      dispatcher.schedule({ mode: 'custom', settings: { ...base, contrast: 0.88 } });
      assert.equal(sent.length, 1);

      nowMs = 1055;
      const activeTimer = timers.find((t) => !t.cancelled);
      assert.ok(activeTimer);
      activeTimer.fn();
      await new Promise((r) => setTimeout(r, 0));
      assert.equal(sent.length, 2);
      assert.equal(sent[1].settings.contrast, 0.88);

      // Immediate flush bypasses the 55ms wait window
      nowMs = 1065;
      const ok = await dispatcher.flushNow({
        mode: 'custom',
        settings: { ...base, contrast: 0.84 },
      });
      assert.equal(ok, true);
      assert.equal(sent.length, 3);
      assert.equal(sent[2].settings.contrast, 0.84);

      dispatcher.dispose();
    });
  });
});
