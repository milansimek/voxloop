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

let viteServer;
let buildSessionConversation;
let buildSessionHistoryOptions;
let VoxLoopStore;
let fetchCalls = [];

function makeSession(peer, overrides = {}) {
  return {
    id: `voxloop:${peer}`,
    peer,
    harness: 'claude',
    host: 'dev-host',
    project: overrides.project ?? peer,
    title: overrides.title ?? peer,
    source: 'voxloop',
    listening: true,
    last_seen_at: '2026-12-23T12:00:00.000Z',
    ...overrides,
  };
}

function makeMessage(overrides = {}) {
  return {
    id: overrides.id ?? 'msg-1',
    mode: overrides.mode ?? 'notify',
    status: overrides.status ?? 'waiting',
    agent_peer: overrides.agent_peer ?? 'agent-alpha',
    harness: overrides.harness ?? 'claude',
    host: overrides.host ?? 'dev-host',
    project: overrides.project ?? 'Project Alpha',
    session_title: overrides.session_title ?? 'Project Alpha',
    spoken_text: overrides.spoken_text ?? 'Task update.',
    lang: 'en',
    voice_id: overrides.voice_id ?? 'en-US-Standard-A',
    choices: overrides.choices ?? [],
    created_at: overrides.created_at ?? '2026-12-23T12:00:00.000Z',
    ...overrides,
  };
}

function makeAttachment(id, overrides = {}) {
  return {
    id,
    url: `/api/v1/voice/attachments/${id}`,
    mime: overrides.mime ?? 'image/png',
    filename: overrides.filename ?? 'screenshot.png',
    width: overrides.width ?? 1920,
    height: overrides.height ?? 1080,
    bytes: overrides.bytes ?? 142_000,
    ...overrides,
  };
}

