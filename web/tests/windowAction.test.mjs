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
        from_label: 'claude-main',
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

  it('uploads screenshot_base64 via /api/v1/voice/attachments and posts only attachment_id (no base64) to /desktop/window/result', async () => {
    const pngBytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4]);
    const pngBase64 = Buffer.from(pngBytes).toString('base64');
    const uploads = [];
    const postedResults = [];

    globalThis.__TAURI_INTERNALS__ = {
      invoke: async (cmd, args) => {
        if (cmd === 'execute_window_action') {
          return {
            id: args.event.id,
            ok: true,
            message: 'Captured active window screenshot',
            screenshot_base64: pngBase64,
            screenshot_mime: 'image/png',
            screenshot_filename: 'active-window.png',
          };
        }
        return null;
      },
    };

    globalThis.fetch = async (url, init = {}) => {
      const urlStr = String(url);
      if (urlStr.endsWith('/api/v1/voice/attachments')) {
        const form = init.body;
        const file = form.get('file');
        const bytes = new Uint8Array(await file.arrayBuffer());
        uploads.push({
          url: urlStr,
          method: init.method,
          filename: file.name,
          mime: file.type,
          bytes: Array.from(bytes),
        });
        return jsonResponse({
          id: 'att-01SCREENSHOT',
          url: '/api/v1/voice/attachments/att-01SCREENSHOT',
          mime: 'image/png',
          bytes: bytes.length,
          filename: file.name,
        });
      }
      if (urlStr.endsWith('/api/v1/voice/desktop/window/result')) {
        postedResults.push({
          url: urlStr,
          method: init.method,
          rawBody: String(init.body),
          body: JSON.parse(String(init.body)),
        });
        return jsonResponse({ ok: true });
      }
      return jsonResponse({});
    };

    memoryStorage.set('voxloop.device_id', 'linux-desktop-shot');
    const store = new VoxLoopStore();
    store.settings = { ...store.settings, serverUrl: 'http://127.0.0.1:8787' };
    store.connectStream();

    const es = FakeEventSource.instances[0];
    es.emit('window_action', {
      type: 'window_action',
      id: 'wact-shot-1',
      action: 'screenshot',
      target_device: 'linux-desktop-shot',
      query: 'active',
      from_peer: 'claude-main',
      created_at: '2026-12-21T01:00:00Z',
    });
    await waitFor(() => postedResults.length === 1);

    assert.equal(uploads.length, 1);
    assert.equal(uploads[0].method, 'POST');
    assert.equal(uploads[0].url, 'http://127.0.0.1:8787/api/v1/voice/attachments');
    assert.equal(uploads[0].filename, 'active-window.png');
    assert.equal(uploads[0].mime, 'image/png');
    assert.deepEqual(uploads[0].bytes, Array.from(pngBytes));

    assert.equal(postedResults.length, 1);
    assert.equal(postedResults[0].method, 'POST');
    assert.equal(postedResults[0].url, 'http://127.0.0.1:8787/api/v1/voice/desktop/window/result');
    assert.deepEqual(postedResults[0].body, {
      id: 'wact-shot-1',
      ok: true,
      message: 'Captured active window screenshot',
      attachment_id: 'att-01SCREENSHOT',
    });
    assert.equal('screenshot_base64' in postedResults[0].body, false);
    assert.equal('screenshot_mime' in postedResults[0].body, false);
    assert.equal('screenshot_filename' in postedResults[0].body, false);
    assert.ok(!postedResults[0].rawBody.includes(pngBase64));

    store.destroy();
  });

  it('posts a failed WindowActionResult without base64 when screenshot attachment upload fails', async () => {
    const pngBase64 = Buffer.from([0x89, 0x50, 0x4e, 0x47]).toString('base64');
    const postedResults = [];

    globalThis.__TAURI_INTERNALS__ = {
      invoke: async (cmd, args) => {
        if (cmd === 'execute_window_action') {
          return {
            id: args.event.id,
            ok: true,
            message: 'Captured monitor screenshot',
            screenshot_base64: pngBase64,
            screenshot_mime: 'image/png',
            screenshot_filename: 'monitor.png',
          };
        }
        return null;
      },
    };

    globalThis.fetch = async (url, init = {}) => {
      const urlStr = String(url);
      if (urlStr.endsWith('/api/v1/voice/attachments')) {
        return jsonResponse({ error: 'attachment storage full' }, 507);
      }
      if (urlStr.endsWith('/api/v1/voice/desktop/window/result')) {
        postedResults.push(JSON.parse(String(init.body)));
        return jsonResponse({ ok: true });
      }
      return jsonResponse({});
    };

    memoryStorage.set('voxloop.device_id', 'linux-desktop-shot-fail');
    const store = new VoxLoopStore();
    store.settings = { ...store.settings, serverUrl: 'http://127.0.0.1:8787' };
    store.connectStream();

    const es = FakeEventSource.instances[0];
    es.emit('window_action', {
      type: 'window_action',
      id: 'wact-shot-fail',
      action: 'screenshot',
      target_device: 'linux-desktop-shot-fail',
      query: null,
      created_at: '2026-12-21T01:01:00Z',
    });
    await waitFor(() => postedResults.length === 1);

    assert.equal(postedResults.length, 1);
    assert.equal(postedResults[0].id, 'wact-shot-fail');
    assert.equal(postedResults[0].ok, false);
    assert.match(postedResults[0].message, /^Screenshot upload failed: .*attachment storage full/);
    assert.equal('screenshot_base64' in postedResults[0], false);
    assert.equal('attachment_id' in postedResults[0], false);

    store.destroy();
  });

  it('forwards monitors from Tauri execute_window_action for list_monitors to /desktop/window/result', async () => {
    const invokeCalls = [];
    const postedResults = [];
    const monitors = [
      {
        name: 'DP-1',
        model: 'Dell U2723QE',
        x: 0,
        y: 0,
        width: 3840,
        height: 2160,
        scale: 1.5,
        portrait: false,
        active: true,
      },
      {
        name: 'HDMI-A-1',
        x: 3840,
        y: 0,
        width: 1440,
        height: 2560,
        portrait: true,
        active: false,
      },
    ];

    globalThis.__TAURI_INTERNALS__ = {
      invoke: async (cmd, args) => {
        invokeCalls.push({ cmd, args });
        if (cmd === 'execute_window_action') {
          return {
            id: args.event.id,
            ok: true,
            message: 'Listed 2 monitors',
            monitors,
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

    memoryStorage.set('voxloop.device_id', 'linux-desktop-mon');
    const store = new VoxLoopStore();
    store.settings = { ...store.settings, serverUrl: 'http://127.0.0.1:8787' };
    store.connectStream();

    const es = FakeEventSource.instances[0];
    es.emit('window_action', {
      type: 'window_action',
      id: 'wact-mon-1',
      action: 'list_monitors',
      target_device: 'linux-desktop-mon',
      query: null,
      from_peer: 'claude-main',
      created_at: '2026-12-23T22:50:00Z',
    });
    await waitFor(() => postedResults.length === 1);

    assert.equal(invokeCalls.length, 1);
    assert.equal(invokeCalls[0].cmd, 'execute_window_action');
    assert.equal(invokeCalls[0].args.event.action, 'list_monitors');

    assert.equal(postedResults.length, 1);
    assert.equal(postedResults[0].method, 'POST');
    assert.equal(postedResults[0].url, 'http://127.0.0.1:8787/api/v1/voice/desktop/window/result');
    assert.deepEqual(postedResults[0].body, {
      id: 'wact-mon-1',
      ok: true,
      message: 'Listed 2 monitors',
      monitors,
    });

    store.destroy();
  });

  it('resolves friendly from_label from sessionNicknames or sessions when executing window_action', async () => {
    const invokeCalls = [];
    const postedResults = [];

    globalThis.__TAURI_INTERNALS__ = {
      invoke: async (cmd, args) => {
        invokeCalls.push({ cmd, args });
        if (cmd === 'execute_window_action') {
          return {
            id: args.event.id,
            ok: true,
            message: 'Captured screenshot',
          };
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

    memoryStorage.set('voxloop.device_id', 'linux-desktop-lbl');
    const store = new VoxLoopStore();
    store.settings = { ...store.settings, serverUrl: 'http://127.0.0.1:8787' };
    store.sessionNicknames = { 'claude-nick': 'Frontend Assistant' };
    store.sessions = [
      {
        id: 'sess-1',
        peer: 'claude-sess',
        harness: 'claude',
        host: 'dev-host',
        project: 'voxloop',
        title: 'Voice Inbox Dev',
        source: 'voxloop',
        listening: true,
        last_seen_at: '2026-12-23T23:00:00Z',
      },
    ];
    store.connectStream();

    const es = FakeEventSource.instances[0];
    es.emit('window_action', {
      type: 'window_action',
      id: 'wact-lbl-1',
      action: 'screenshot',
      target_device: 'linux-desktop-lbl',
      from_peer: 'claude-nick',
      created_at: '2026-12-23T23:00:01Z',
    });
    es.emit('window_action', {
      type: 'window_action',
      id: 'wact-lbl-2',
      action: 'screenshot',
      target_device: 'linux-desktop-lbl',
      from_peer: 'claude-sess',
      created_at: '2026-12-23T23:00:02Z',
    });
    es.emit('window_action', {
      type: 'window_action',
      id: 'wact-lbl-3',
      action: 'screenshot',
      target_device: 'linux-desktop-lbl',
      from_peer: null,
      created_at: '2026-12-23T23:00:03Z',
    });

    await waitFor(() => postedResults.length === 3);

    assert.equal(invokeCalls.length, 3);
    assert.equal(invokeCalls[0].args.event.from_label, 'Frontend Assistant');
    assert.equal(invokeCalls[1].args.event.from_label, 'Voice Inbox Dev');
    assert.equal(invokeCalls[2].args.event.from_label, null);

    store.destroy();
  });
});
