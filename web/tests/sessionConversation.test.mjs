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
let buildSessionConversation;
let countSessionConversationTurns;
let buildSessionHistoryOptions;
let expectedNotifyReplyPrefix;
let VoxLoopStore;

function makeMessage(overrides = {}) {
  return {
    id: overrides.id ?? 'msg-1',
    mode: overrides.mode ?? 'notify',
    status: overrides.status ?? 'replied',
    agent_peer: overrides.agent_peer ?? 'agy-growth-1',
    harness: overrides.harness ?? 'agy',
    host: overrides.host ?? 'dev-box',
    project: overrides.project ?? 'Growth Dashboard',
    session_title: overrides.session_title ?? 'Growth Dashboard',
    spoken_text: overrides.spoken_text ?? 'Sync finished.',
    lang: 'en',
    voice_id: 'en-AU-Chirp3-HD-Zephyr',
    choices: overrides.choices ?? [],
    created_at: overrides.created_at ?? '2026-12-20T00:10:00.000Z',
    ...overrides,
  };
}

function makeDispatch(overrides = {}) {
  return {
    id: overrides.id ?? 'disp-1',
    peer: overrides.peer ?? 'agy-growth-1',
    source: overrides.source ?? 'voxloop',
    project: overrides.project ?? 'Growth Dashboard',
    title: overrides.title ?? 'Growth Dashboard',
    text: overrides.text ?? 'Check cache status.',
    from_device: 'android-phone',
    delivered: overrides.delivered ?? true,
    created_at: overrides.created_at ?? '2026-12-20T00:12:00.000Z',
    ...overrides,
  };
}

function makeAttachment(id, filename = 'shot.png') {
  return {
    id,
    url: `/api/v1/voice/attachments/${id}`,
    mime: 'image/png',
    width: 720,
    height: 1600,
    bytes: 84210,
    filename,
  };
}

