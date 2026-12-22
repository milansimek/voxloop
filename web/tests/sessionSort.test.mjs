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

let viteServer;
let buildSessionLastActivityMap;
let resolveSessionLastActivity;
let sortSessions;
let loadSessionsSortMode;
let saveSessionsSortMode;
let formatLastMessageAge;
let STORAGE_SESSIONS_SORT;

function makeSession(overrides = {}) {
  return {
    id: overrides.id ?? `voxloop:${overrides.peer ?? 'session-a'}`,
    peer: overrides.peer ?? 'session-a',
    harness: overrides.harness ?? 'agy',
    host: overrides.host ?? 'dev-box',
    project: overrides.project ?? 'Alpha',
    title: overrides.title ?? 'Alpha',
    nickname: overrides.nickname ?? null,
    source: overrides.source ?? 'voxloop',
    listening: overrides.listening ?? true,
    last_seen_at: overrides.last_seen_at ?? '2026-12-20T10:00:00.000Z',
    ...overrides,
  };
}

function makeMessage(overrides = {}) {
  return {
    id: overrides.id ?? 'msg-1',
    mode: overrides.mode ?? 'notify',
    status: overrides.status ?? 'waiting',
    agent_peer: overrides.agent_peer ?? 'session-a',
    harness: overrides.harness ?? 'agy',
    host: overrides.host ?? 'dev-box',
    project: overrides.project ?? 'Alpha',
    session_title: overrides.session_title ?? 'Alpha',
    spoken_text: overrides.spoken_text ?? 'Build completed.',
    lang: 'en',
    voice_id: 'en-US-Chirp3-HD-Zephyr',
    choices: [],
    created_at: overrides.created_at ?? '2026-12-20T10:05:00.000Z',
    ...overrides,
  };
}

function makeDispatch(overrides = {}) {
  return {
    id: overrides.id ?? 'disp-1',
    peer: overrides.peer ?? 'session-a',
    source: overrides.source ?? 'voxloop',
    project: overrides.project ?? 'Alpha',
    title: overrides.title ?? 'Alpha',
    text: overrides.text ?? 'Run the test suite.',
    delivered: overrides.delivered ?? true,
    created_at: overrides.created_at ?? '2026-12-20T10:06:00.000Z',
    ...overrides,
  };
}

