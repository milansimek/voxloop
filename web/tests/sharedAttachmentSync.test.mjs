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

let viteServer;
let VoxLoopStore;

function makeAttachment(id, filename = 'screenshot.png') {
  return {
    id,
    url: `/api/v1/voice/attachments/${id}`,
    mime: 'image/png',
    width: 1080,
    height: 1920,
    bytes: 123456,
    filename,
  };
}

describe('Shared attachment pruning when sent natively', () => {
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
  });

  it('prunes a shared screenshot from pendingAttachments when dispatch_sent delivers it natively', () => {
    const store = new VoxLoopStore();
    const shot1 = makeAttachment('att-shared-1', 'shot1.png');
    const shot2 = makeAttachment('att-shared-2', 'shot2.png');

    store.addPendingAttachment(shot1);
    store.addPendingAttachment(shot2);
    assert.deepEqual(store.pendingAttachments.map((a) => a.id), ['att-shared-1', 'att-shared-2']);

    store.applyStreamEvent({
      type: 'dispatch_sent',
      dispatch: {
        id: 'disp-1',
        peer: 'agent-a',
        source: 'voxloop',
        text: 'Check this screenshot',
        from_device: 'android-phone',
        delivered: true,
        created_at: '2026-12-20T00:13:00.000Z',
        attachments: [shot1],
      },
    });

    assert.deepEqual(
      store.pendingAttachments.map((a) => a.id),
      ['att-shared-2'],
      'sent attachment must be cleared while unrelated pending attachments remain',
    );
  });

  it('prunes a shared screenshot from pendingAttachments when message_replied delivers it natively', () => {
    const store = new VoxLoopStore();
    const shot = makeAttachment('att-reply-1', 'reply.png');
    store.addPendingAttachment(shot);

    store.applyStreamEvent({
      type: 'message_replied',
      unread_count: 0,
      message: {
        id: 'msg-1',
        mode: 'notify',
        status: 'replied',
        agent_peer: 'agent-a',
        harness: 'agy',
        host: 'dev-box',
        project: 'demo',
        spoken_text: 'Ready for screenshot',
        lang: 'en',
        voice_id: 'en-GB-Chirp3-HD-Enceladus',
        choices: [],
        reply_text: 'Here you go',
        reply_via: 'voice',
        reply_attachments: [shot],
        created_at: '2026-12-20T00:12:00.000Z',
        replied_at: '2026-12-20T00:13:00.000Z',
      },
    });

    assert.deepEqual(store.pendingAttachments, []);
  });

  it('prunes already-sent screenshots on queue_snapshot after an SSE reconnect', () => {
    const store = new VoxLoopStore();
    const shot = makeAttachment('att-reconnect-1', 'reconnect.png');
    store.addPendingAttachment(shot);

    store.applyStreamEvent({
      type: 'queue_snapshot',
      unread_count: 0,
      active_speaker_device_id: null,
      devices: [],
      messages: [],
      dispatches: [
        {
          id: 'disp-2',
          peer: 'agent-a',
          source: 'voxloop',
          text: 'Sent while reconnecting',
          from_device: 'android-phone',
          delivered: true,
          created_at: '2026-12-20T00:13:05.000Z',
          attachments: [shot],
        },
      ],
    });

    assert.deepEqual(store.pendingAttachments, []);
  });
});
