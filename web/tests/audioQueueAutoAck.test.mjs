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

let viteServer;
let VoxLoopStore;

function makeNotify(id, peer, createdAt) {
  return {
    id,
    mode: 'notify',
    status: 'waiting',
    agent_peer: peer,
    harness: 'agy',
    host: 'dev-box',
    project: 'demo',
    session_title: peer,
    spoken_text: `Update from ${peer}`,
    lang: 'en',
    voice_id: 'en-GB-Chirp3-HD-Enceladus',
    choices: [],
    audio_url: `/api/v1/voice/audio/${id}.opus`,
    duration_ms: 6000,
    created_at: createdAt,
  };
}

describe('Audio queue auto-acknowledge safety', () => {
  const originalFetch = globalThis.fetch;
  let dismissedIds = [];

  before(async () => {
    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      server: { middlewareMode: true },
      appType: 'custom',
      logLevel: 'silent',
    });
    const mod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
    VoxLoopStore = mod.VoxLoopStore;
  });

  after(async () => {
    if (viteServer) {
      await viteServer.close();
    }
  });

  beforeEach(() => {
    memoryStorage.clear();
    dismissedIds = [];
    delete globalThis.__VOXLOOP_NATIVE_ANDROID__;
    delete globalThis.VoxLoopAndroid;
    globalThis.fetch = async (url) => {
      const str = String(url);
      const match = str.match(/\/api\/v1\/voice\/messages\/([^/]+)\/dismiss/);
      if (match) {
        dismissedIds.push(match[1]);
        return new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });
    };
  });

  afterEach(() => {
    globalThis.fetch = originalFetch;
    delete globalThis.__VOXLOOP_NATIVE_ANDROID__;
    delete globalThis.VoxLoopAndroid;
  });

  it('never auto-dismisses older notifications from Android WebView (via VoxLoopAndroid bridge or late onPageFinished flag)', async () => {
    // Case 1: Only synchronous addJavascriptInterface bridge `VoxLoopAndroid` exists at boot
    globalThis.VoxLoopAndroid = { getVersion: () => '0.3.18' };
    const storeBridge = new VoxLoopStore();
    storeBridge.activeSpeakerDeviceId = storeBridge.deviceId;
    assert.equal(storeBridge.nativeAndroidRuntime, true);

    const msgA = makeNotify('msg-a', 'agent-a', '2026-12-19T18:53:36.735Z');
    const msgB = makeNotify('msg-b', 'agent-b', '2026-12-19T18:53:40.592Z');
    storeBridge.applyStreamEvent({ type: 'message_created', message: msgA, unread_count: 1 });
    storeBridge.applyStreamEvent({ type: 'message_created', message: msgB, unread_count: 2 });

    // Case 2: Neither bridge nor flag existed at constructor time; onPageFinished injects flag later
    delete globalThis.VoxLoopAndroid;
    const storeLate = new VoxLoopStore();
    storeLate.activeSpeakerDeviceId = storeLate.deviceId;
    assert.equal(storeLate.nativeAndroidRuntime, false);
    globalThis.__VOXLOOP_NATIVE_ANDROID__ = true;
    assert.equal(storeLate.nativeAndroidRuntime, true);

    const msgC = makeNotify('msg-c', 'agent-a', '2026-12-19T20:18:19.219Z');
    const msgD = makeNotify('msg-d', 'agent-b', '2026-12-19T20:19:21.981Z');
    storeLate.applyStreamEvent({ type: 'message_created', message: msgC, unread_count: 1 });
    storeLate.applyStreamEvent({ type: 'message_created', message: msgD, unread_count: 2 });

    await new Promise((r) => setTimeout(r, 10));
    assert.deepEqual(dismissedIds, [], 'Android WebView must not dismiss older notify while native TTS owns playback');
    assert.equal(storeBridge.getMessageById('msg-a')?.status, 'waiting');
    assert.equal(storeLate.getMessageById('msg-c')?.status, 'waiting');
  });

  it('does not auto-dismiss notifications that are currently playing or queued on Web/Desktop', async () => {
    const store = new VoxLoopStore();
    store.activeSpeakerDeviceId = store.deviceId;
    const pendingAudio = new Set(['msg-a']);
    store.setExternalAudioPlaybackProvider(() => pendingAudio);

    const msgA = makeNotify('msg-a', 'agent-a', '2026-12-19T18:53:36.000Z');
    const msgB = makeNotify('msg-b', 'agent-b', '2026-12-19T18:53:39.000Z');
    const msgC = makeNotify('msg-c', 'agent-c', '2026-12-19T18:53:41.000Z');

    store.applyStreamEvent({ type: 'message_created', message: msgA, unread_count: 1 });
    store.applyStreamEvent({ type: 'message_created', message: msgB, unread_count: 2 });
    pendingAudio.add('msg-b');
    store.applyStreamEvent({ type: 'message_created', message: msgC, unread_count: 3 });

    await new Promise((r) => setTimeout(r, 10));
    assert.deepEqual(dismissedIds, [], 'neither playing msg-a nor queued msg-b may be auto-dismissed');
    assert.equal(store.getMessageById('msg-a')?.status, 'waiting');
    assert.equal(store.getMessageById('msg-b')?.status, 'waiting');
    assert.equal(store.getMessageById('msg-c')?.status, 'waiting');
  });

  it('auto-acknowledges a finished notification once superseded, unless locked for reply', async () => {
    const store = new VoxLoopStore();
    store.activeSpeakerDeviceId = store.deviceId;
    const pendingAudio = new Set(['msg-a', 'msg-b']);
    store.setExternalAudioPlaybackProvider(() => pendingAudio);

    const msgA = makeNotify('msg-a', 'agent-a', '2026-12-19T18:53:36.000Z');
    const msgB = makeNotify('msg-b', 'agent-b', '2026-12-19T18:53:39.000Z');

    store.applyStreamEvent({ type: 'message_created', message: msgA, unread_count: 1 });
    store.applyStreamEvent({ type: 'message_created', message: msgB, unread_count: 2 });

    // While user is recording a reply to msg-a, finishing playback must NOT dismiss msg-a.
    store.setExternalVoiceCaptureProvider(() => ({
      mode: 'reply',
      capturedAt: Date.now(),
      replyMessage: {
        id: 'msg-a',
        agent_peer: 'agent-a',
        mode: 'notify',
        created_at: msgA.created_at,
        label: 'agent-a',
      },
      stickyTarget: null,
    }));
    pendingAudio.delete('msg-a');
    store.acknowledgeFinishedNotificationIfSuperseded('msg-a');
    assert.deepEqual(dismissedIds, []);
    assert.equal(store.getMessageById('msg-a')?.status, 'waiting');

    // Once recording lock releases, finishing playback dismisses the superseded notify cleanly.
    store.setExternalVoiceCaptureProvider(() => null);
    store.acknowledgeFinishedNotificationIfSuperseded('msg-a');
    await new Promise((r) => setTimeout(r, 10));
    assert.deepEqual(dismissedIds, ['msg-a']);
    assert.equal(store.getMessageById('msg-a')?.status, 'dismissed');
    assert.equal(store.getMessageById('msg-b')?.status, 'waiting');
  });

  it('still auto-acknowledges an already-heard older notification when a new message arrives on Web/Desktop', async () => {
    const store = new VoxLoopStore();
    store.activeSpeakerDeviceId = store.deviceId;
    store.setExternalAudioPlaybackProvider(() => new Set());

    const msgA = makeNotify('msg-a', 'agent-a', '2026-12-19T18:50:00.000Z');
    const msgB = makeNotify('msg-b', 'agent-b', '2026-12-19T18:53:00.000Z');

    store.applyStreamEvent({ type: 'message_created', message: msgA, unread_count: 1 });
    store.applyStreamEvent({ type: 'message_created', message: msgB, unread_count: 2 });

    await new Promise((r) => setTimeout(r, 10));
    assert.deepEqual(dismissedIds, ['msg-a']);
    assert.equal(store.getMessageById('msg-a')?.status, 'dismissed');
    assert.equal(store.getMessageById('msg-b')?.status, 'waiting');
  });
});
