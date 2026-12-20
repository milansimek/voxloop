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
  documentElement: { dataset: {} },
};

globalThis.window = globalThis;
globalThis.location = {
  search: '',
  origin: 'http://127.0.0.1:8787',
  href: 'http://127.0.0.1:8787/',
};
globalThis.innerWidth = 800;

class FakeEventSource {
  static instances = [];
  constructor(url) {
    this.url = url;
    this.listeners = new Map();
    this.closed = false;
    this.onopen = null;
    this.onmessage = null;
    this.onerror = null;
    FakeEventSource.instances.push(this);
  }
  addEventListener(type, listener) {
    if (!this.listeners.has(type)) {
      this.listeners.set(type, []);
    }
    this.listeners.get(type).push(listener);
  }
  emit(type, payload) {
    const data = typeof payload === 'string' ? payload : JSON.stringify(payload);
    for (const fn of this.listeners.get(type) ?? []) {
      fn({ data });
    }
  }
  close() {
    this.closed = true;
  }
}

let viteServer;
let VoxLoopStore;
let originalFetch;
let originalEventSource;

function jsonResponse(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

async function flushAsync(ms = 20) {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitFor(predicate, timeoutMs = 1500) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await flushAsync(10);
  }
}

describe('Desktop remote window_action SSE bridge & settings toggle', () => {
  before(async () => {
    originalFetch = globalThis.fetch;
    originalEventSource = globalThis.EventSource;
    globalThis.EventSource = FakeEventSource;
    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      server: { middlewareMode: true },
      appType: 'custom',
      logLevel: 'silent',
    });

    const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
    VoxLoopStore = storeMod.VoxLoopStore;
  });

  after(async () => {
    globalThis.fetch = originalFetch;
    globalThis.EventSource = originalEventSource;
    delete globalThis.__TAURI_INTERNALS__;
    if (viteServer) {
      await viteServer.close();
    }
  });

  beforeEach(() => {
    memoryStorage.clear();
    FakeEventSource.instances = [];
    delete globalThis.__TAURI_INTERNALS__;
    globalThis.fetch = originalFetch;
  });

  it('registers window_action SSE listener, executes matching desktop events via Tauri IPC, and posts results', async () => {
    const invokeCalls = [];
    const postedResults = [];

    globalThis.__TAURI_INTERNALS__ = {
      invoke: async (cmd, args) => {
        invokeCalls.push({ cmd, args });
        if (cmd === 'execute_window_action') {
          return {
            id: args.event.id,
            ok: true,
            message: 'Listed 1 window',
            windows: [
              {
                id: 'win-1',
                title: 'Terminal',
                app: 'konsole',
                active: true,
                minimized: false,
                maximized: false,
              },
            ],
          };
        }
        return null;
      },
    };

    globalThis.fetch = async (url, init = {}) => {
      const urlStr = String(url);
      if (urlStr.endsWith('/api/v1/voice/desktop/window/result')) {
        postedResults.push({
          url: urlStr,
          method: init.method,
          body: JSON.parse(String(init.body)),
        });
        return jsonResponse({ ok: true });
      }
      return jsonResponse({});
    };

    memoryStorage.set('voxloop.device_id', 'linux-desktop-1');
    const store = new VoxLoopStore();
    store.settings = { ...store.settings, serverUrl: 'http://127.0.0.1:8787' };
    store.connectStream();

    assert.equal(FakeEventSource.instances.length, 1);
    const es = FakeEventSource.instances[0];
    assert.ok(es.listeners.has('window_action'), 'EventSource must subscribe to window_action');

    // Event for another device must be ignored
    es.emit('window_action', {
      type: 'window_action',
      id: 'wact-other',
      action: 'minimize_all',
      target_device: 'linux-desktop-2',
      created_at: '2026-12-20T23:00:00Z',
    });
    await flushAsync(30);
    assert.equal(invokeCalls.length, 0);
    assert.equal(postedResults.length, 0);

    // Event targeting this desktop device must execute via Tauri IPC and POST result
    es.emit('window_action', {
      type: 'window_action',
      id: 'wact-list-1',
      action: 'list',
      target_device: 'linux-desktop-1',
      query: null,
      from_peer: 'claude-main',
      created_at: '2026-12-20T23:00:01Z',
    });
    await waitFor(() => postedResults.length === 1);

    assert.equal(invokeCalls.length, 1);
    assert.equal(invokeCalls[0].cmd, 'execute_window_action');
    assert.deepEqual(invokeCalls[0].args, {
      event: {
        id: 'wact-list-1',
        action: 'list',
        target_device: 'linux-desktop-1',
        query: null,
        from_peer: 'claude-main',
        created_at: '2026-12-20T23:00:01Z',
      },
    });

    assert.equal(postedResults.length, 1);
    assert.equal(postedResults[0].method, 'POST');
    assert.equal(postedResults[0].url, 'http://127.0.0.1:8787/api/v1/voice/desktop/window/result');
    assert.deepEqual(postedResults[0].body, {
      id: 'wact-list-1',
      ok: true,
      message: 'Listed 1 window',
      windows: [
        {
          id: 'win-1',
          title: 'Terminal',
          app: 'konsole',
          active: true,
          minimized: false,
          maximized: false,
        },
      ],
    });

    store.destroy();
  });

  it('catches Tauri IPC errors and posts a failed WindowActionResult', async () => {
    const postedResults = [];

    globalThis.__TAURI_INTERNALS__ = {
      invoke: async (cmd) => {
        if (cmd === 'execute_window_action') {
          throw new Error('KWin D-Bus session disconnected');
        }
        return null;
      },
    };

    globalThis.fetch = async (url, init = {}) => {
      if (String(url).endsWith('/api/v1/voice/desktop/window/result')) {
        postedResults.push(JSON.parse(String(init.body)));
        return jsonResponse({ ok: true });
      }
      return jsonResponse({});
    };

    memoryStorage.set('voxloop.device_id', 'linux-desktop-err');
    const store = new VoxLoopStore();
    store.settings = { ...store.settings, serverUrl: 'http://127.0.0.1:8787' };
    store.connectStream();

    const es = FakeEventSource.instances[0];
    es.emit('window_action', {
      type: 'window_action',
      id: 'wact-err-1',
      action: 'focus',
      target_device: 'linux-desktop-err',
      query: 'Firefox',
      created_at: '2026-12-20T23:01:00Z',
    });
    await waitFor(() => postedResults.length === 1);

    assert.equal(postedResults.length, 1);
    assert.deepEqual(postedResults[0], {
      id: 'wact-err-1',
      ok: false,
      message: 'KWin D-Bus session disconnected',
    });

    store.destroy();
  });

  it('ignores window_action events outside Tauri desktop runtime', async () => {
    const postedResults = [];
    globalThis.fetch = async (url, init = {}) => {
      if (String(url).endsWith('/api/v1/voice/desktop/window/result')) {
        postedResults.push(JSON.parse(String(init.body)));
        return jsonResponse({ ok: true });
      }
      return jsonResponse({});
    };

    memoryStorage.set('voxloop.device_id', 'web-browser-1');
    const store = new VoxLoopStore();
    store.connectStream();

    const es = FakeEventSource.instances[0];
    es.emit('window_action', {
      type: 'window_action',
      id: 'wact-web-1',
      action: 'list',
      target_device: 'web-browser-1',
      created_at: '2026-12-20T23:02:00Z',
    });
    await flushAsync(30);

    assert.equal(postedResults.length, 0);
    store.destroy();
  });

  it('loads and updates remoteWindowControl via Tauri desktop settings IPC', async () => {
    let persisted = false;
    const calls = [];

    globalThis.__TAURI_INTERNALS__ = {
      invoke: async (cmd, args) => {
        calls.push({ cmd, args });
        if (cmd === 'get_remote_window_control') {
          return persisted;
        }
        if (cmd === 'set_remote_window_control') {
          persisted = Boolean(args.enabled);
          return persisted;
        }
        return null;
      },
    };

    const store = new VoxLoopStore();
    assert.equal(store.remoteWindowControl, true);

    await store.refreshRemoteWindowControl();
    assert.equal(store.remoteWindowControl, false);

    await store.setRemoteWindowControl(true);
    assert.equal(store.remoteWindowControl, true);
    assert.equal(persisted, true);

    assert.deepEqual(
      calls.filter((c) => c.cmd.includes('remote_window_control')),
      [
        { cmd: 'get_remote_window_control', args: {} },
        { cmd: 'set_remote_window_control', args: { enabled: true } },
      ],
    );

    store.destroy();
  });
});
