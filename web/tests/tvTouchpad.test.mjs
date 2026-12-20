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
    it('normalizes pointer deltas relative to pad dimensions with 1.4x default sensitivity', () => {
      const d = tvTouchpad.normalizePointerDelta(100, -50, 280, 200);
      assert.equal(d.dx, 0.5);
      assert.equal(d.dy, -0.35);

      const clamped = tvTouchpad.normalizePointerDelta(5000, -5000, 100, 100);
      assert.equal(clamped.dx, 2);
      assert.equal(clamped.dy, -2);
    });

    it('normalizes scroll deltas using natural scroll direction and clamps within bounds', () => {
      // Dragging finger upward (deltaPxY = -100) scrolls content downward (dy > 0)
      const d = tvTouchpad.normalizeScrollDelta(0, -100, 320, 200);
      assert.equal(d.dx, 0);
      assert.equal(d.dy, 0.8);

      const clamped = tvTouchpad.normalizeScrollDelta(0, -10000, 100, 100);
      assert.equal(clamped.dy, 5);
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

    it('emits scroll_by for 2-finger drag and suppresses cursor jump or tap on finger release', () => {
      const tracker = new tvTouchpad.TouchpadGestureTracker();
      tracker.pointerDown(1, 100, 150, 1000);
      tracker.pointerDown(2, 160, 150, 1010);

      // Both fingers move upward by 40px -> natural scroll down (dy > 0)
      const scroll1 = tracker.pointerMove(1, 100, 110, 300, 200);
      assert.equal(scroll1?.kind, 'scroll_by');
      assert.ok(scroll1.dy > 0);

      const scroll2 = tracker.pointerMove(2, 160, 110, 300, 200);
      assert.equal(scroll2?.kind, 'scroll_by');
      assert.ok(scroll2.dy > 0);

      // Lift first finger, residual move on second finger must NOT jump cursor
      assert.equal(tracker.pointerUp(1, 100, 110, 1080), null);
      assert.equal(tracker.pointerMove(2, 165, 112, 300, 200), null);
      // Lift second finger must NOT fire pointer_click
      assert.equal(tracker.pointerUp(2, 165, 112, 1100), null);
    });
  });

  describe('CoalescedActionDispatcher', () => {
    it('coalesces rapid deltas into 40ms batches without losing motion', async () => {
      let nowMs = 1000;
      const timers = [];
      const sent = [];

      const dispatcher = new tvTouchpad.CoalescedActionDispatcher({
        intervalMs: 40,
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

      // Three deltas inside the 40ms window coalesce into one batch
      nowMs = 1010;
      dispatcher.enqueue('pointer_move', 0.05, 0.02);
      nowMs = 1020;
      dispatcher.enqueue('pointer_move', 0.07, 0.03);
      nowMs = 1030;
      dispatcher.enqueue('pointer_move', 0.08, 0.05);
      assert.equal(sent.length, 1);

      // Advance clock to 1040ms and trigger the scheduled timer
      nowMs = 1040;
      const activeTimer = timers.find((t) => !t.cancelled);
      assert.ok(activeTimer);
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
        intervalMs: 40,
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

      // Even after 120ms (> 40ms), while request #1 is in flight, deltas accumulate instead of queuing concurrent HTTP calls
      nowMs = 5060;
      dispatcher.enqueue('scroll_by', 0, 0.3);
      nowMs = 5120;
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
});