describe('Agent message attachments & silent message_created behavior', () => {
  before(async () => {
    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      server: { middlewareMode: true },
      appType: 'custom',
      logLevel: 'silent',
    });
    const convMod = await viteServer.ssrLoadModule('/src/lib/conversation.ts');
    buildSessionConversation = convMod.buildSessionConversation;
    buildSessionHistoryOptions = convMod.buildSessionHistoryOptions;

    const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
    VoxLoopStore = storeMod.VoxLoopStore;
  });

  after(async () => {
    if (viteServer) {
      await viteServer.close();
    }
  });

  beforeEach(() => {
    memoryStorage.clear();
    fetchCalls = [];
    globalThis.fetch = async (url, init = {}) => {
      fetchCalls.push({ url: String(url), method: (init.method || 'GET').toUpperCase() });
      return new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { 'content-type': 'application/json' },
      });
    };
  });

  it('includes dismissed agent attachment messages in the session thread with clean previews and zero waiting count', () => {
    const shot1 = makeAttachment('att-shot-1', { filename: 'desktop-1.png' });
    const shot2 = makeAttachment('att-shot-2', { filename: 'desktop-2.png' });
    const pdf = makeAttachment('att-pdf-1', {
      mime: 'application/pdf',
      filename: 'trace-report.pdf',
      width: undefined,
      height: undefined,
      bytes: 48_000,
    });

    const messages = [
      makeMessage({
        id: 'm-captioned',
        agent_peer: 'agent-alpha',
        status: 'dismissed',
        audio_url: null,
        spoken_text: 'Captured desktop screenshot.',
        attachments: [shot1],
        created_at: '2026-12-23T12:01:00.000Z',
      }),
      makeMessage({
        id: 'm-image-only',
        agent_peer: 'agent-beta',
        status: 'dismissed',
        audio_url: null,
        spoken_text: '   ',
        attachments: [shot1, shot2],
        created_at: '2026-12-23T12:02:00.000Z',
      }),
      makeMessage({
        id: 'm-file-only',
        agent_peer: 'agent-gamma',
        status: 'dismissed',
        audio_url: null,
        spoken_text: '',
        attachments: [pdf],
        created_at: '2026-12-23T12:03:00.000Z',
      }),
    ];

    const alphaTurns = buildSessionConversation('agent-alpha', messages, []);
    assert.equal(alphaTurns.length, 1);
    assert.equal(alphaTurns[0].kind, 'agent');
    assert.equal(alphaTurns[0].message.status, 'dismissed');
    assert.equal(alphaTurns[0].message.audio_url, null);
    assert.equal(alphaTurns[0].message.attachments?.length, 1);
    assert.equal(alphaTurns[0].message.attachments?.[0].id, 'att-shot-1');

    const options = buildSessionHistoryOptions([], messages, []);
    const byPeer = new Map(options.map((opt) => [opt.peer, opt]));

    assert.equal(byPeer.get('agent-alpha')?.waitingCount, 0);
    assert.equal(byPeer.get('agent-alpha')?.lastPreview, 'Captured desktop screenshot.');

    assert.equal(byPeer.get('agent-beta')?.waitingCount, 0);
    assert.equal(byPeer.get('agent-beta')?.lastPreview, '2 images');

    assert.equal(byPeer.get('agent-gamma')?.waitingCount, 0);
    assert.equal(byPeer.get('agent-gamma')?.lastPreview, 'trace-report.pdf');
  });

  it('adds silent dismissed message_created to thread without chatFollowIncoming hijack, selection change, TTS enqueue, or auto-ack', () => {
    const store = new VoxLoopStore();
    store.sessions = [
      makeSession('agent-alpha', { title: 'Alpha' }),
      makeSession('agent-beta', { title: 'Beta' }),
    ];
    store.viewMode = 'chat';
    store.updateSettings({ chatFollowIncoming: true });
    store.activeSpeakerDeviceId = store.deviceId;

    const createdForTts = [];
    store.setLifecycleListeners({
      onMessageCreated: (msg) => createdForTts.push(msg.id),
    });

    const olderWaitingNotify = makeMessage({
      id: 'm-alpha-notify',
      agent_peer: 'agent-alpha',
      mode: 'notify',
      status: 'waiting',
      spoken_text: 'Tests passed on alpha.',
      created_at: '2026-12-23T12:00:00.000Z',
    });

    store.applyStreamEvent({
      type: 'queue_snapshot',
      messages: [olderWaitingNotify],
      dispatches: [],
      devices: [],
      active_speaker_device_id: store.deviceId,
      unread_count: 1,
    });
    store.selectChatSession('agent-alpha');

    assert.equal(store.activeThreadPeer, 'agent-alpha');
    assert.equal(store.selectedMessageId, 'm-alpha-notify');
    assert.equal(store.unreadCount, 1);

    const silentScreenshot = makeMessage({
      id: 'm-beta-shot',
      agent_peer: 'agent-beta',
      mode: 'notify',
      status: 'dismissed',
      audio_url: null,
      spoken_text: 'Captured desktop screenshot.',
      attachments: [makeAttachment('att-silent-1')],
      created_at: '2026-12-23T12:01:00.000Z',
    });

    store.applyStreamEvent({
      type: 'message_created',
      message: silentScreenshot,
      unread_count: 1,
    });

    // Appears in messages and in agent-beta's conversation thread
    assert.ok(store.messages.some((m) => m.id === 'm-beta-shot'));
    const betaTurns = buildSessionConversation('agent-beta', store.messages, store.dispatches);
    assert.equal(betaTurns.length, 1);
    assert.equal(betaTurns[0].kind, 'agent');
    assert.equal(betaTurns[0].message.attachments?.[0].id, 'att-silent-1');

    // Must NOT hijack chat thread, selection, TTS queue, or auto-ack older notifications
    assert.equal(store.activeThreadPeer, 'agent-alpha');
    assert.equal(store.selectedMessageId, 'm-alpha-notify');
    assert.equal(store.unreadCount, 1);
    assert.deepEqual(createdForTts, []);
    assert.equal(
      store.messages.find((m) => m.id === 'm-alpha-notify')?.status,
      'waiting',
      'older waiting notification must remain waiting',
    );
    assert.equal(
      fetchCalls.some((c) => c.url.includes('/dismiss')),
      false,
      'must not auto-dismiss older notifications',
    );
  });

  it('does not auto-select silent dismissed message_created in inbox view, while waiting messages still follow and enqueue TTS', () => {
    const store = new VoxLoopStore();
    store.sessions = [
      makeSession('agent-alpha', { title: 'Alpha' }),
      makeSession('agent-beta', { title: 'Beta' }),
    ];
    store.activeSpeakerDeviceId = store.deviceId;

    const createdForTts = [];
    store.setLifecycleListeners({
      onMessageCreated: (msg) => createdForTts.push(msg.id),
    });

    // Inbox starts empty; silent screenshot arrives -> added, not auto-selected, no TTS
    store.applyStreamEvent({
      type: 'message_created',
      message: makeMessage({
        id: 'm-silent-empty',
        agent_peer: 'agent-alpha',
        status: 'dismissed',
        audio_url: null,
        spoken_text: 'Captured desktop screenshot.',
        attachments: [makeAttachment('att-empty-1')],
        created_at: '2026-12-23T12:00:00.000Z',
      }),
      unread_count: 0,
    });

    assert.ok(store.messages.some((m) => m.id === 'm-silent-empty'));
    assert.equal(store.selectedMessageId, null);
    assert.deepEqual(createdForTts, []);

    // Now switch to chat mode on agent-alpha with chatFollowIncoming enabled
    store.viewMode = 'chat';
    store.updateSettings({ chatFollowIncoming: true });
    store.selectChatSession('agent-alpha');

    // A normal waiting message from agent-beta still follows, updates selection, and enqueues TTS
    store.applyStreamEvent({
      type: 'message_created',
      message: makeMessage({
        id: 'm-beta-waiting',
        agent_peer: 'agent-beta',
        mode: 'notify',
        status: 'waiting',
        spoken_text: 'Build finished on beta.',
        created_at: '2026-12-23T12:02:00.000Z',
      }),
      unread_count: 1,
    });

    assert.equal(store.activeThreadPeer, 'agent-beta');
    assert.deepEqual(createdForTts, ['m-beta-waiting']);
    assert.equal(store.unreadCount, 1);
  });
});