describe('Per-session conversation thread builder & store lifecycle', () => {
  before(async () => {
    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      server: { middlewareMode: true },
      appType: 'custom',
      logLevel: 'silent',
    });
    const convMod = await viteServer.ssrLoadModule('/src/lib/conversation.ts');
    buildSessionConversation = convMod.buildSessionConversation;
    countSessionConversationTurns = convMod.countSessionConversationTurns;
    buildSessionHistoryOptions = convMod.buildSessionHistoryOptions;
    expectedNotifyReplyPrefix = convMod.expectedNotifyReplyPrefix;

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
  });

  it('orders agent messages, replies, and direct dispatches chronologically (oldest -> newest) for a single peer', () => {
    const messages = [
      makeMessage({
        id: 'm-new',
        mode: 'ask',
        status: 'waiting',
        spoken_text: 'Deploy to staging now?',
        created_at: '2026-12-20T00:15:00.000Z',
      }),
      makeMessage({
        id: 'm-other',
        agent_peer: 'claude-other',
        spoken_text: 'Unrelated peer message',
        created_at: '2026-12-20T00:11:00.000Z',
      }),
      makeMessage({
        id: 'm-old',
        mode: 'ask',
        status: 'replied',
        spoken_text: 'Should I run Option A or Option B?',
        reply_text: 'Run Option A please',
        reply_via: 'voice',
        created_at: '2026-12-20T00:10:00.000Z',
        replied_at: '2026-12-20T00:10:25.000Z',
      }),
    ];

    const dispatches = [
      makeDispatch({
        id: 'd-1',
        text: 'Also clear nldev cache afterwards.',
        created_at: '2026-12-20T00:12:00.000Z',
      }),
      makeDispatch({
        id: 'd-other',
        peer: 'claude-other',
        text: 'Message for another agent',
        created_at: '2026-12-20T00:13:00.000Z',
      }),
    ];

    const turns = buildSessionConversation('agy-growth-1', messages, dispatches);

    assert.deepEqual(
      turns.map((t) => ({
        kind: t.kind,
        text: t.kind === 'agent' ? t.message.spoken_text : t.text,
      })),
      [
        { kind: 'agent', text: 'Should I run Option A or Option B?' },
        { kind: 'user', text: 'Run Option A please' },
        { kind: 'user', text: 'Also clear nldev cache afterwards.' },
        { kind: 'agent', text: 'Deploy to staging now?' },
      ],
    );
  });

  it('deduplicates forwarded [Reply to "..."] notify dispatches for short, truncated (>72 chars), and quoted messages while preserving attachments', () => {
    const longSpoken =
      'Got it, running "Option A" now — syncing those 2,298 NL source images plus the missing category and option files from e1, then clearing cache.';
    const shortSpoken = 'Ready for your screenshot.';
    const shot = makeAttachment('att-1', 'screen.png');

    const messages = [
      makeMessage({
        id: 'm-long',
        mode: 'notify',
        status: 'replied',
        spoken_text: longSpoken,
        reply_text: 'Yeah just run it',
        reply_via: 'voice',
        created_at: '2026-12-20T00:10:00.000Z',
        replied_at: '2026-12-20T00:10:12.000Z',
      }),
      makeMessage({
        id: 'm-short-att',
        mode: 'notify',
        status: 'replied',
        spoken_text: shortSpoken,
        reply_text: '',
        reply_via: 'text',
        reply_attachments: [shot],
        created_at: '2026-12-20T00:14:00.000Z',
        replied_at: '2026-12-20T00:14:05.000Z',
      }),
    ];

    const dispatches = [
      makeDispatch({
        id: 'd-dup-long',
        text: `${expectedNotifyReplyPrefix(longSpoken)} Yeah just run it`,
        delivered: true,
        created_at: '2026-12-20T00:10:12.500Z',
      }),
      makeDispatch({
        id: 'd-dup-att',
        text: `${expectedNotifyReplyPrefix(shortSpoken)} `,
        delivered: false,
        attachments: [shot],
        created_at: '2026-12-20T00:14:05.200Z',
      }),
      // A distinct direct dispatch sent later with identical text must NOT be deduplicated
      makeDispatch({
        id: 'd-real-later',
        text: 'Yeah just run it',
        delivered: true,
        created_at: '2026-12-20T00:25:00.000Z',
      }),
    ];

    const turns = buildSessionConversation('agy-growth-1', messages, dispatches);
    assert.equal(turns.length, 5);
    assert.deepEqual(
      turns.map((t) => (t.kind === 'agent' ? `A:${t.message.id}` : `U:${t.key}:${t.text}`)),
      [
        'A:m-long',
        'U:reply:m-long:Yeah just run it',
        'A:m-short-att',
        'U:reply:m-short-att:',
        'U:dispatch:d-real-later:Yeah just run it',
      ],
    );

    const attUserTurn = turns[3];
    assert.equal(attUserTurn.kind, 'user');
    assert.equal(attUserTurn.attachments.length, 1);
    assert.equal(attUserTurn.attachments[0].id, 'att-1');
    assert.equal(attUserTurn.delivered, false, 'preserves delivered status from merged dispatch');
  });

  it('strips orphaned [Reply to "..."] prefix cleanly into replyToSnippet when original message is absent', () => {
    const turns = buildSessionConversation(
      'agy-growth-1',
      [],
      [
        makeDispatch({
          id: 'd-orphan',
          text: '[Reply to "Older notification that aged out"] Sounds good, proceed.',
          created_at: '2026-12-20T00:05:00.000Z',
        }),
      ],
    );

    assert.equal(turns.length, 1);
    assert.equal(turns[0].kind, 'user');
    assert.equal(turns[0].text, 'Sounds good, proceed.');
    assert.equal(turns[0].replyToSnippet, 'Older notification that aged out');
  });

  it('computes deduplicated counts and session history options across sessions, messages, and dispatches', () => {
    const longSpoken = 'Syncing NL assets now.';
    const messages = [
      makeMessage({
        id: 'm-1',
        agent_peer: 'agy-growth-1',
        status: 'replied',
        spoken_text: longSpoken,
        reply_text: 'Thanks',
        created_at: '2026-12-20T00:10:00.000Z',
        replied_at: '2026-12-20T00:10:08.000Z',
      }),
      makeMessage({
        id: 'm-2',
        agent_peer: 'claude-ops',
        status: 'waiting',
        mode: 'ask',
        spoken_text: 'Approve deploy?',
        project: 'Ops',
        session_title: 'Ops Deploy',
        created_at: '2026-12-20T00:09:00.000Z',
      }),
    ];
    const dispatches = [
      makeDispatch({
        id: 'd-dup',
        peer: 'agy-growth-1',
        text: `${expectedNotifyReplyPrefix(longSpoken)} Thanks`,
        created_at: '2026-12-20T00:10:08.300Z',
      }),
    ];
    const sessions = [
      {
        id: 'voxloop:agy-growth-1',
        peer: 'agy-growth-1',
        harness: 'agy',
        host: 'dev-box',
        project: 'Growth Dashboard',
        title: 'Growth Dashboard',
        nickname: 'Maya',
        source: 'voxloop',
        listening: true,
        last_seen_at: '2026-12-20T00:10:00.000Z',
      },
    ];

    assert.equal(countSessionConversationTurns('agy-growth-1', messages, dispatches), 2);

    const options = buildSessionHistoryOptions(sessions, messages, dispatches);
    assert.equal(options.length, 2);
    // Session with waiting message is prioritized first
    assert.equal(options[0].peer, 'claude-ops');
    assert.equal(options[0].waitingCount, 1);
    assert.equal(options[1].peer, 'agy-growth-1');
    assert.equal(options[1].label, 'Maya (Growth Dashboard)');
    assert.equal(options[1].turnCount, 2);
  });

  it('scopes composer reply state and auto-pinning cleanly when opening and closing a session thread in VoxLoopStore', () => {
    const store = new VoxLoopStore();
    store.sessions = [
      {
        id: 'voxloop:session-a',
        peer: 'session-a',
        harness: 'agy',
        host: 'dev-box',
        project: 'Alpha',
        title: 'Alpha',
        source: 'voxloop',
        listening: true,
        last_seen_at: '2026-12-20T00:12:00.000Z',
      },
      {
        id: 'voxloop:session-b',
        peer: 'session-b',
        harness: 'claude',
        host: 'dev-box',
        project: 'Beta',
        title: 'Beta',
        source: 'voxloop',
        listening: true,
        last_seen_at: '2026-12-20T00:12:00.000Z',
      },
    ];

    // Session B has a waiting ask message; Session A has none yet
    store.applyStreamEvent({
      type: 'queue_snapshot',
      unread_count: 1,
      active_speaker_device_id: null,
      devices: [],
      messages: [
        makeMessage({
          id: 'm-b-waiting',
          agent_peer: 'session-b',
          mode: 'ask',
          status: 'waiting',
          spoken_text: 'Waiting question from Beta',
          created_at: '2026-12-20T00:11:00.000Z',
        }),
      ],
      dispatches: [],
    });

    assert.equal(store.canReplyToActive, true);
    assert.equal(store.activeMessage?.agent_peer, 'session-b');

    // Open Session A's thread from Sessions tab
    store.activeTab = 'sessions';
    store.openSessionThread('session-a');

    assert.equal(store.activeTab, 'queue');
    assert.equal(store.activeThreadPeer, 'session-a');
    assert.equal(store.pinnedDispatchTarget?.peer, 'session-a');
    assert.equal(
      store.canReplyToActive,
      false,
      'must not allow replying to Session B while viewing Session A thread',
    );
    assert.equal(store.composerMode, 'dispatch');

    // Close thread -> restores global queue & releases auto-pin
    store.closeSessionThread();
    assert.equal(store.activeThreadPeer, null);
    assert.equal(store.pinnedDispatchTarget, null);
    assert.equal(store.canReplyToActive, true);
  });
});
