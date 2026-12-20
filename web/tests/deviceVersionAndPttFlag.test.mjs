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
globalThis.location = { search: '', origin: 'http://127.0.0.1:8787', href: 'http://127.0.0.1:8787/' };
globalThis.innerWidth = 800;

let viteServer;
let transcribeAudio;
let VoxLoopStore;
let originalFetch;

function jsonResponse(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

describe('Device app_version registration and transcribe is_ptt flag', () => {
  before(async () => {
    originalFetch = globalThis.fetch;
    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      server: { middlewareMode: true },
      appType: 'custom',
      logLevel: 'silent',
    });

    const apiMod = await viteServer.ssrLoadModule('/src/lib/api.ts');
    transcribeAudio = apiMod.transcribeAudio;

    const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
    VoxLoopStore = storeMod.VoxLoopStore;
  });

  after(async () => {
    globalThis.fetch = originalFetch;
    delete globalThis.VoxLoopAndroid;
    delete globalThis.__VOXLOOP_NATIVE_ANDROID__;
    if (viteServer) {
      await viteServer.close();
    }
  });

  beforeEach(() => {
    memoryStorage.clear();
    delete globalThis.VoxLoopAndroid;
    delete globalThis.__VOXLOOP_NATIVE_ANDROID__;
    globalThis.fetch = originalFetch;
  });

  it('includes is_ptt=true on /transcribe only when isPtt is true', async () => {
    const urls = [];
    globalThis.fetch = async (url) => {
      urls.push(String(url));
      return jsonResponse({ text: 'hello', duration_ms: 500, inference_ms: 20 });
    };

    const blob = new Blob([new Uint8Array(64)], { type: 'audio/wav' });

    await transcribeAudio('http://127.0.0.1:8787', blob, 'utterance.wav', true, true);
    await transcribeAudio('http://127.0.0.1:8787', blob, 'reply.webm', false, true, true);

    assert.equal(urls.length, 2);
    const hfParams = new URL(urls[0]).searchParams;
    assert.equal(hfParams.get('strip_fillers'), 'true');
    assert.equal(hfParams.get('verify_speaker'), 'true');
    assert.equal(hfParams.get('is_ptt'), null);

    const pttParams = new URL(urls[1]).searchParams;
    assert.equal(pttParams.get('strip_fillers'), null);
    assert.equal(pttParams.get('verify_speaker'), 'true');
    assert.equal(pttParams.get('is_ptt'), 'true');
  });

  it('advertises web app_version on Web/Desktop, native getVersion() on Android, and omits on Android without getVersion()', async () => {
    const payloads = [];
    globalThis.fetch = async (url, init = {}) => {
      if (String(url).endsWith('/api/v1/voice/devices/register')) {
        payloads.push(JSON.parse(String(init.body)));
        return jsonResponse({ ok: true });
      }
      return jsonResponse({}, 404);
    };

    // 1. Web / Desktop client -> advertises non-empty package version
    const webStore = new VoxLoopStore();
    await webStore.registerSelf();
    assert.equal(payloads.length, 1);
    assert.equal(typeof payloads[0].app_version, 'string');
    assert.ok(payloads[0].app_version.length > 0);

    // 2. Native Android with bridge getVersion() -> advertises native APK version
    globalThis.VoxLoopAndroid = { getVersion: () => '0.3.21' };
    const androidVersionStore = new VoxLoopStore();
    await androidVersionStore.registerSelf();
    assert.equal(payloads.length, 2);
    assert.equal(payloads[1].app_version, '0.3.21');

    // 3. Native Android without getVersion() -> omits app_version so server COALESCE preserves APK version
    globalThis.VoxLoopAndroid = { getDeviceId: () => 'android-1' };
    const androidNoVersionStore = new VoxLoopStore();
    await androidNoVersionStore.registerSelf();
    assert.equal(payloads.length, 3);
    assert.equal('app_version' in payloads[2], false);
  });
});