describe('Sessions panel sorting and persistence', () => {
  before(async () => {
    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      server: { middlewareMode: true },
      appType: 'custom',
      logLevel: 'silent',
    });
    const mod = await viteServer.ssrLoadModule('/src/lib/sessionSort.ts');
    buildSessionLastActivityMap = mod.buildSessionLastActivityMap;
    resolveSessionLastActivity = mod.resolveSessionLastActivity;
    sortSessions = mod.sortSessions;
    loadSessionsSortMode = mod.loadSessionsSortMode;
    saveSessionsSortMode = mod.saveSessionsSortMode;
    formatLastMessageAge = mod.formatLastMessageAge;
    STORAGE_SESSIONS_SORT = mod.STORAGE_SESSIONS_SORT;
  });

  after(async () => {
    if (viteServer) {
      await viteServer.close();
    }
  });

  beforeEach(() => {
    memoryStorage.clear();
  });

  it('places the session with the newest incoming message or outgoing dispatch at index 0 in recent mode, even if currently idle', () => {
    const sessions = [
      makeSession({
        peer: 'quiet-listening',
        title: 'Quiet Listening',
        listening: true,
        last_seen_at: '2026-12-20T12:00:00.000Z',
      }),
      makeSession({
        peer: 'idle-just-messaged',
        title: 'Idle Just Messaged',
        listening: false,
        last_seen_at: '2026-12-20T11:50:00.000Z',
      }),
      makeSession({
        peer: 'older-chat',
        title: 'Older Chat',
        listening: true,
        last_seen_at: '2026-12-20T11:55:00.000Z',
      }),
      makeSession({
        peer: 'replied-recently',
        title: 'Replied Recently',
        listening: true,
        last_seen_at: '2026-12-20T11:40:00.000Z',
      }),
    ];

    const messages = [
      makeMessage({
        id: 'm-old-replied',
        agent_peer: 'replied-recently',
        status: 'replied',
        created_at: '2026-12-20T11:10:00.000Z',
        replied_at: '2026-12-20T11:58:00.000Z',
      }),
      makeMessage({
        id: 'm-older',
        agent_peer: 'older-chat',
        created_at: '2026-12-20T11:30:00.000Z',
      }),
      makeMessage({
        id: 'm-newest',
        agent_peer: 'idle-just-messaged',
        created_at: '2026-12-20T11:59:00.000Z',
      }),
    ];

    const dispatches = [
      makeDispatch({
        id: 'd-older',
        peer: 'older-chat',
        created_at: '2026-12-20T11:45:00.000Z',
      }),
    ];

    const ordered = sortSessions(sessions, 'recent', { messages, dispatches });
    assert.deepEqual(
      ordered.map((s) => s.peer),
      ['idle-just-messaged', 'replied-recently', 'older-chat', 'quiet-listening'],
    );
  });

  it('places a session with the newest outgoing dispatch at index 0 in recent mode', () => {
    const sessions = [
      makeSession({ peer: 'agent-incoming', title: 'Incoming', listening: true }),
      makeSession({ peer: 'agent-dispatched', title: 'Dispatched', listening: false }),
      makeSession({ peer: 'agent-quiet', title: 'Quiet', listening: true }),
    ];

    const messages = [
      makeMessage({
        id: 'm-1',
        agent_peer: 'agent-incoming',
        created_at: '2026-12-20T11:00:00.000Z',
      }),
    ];

    const dispatches = [
      makeDispatch({
        id: 'd-newest',
        peer: 'agent-dispatched',
        created_at: '2026-12-20T11:05:00.000Z',
      }),
    ];

    const ordered = sortSessions(sessions, 'recent', { messages, dispatches });
    assert.deepEqual(
      ordered.map((s) => s.peer),
      ['agent-dispatched', 'agent-incoming', 'agent-quiet'],
    );
  });

  it('falls back to listening first, then last_seen_at desc, then name A-Z for sessions without communication history', () => {
    const sessions = [
      makeSession({
        peer: 'idle-new',
        title: 'Delta',
        listening: false,
        last_seen_at: '2026-12-20T12:00:00.000Z',
      }),
      makeSession({
        peer: 'listen-old',
        title: 'Charlie',
        listening: true,
        last_seen_at: '2026-12-20T10:00:00.000Z',
      }),
      makeSession({
        peer: 'listen-tie-b',
        title: 'Bravo',
        listening: true,
        last_seen_at: '2026-12-20T11:00:00.000Z',
      }),
      makeSession({
        peer: 'listen-tie-a',
        title: 'Alpha',
        listening: true,
        last_seen_at: '2026-12-20T11:00:00.000Z',
      }),
      makeSession({
        peer: 'idle-old',
        title: 'Echo',
        listening: false,
        last_seen_at: '2026-12-20T09:00:00.000Z',
      }),
    ];

    const ordered = sortSessions(sessions, 'recent', { messages: [], dispatches: [] });
    assert.deepEqual(
      ordered.map((s) => s.peer),
      ['listen-tie-a', 'listen-tie-b', 'listen-old', 'idle-new', 'idle-old'],
    );
  });

  it('preserves listening-first then last_seen_at desc ordering in status (Active) mode regardless of chat recency', () => {
    const sessions = [
      makeSession({
        peer: 'idle-chatted',
        title: 'Idle Chatted',
        listening: false,
        last_seen_at: '2026-12-20T12:00:00.000Z',
      }),
      makeSession({
        peer: 'listen-older',
        title: 'Listen Older',
        listening: true,
        last_seen_at: '2026-12-20T11:00:00.000Z',
      }),
      makeSession({
        peer: 'listen-newer',
        title: 'Listen Newer',
        listening: true,
        last_seen_at: '2026-12-20T11:30:00.000Z',
      }),
    ];

    const messages = [
      makeMessage({
        id: 'm-idle',
        agent_peer: 'idle-chatted',
        created_at: '2026-12-20T12:05:00.000Z',
      }),
    ];

    const ordered = sortSessions(sessions, 'status', { messages, dispatches: [] });
    assert.deepEqual(
      ordered.map((s) => s.peer),
      ['listen-newer', 'listen-older', 'idle-chatted'],
    );
  });

  it('sorts alphabetically by display label (nickname || store nickname || title || project || peer) in name (A-Z) mode', () => {
    const sessions = [
      makeSession({
        peer: 'peer-z',
        title: 'Zebra Service',
        project: 'zebra',
        nickname: 'Alex',
        listening: false,
      }),
      makeSession({
        peer: 'peer-m',
        title: '',
        project: 'middle-app',
        nickname: null,
        listening: true,
      }),
      makeSession({
        peer: 'peer-c',
        title: 'Charlie Worker',
        project: 'charlie',
        nickname: null,
        listening: true,
      }),
      makeSession({
        peer: 'peer-b',
        title: 'Zulu Worker',
        project: 'zulu',
        nickname: null,
        listening: true,
      }),
      makeSession({
        peer: 'omega-peer',
        title: '',
        project: '',
        nickname: null,
        listening: true,
      }),
    ];

    const ordered = sortSessions(sessions, 'name', {
      messages: [],
      dispatches: [],
      nicknames: { 'peer-b': 'Bella' },
    });

    assert.deepEqual(
      ordered.map((s) => s.peer),
      ['peer-z', 'peer-b', 'peer-c', 'peer-m', 'omega-peer'],
    );
  });

  it('matches peers cleanly across messages (agent_peer) and dispatches (peer) while ignoring invalid timestamps', () => {
    const activity = buildSessionLastActivityMap(
      [
        makeMessage({
          id: 'm-valid',
          agent_peer: ' session-a ',
          created_at: '2026-12-20T10:00:00.000Z',
          replied_at: '2026-12-20T10:04:00.000Z',
        }),
        makeMessage({
          id: 'm-invalid',
          agent_peer: 'session-a',
          created_at: 'not-a-timestamp',
        }),
      ],
      [
        makeDispatch({
          id: 'd-older',
          peer: 'session-a',
          created_at: '2026-12-20T10:02:00.000Z',
        }),
        makeDispatch({
          id: 'd-other',
          peer: 'session-b',
          created_at: '2026-12-20T10:08:00.000Z',
        }),
      ],
    );

    assert.equal(activity.get('session-a'), '2026-12-20T10:04:00.000Z');
    assert.equal(activity.get('session-b'), '2026-12-20T10:08:00.000Z');
    assert.equal(activity.has('session-c'), false);
  });

  it('persists sort mode in localStorage under voxloop.sessionsSort with recent as default', () => {
    assert.equal(loadSessionsSortMode(), 'recent');

    saveSessionsSortMode('status');
    assert.equal(memoryStorage.get(STORAGE_SESSIONS_SORT), 'status');
    assert.equal(loadSessionsSortMode(), 'status');

    saveSessionsSortMode('name');
    assert.equal(loadSessionsSortMode(), 'name');

    memoryStorage.set(STORAGE_SESSIONS_SORT, 'invalid-mode');
    assert.equal(loadSessionsSortMode(), 'recent');
  });

  it('formats concise relative last-message age labels', () => {
    const now = Date.parse('2026-12-20T12:00:00.000Z');
    assert.equal(formatLastMessageAge('2026-12-20T11:59:35.000Z', now), 'Last msg now');
    assert.equal(formatLastMessageAge('2026-12-20T11:55:00.000Z', now), 'Last msg 5m ago');
    assert.equal(formatLastMessageAge('2026-12-20T09:00:00.000Z', now), 'Last msg 3h ago');
    assert.equal(formatLastMessageAge('2026-12-18T12:00:00.000Z', now), 'Last msg 2d ago');
    assert.equal(formatLastMessageAge(null, now), '');
    assert.equal(formatLastMessageAge('bad-iso', now), '');
  });

  it('incorporates session.last_interaction_at in recent mode and merges with newer live activity', () => {
    const sessions = [
      makeSession({
        peer: 'quiet-listening',
        title: 'Quiet Listening',
        listening: true,
        last_seen_at: '2026-12-20T12:55:00.000Z',
        last_interaction_at: null,
      }),
      makeSession({
        peer: 'history-only',
        title: 'History Only',
        listening: false,
        last_seen_at: '2026-12-20T09:00:00.000Z',
        last_interaction_at: '2026-12-20T11:45:00.000Z',
      }),
      makeSession({
        peer: 'live-updated',
        title: 'Live Updated',
        listening: true,
        last_seen_at: '2026-12-20T11:00:00.000Z',
        last_interaction_at: '2026-12-20T11:00:00.000Z',
      }),
      makeSession({
        peer: 'invalid-history',
        title: 'Invalid History',
        listening: true,
        last_seen_at: '2026-12-20T12:50:00.000Z',
        last_interaction_at: 'not-a-timestamp',
      }),
    ];

    const dispatches = [
      makeDispatch({
        id: 'd-live',
        peer: 'live-updated',
        created_at: '2026-12-20T12:15:00.000Z',
      }),
    ];

    const activityMap = buildSessionLastActivityMap([], dispatches);
    assert.equal(resolveSessionLastActivity(sessions[1], activityMap), '2026-12-20T11:45:00.000Z');
    assert.equal(resolveSessionLastActivity(sessions[2], activityMap), '2026-12-20T12:15:00.000Z');
    assert.equal(resolveSessionLastActivity(sessions[3], activityMap), null);

    const ordered = sortSessions(sessions, 'recent', {
      messages: [],
      dispatches,
      lastActivityByPeer: activityMap,
    });
    assert.deepEqual(
      ordered.map((s) => s.peer),
      ['live-updated', 'history-only', 'quiet-listening', 'invalid-history'],
    );
  });
});
