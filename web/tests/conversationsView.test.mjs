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
let buildSessionHistoryOptions;
let sanitizeSessionOrder;
let orderSessionOptions;
let sortSessionOptionsByRecent;
let sortChatSessionOptions;
let reorderSessionList;
let VoxLoopStore;
let STORAGE_CHAT_SESSION_SORT_MODE;
let clampDragDeltaY;
let computeLandingDeltaY;
let computeTargetIndexWithHysteresis;
let computeSiblingShiftY;
let computeEdgeScrollVelocity;
let originalFetch;

function makeOption(overrides = {}) {
  return {
    peer: overrides.peer ?? 'alpha-agent',
    label: overrides.label ?? 'Alpha',
    nickname: overrides.nickname ?? null,
    project: overrides.project ?? 'Alpha Project',
    listening: overrides.listening ?? true,
    turnCount: overrides.turnCount ?? 1,
    waitingCount: overrides.waitingCount ?? 0,
    lastActivityAt: overrides.lastActivityAt ?? '2026-12-20T00:10:00.000Z',
    lastPreview: overrides.lastPreview ?? 'Ready for review.',
  };
}

function makeMessage(overrides = {}) {
  return {
    id: overrides.id ?? 'msg-1',
    mode: overrides.mode ?? 'notify',
    status: overrides.status ?? 'waiting',
    agent_peer: overrides.agent_peer ?? 'alpha-agent',
    harness: overrides.harness ?? 'agy',
    host: overrides.host ?? 'dev-box',
    project: overrides.project ?? 'Alpha Project',
    session_title: overrides.session_title ?? 'Alpha',
    spoken_text: overrides.spoken_text ?? 'Build finished cleanly.',
    lang: 'en',
    voice_id: 'us_warm_female',
    choices: overrides.choices ?? [],
    created_at: overrides.created_at ?? '2026-12-20T00:10:00.000Z',
    ...overrides,
  };
}

function makeSession(overrides = {}) {
  return {
    id: overrides.id ?? `voxloop:${overrides.peer ?? 'alpha-agent'}`,
    peer: overrides.peer ?? 'alpha-agent',
    harness: overrides.harness ?? 'agy',
    host: overrides.host ?? 'dev-box',
    project: overrides.project ?? 'Alpha Project',
    title: overrides.title ?? 'Alpha',
    nickname: overrides.nickname ?? null,
    source: overrides.source ?? 'voxloop',
    listening: overrides.listening ?? true,
    last_seen_at: overrides.last_seen_at ?? '2026-12-20T00:10:00.000Z',
    last_interaction_at: overrides.last_interaction_at ?? null,
  };
}

function jsonResponse(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

describe('Conversations (Chat) View ordering, previews, and store sync', () => {
  before(async () => {
    originalFetch = globalThis.fetch;
    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      server: { middlewareMode: true },
      appType: 'custom',
      logLevel: 'silent',
    });
    const convMod = await viteServer.ssrLoadModule('/src/lib/conversation.ts');
    buildSessionHistoryOptions = convMod.buildSessionHistoryOptions;
    sanitizeSessionOrder = convMod.sanitizeSessionOrder;
    orderSessionOptions = convMod.orderSessionOptions;
    sortSessionOptionsByRecent = convMod.sortSessionOptionsByRecent;
    sortChatSessionOptions = convMod.sortChatSessionOptions;
    reorderSessionList = convMod.reorderSessionList;

    const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
    VoxLoopStore = storeMod.VoxLoopStore;
    STORAGE_CHAT_SESSION_SORT_MODE = storeMod.STORAGE_CHAT_SESSION_SORT_MODE;

    const viewMod = await viteServer.ssrLoadModule('/src/components/ConversationsView.svelte');
    clampDragDeltaY = viewMod.clampDragDeltaY;
    computeLandingDeltaY = viewMod.computeLandingDeltaY;
    computeTargetIndexWithHysteresis = viewMod.computeTargetIndexWithHysteresis;
    computeSiblingShiftY = viewMod.computeSiblingShiftY;
    computeEdgeScrollVelocity = viewMod.computeEdgeScrollVelocity;
  });

  after(async () => {
    globalThis.fetch = originalFetch;
    if (viteServer) {
      await viteServer.close();
    }
  });

  beforeEach(() => {
    memoryStorage.clear();
    globalThis.innerWidth = 800;
    globalThis.fetch = originalFetch;
  });

  it('sanitizes session order by trimming, dropping blanks, and keeping first occurrence', () => {
    assert.deepEqual(
      sanitizeSessionOrder(['  alpha-agent ', '', 'beta-agent', 'alpha-agent', '   ', 'gamma-agent', 'beta-agent']),
      ['alpha-agent', 'beta-agent', 'gamma-agent'],
    );
  });

  it('preserves exact fixed savedOrder regardless of newer activity or unread counts and appends unseen sessions deterministically', () => {
    const options = [
      makeOption({
        peer: 'gamma-agent',
        label: 'Gamma',
        waitingCount: 5,
        lastActivityAt: '2026-12-20T01:59:00.000Z',
        listening: true,
      }),
      makeOption({
        peer: 'alpha-agent',
        label: 'Alpha',
        waitingCount: 0,
        lastActivityAt: '2026-12-20T00:01:00.000Z',
        listening: false,
      }),
      makeOption({
        peer: 'unseen-zeta',
        label: 'zeta',
        waitingCount: 3,
        lastActivityAt: '2026-12-20T01:58:00.000Z',
        listening: true,
      }),
      makeOption({
        peer: 'unseen-delta',
        label: 'Delta',
        waitingCount: 0,
        lastActivityAt: null,
        listening: true,
      }),
      makeOption({
        peer: 'unseen-idle-a',
        label: 'Apex',
        waitingCount: 9,
        lastActivityAt: '2026-12-20T02:00:00.000Z',
        listening: false,
      }),
      makeOption({
        peer: 'beta-agent',
        label: 'Beta',
        waitingCount: 1,
        lastActivityAt: '2026-12-20T00:30:00.000Z',
        listening: true,
      }),
    ];

    const savedOrder = ['alpha-agent', 'beta-agent', 'gamma-agent'];
    const ordered = orderSessionOptions(options, savedOrder);

    assert.deepEqual(
      ordered.map((o) => o.peer),
      [
        // Fixed saved order first, even though gamma has 5 unread & latest timestamp
        'alpha-agent',
        'beta-agent',
        'gamma-agent',
        // Unseen sessions after pinned ones: listening first (Delta, zeta), then idle (Apex)
        'unseen-delta',
        'unseen-zeta',
        'unseen-idle-a',
      ],
    );

    // Simulating a brand-new message arriving on gamma-agent and unseen-idle-a must NOT move rows
    const updatedOptions = options.map((o) =>
      o.peer === 'gamma-agent'
        ? { ...o, waitingCount: 12, lastActivityAt: '2026-12-20T05:00:00.000Z' }
        : o,
    );
    const orderedAfterBurst = orderSessionOptions(updatedOptions, savedOrder);
    assert.deepEqual(
      orderedAfterBurst.map((o) => o.peer),
      ordered.map((o) => o.peer),
    );
  });

  it('reorders session lists up and down and handles out-of-range or no-op moves safely', () => {
    const base = ['alpha', 'beta', 'gamma', 'delta'];

    assert.deepEqual(reorderSessionList(base, 0, 2), ['beta', 'gamma', 'alpha', 'delta']);
    assert.deepEqual(reorderSessionList(base, 3, 1), ['alpha', 'delta', 'beta', 'gamma']);
    assert.deepEqual(reorderSessionList(base, 1, 1), ['alpha', 'beta', 'gamma', 'delta']);
    assert.deepEqual(reorderSessionList(base, -1, 2), ['alpha', 'beta', 'gamma', 'delta']);
    assert.deepEqual(reorderSessionList(base, 0, 99), ['alpha', 'beta', 'gamma', 'delta']);
    assert.deepEqual(reorderSessionList(base, 1.5, 2), ['alpha', 'beta', 'gamma', 'delta']);
    // Original array must not be mutated
    assert.deepEqual(base, ['alpha', 'beta', 'gamma', 'delta']);
  });

  it('builds rich lastPreview snippets for agent messages, user replies, and attachment-only turns', () => {
    const sessions = [
      makeSession({ peer: 's-agent', title: 'Agent Turn' }),
      makeSession({ peer: 's-user', title: 'User Turn' }),
      makeSession({ peer: 's-img', title: 'Image Turn' }),
      makeSession({ peer: 's-empty', title: 'Empty Listening' }),
    ];
    const messages = [
      makeMessage({
        id: 'm-1',
        agent_peer: 's-agent',
        spoken_text: '  Deployment   succeeded   on staging.  ',
        created_at: '2026-12-20T00:10:00.000Z',
      }),
      makeMessage({
        id: 'm-2',
        agent_peer: 's-user',
        status: 'replied',
        spoken_text: 'Run tests?',
        reply_text: 'Yes, run integration tests.',
        created_at: '2026-12-20T00:10:00.000Z',
        replied_at: '2026-12-20T00:11:00.000Z',
      }),
    ];
    const dispatches = [
      {
        id: 'd-img',
        peer: 's-img',
        source: 'voxloop',
        text: '',
        delivered: true,
        created_at: '2026-12-20T00:12:00.000Z',
        attachments: [
          {
            id: 'att-1',
            url: '/api/v1/voice/attachments/att-1',
            mime: 'image/png',
            bytes: 4096,
            filename: 'screen.png',
          },
        ],
      },
    ];

    const opts = buildSessionHistoryOptions(sessions, messages, dispatches);
    const byPeer = new Map(opts.map((o) => [o.peer, o]));

    assert.equal(byPeer.get('s-agent')?.lastPreview, 'Deployment succeeded on staging.');
    assert.equal(byPeer.get('s-user')?.lastPreview, 'You: Yes, run integration tests.');
    assert.equal(byPeer.get('s-img')?.lastPreview, 'You: 1 image');
    assert.equal(byPeer.get('s-empty')?.lastPreview, null);
  });

  it('syncs sessionOrder from GET /dispatch/config, updates optimistically + PUTs on setSessionOrder, and applies session_order_updated SSE live without losing viewMode or activeThreadPeer', async () => {
    const requests = [];
    globalThis.fetch = async (url, init = {}) => {
      const urlStr = String(url);
      const method = (init.method ?? 'GET').toUpperCase();
      const body = init.body ? JSON.parse(String(init.body)) : undefined;
      requests.push({ url: urlStr, method, body });

      if (urlStr.endsWith('/api/v1/voice/sessions') && method === 'GET') {
        return jsonResponse([
          makeSession({ peer: 'alpha-agent', title: 'Alpha' }),
          makeSession({ peer: 'beta-agent', title: 'Beta' }),
          makeSession({ peer: 'gamma-agent', title: 'Gamma' }),
        ]);
      }

      if (urlStr.endsWith('/api/v1/voice/dispatch/config') && method === 'GET') {
        return jsonResponse({
          default_target: null,
          friendly_names_enabled: false,
          session_nicknames: {},
          session_order: ['beta-agent', 'alpha-agent'],
        });
      }

      if (urlStr.endsWith('/api/v1/voice/dispatch/config') && method === 'PUT') {
        return jsonResponse({
          default_target: null,
          friendly_names_enabled: false,
          session_nicknames: {},
          session_order: body.session_order,
        });
      }

      return jsonResponse({}, 404);
    };

    const store = new VoxLoopStore();
    assert.equal(store.viewMode, 'inbox');
    assert.deepEqual(store.sessionOrder, []);

    // Refresh loads session_order from GET /dispatch/config
    await store.refreshSessions();
    assert.deepEqual(store.sessionOrder, ['beta-agent', 'alpha-agent']);
    assert.deepEqual(
      JSON.parse(globalThis.localStorage.getItem('voxloop.sessionOrder')),
      ['beta-agent', 'alpha-agent'],
    );

    // Switch to Chat view -> persists viewMode & auto-selects first session in fixed order (beta-agent)
    store.openChatView();
    assert.equal(store.viewMode, 'chat');
    assert.equal(globalThis.localStorage.getItem('voxloop.viewMode'), 'chat');
    assert.equal(store.activeThreadPeer, 'beta-agent');
    assert.equal(store.pinnedDispatchTarget?.peer, 'beta-agent');

    // Optimistic reorder via setSessionOrder updates state & localStorage immediately and calls PUT
    const putPromise = store.setSessionOrder(['gamma-agent', 'beta-agent', 'alpha-agent', 'gamma-agent']);
    assert.deepEqual(store.sessionOrder, ['gamma-agent', 'beta-agent', 'alpha-agent']);
    assert.deepEqual(
      JSON.parse(globalThis.localStorage.getItem('voxloop.sessionOrder')),
      ['gamma-agent', 'beta-agent', 'alpha-agent'],
    );
    await putPromise;

    const putReq = requests.find(
      (r) => r.method === 'PUT' && r.url.endsWith('/api/v1/voice/dispatch/config'),
    );
    assert.ok(putReq, 'expected PUT /api/v1/voice/dispatch/config request');
    assert.deepEqual(putReq.body, {
      session_order: ['gamma-agent', 'beta-agent', 'alpha-agent'],
    });

    // Live SSE event from another device updates sessionOrder without disturbing viewMode or activeThreadPeer
    store.applyStreamEvent({
      type: 'session_order_updated',
      session_order: ['alpha-agent', 'gamma-agent', 'beta-agent'],
    });
    assert.deepEqual(store.sessionOrder, ['alpha-agent', 'gamma-agent', 'beta-agent']);
    assert.equal(store.viewMode, 'chat');
    assert.equal(store.activeThreadPeer, 'beta-agent');
    assert.deepEqual(
      JSON.parse(globalThis.localStorage.getItem('voxloop.sessionOrder')),
      ['alpha-agent', 'gamma-agent', 'beta-agent'],
    );

    // Incoming notification from another session must NOT steal activeThreadPeer
    store.applyStreamEvent({
      type: 'message_created',
      unread_count: 1,
      message: makeMessage({
        id: 'm-other',
        agent_peer: 'alpha-agent',
        mode: 'notify',
        status: 'waiting',
        spoken_text: 'Background update from alpha',
      }),
    });
    assert.equal(store.activeThreadPeer, 'beta-agent');
    assert.equal(store.pinnedDispatchTarget?.peer, 'beta-agent');

    // Switching back to Inbox closes activeThreadPeer cleanly
    store.setViewMode('inbox');
    assert.equal(store.viewMode, 'inbox');
    assert.equal(globalThis.localStorage.getItem('voxloop.viewMode'), 'inbox');
    assert.equal(store.activeThreadPeer, null);
    assert.equal(store.pinnedDispatchTarget, null);
  });

  it('keeps local optimistic sessionOrder intact if PUT /dispatch/config fails while offline', async () => {
    globalThis.fetch = async () => {
      throw new Error('Network offline');
    };

    const store = new VoxLoopStore();
    await store.setSessionOrder(['beta-agent', 'alpha-agent']);

    assert.deepEqual(store.sessionOrder, ['beta-agent', 'alpha-agent']);
    assert.deepEqual(
      JSON.parse(globalThis.localStorage.getItem('voxloop.sessionOrder')),
      ['beta-agent', 'alpha-agent'],
    );
    assert.equal(store.toast?.tone, 'error');
  });

  it('restores persisted viewMode and sessionOrder from localStorage on startup', () => {
    globalThis.localStorage.setItem('voxloop.viewMode', 'chat');
    globalThis.localStorage.setItem(
      'voxloop.sessionOrder',
      JSON.stringify(['gamma-agent', 'alpha-agent']),
    );

    const store = new VoxLoopStore();
    assert.equal(store.viewMode, 'chat');
    assert.deepEqual(store.sessionOrder, ['gamma-agent', 'alpha-agent']);
  });

  it('computes live targetIndex with hysteresis deadzone, preventing boundary chatter while reaching both ends', () => {
    const rects = [
      { top: 0, height: 60, bottom: 60 },
      { top: 60, height: 60, bottom: 120 },
      { top: 120, height: 60, bottom: 180 },
      { top: 180, height: 60, bottom: 240 },
    ];

    // Dragging row 0 downward: boundary 0|1 is at y=60, 15% deadzone is ±9px -> switches at > 69
    assert.equal(computeTargetIndexWithHysteresis(rects, 0, 0, 60), 0);
    assert.equal(computeTargetIndexWithHysteresis(rects, 0, 0, 68), 0);
    assert.equal(computeTargetIndexWithHysteresis(rects, 0, 0, 70), 1);

    // Once at slot 1, jittering around boundary y=60 (e.g. 64 or 55) must NOT chatter back to 0
    assert.equal(computeTargetIndexWithHysteresis(rects, 0, 1, 64), 1);
    assert.equal(computeTargetIndexWithHysteresis(rects, 0, 1, 55), 1);
    assert.equal(computeTargetIndexWithHysteresis(rects, 0, 1, 52), 1);
    // Crossing below boundary - deadzone (51) returns cleanly to 0
    assert.equal(computeTargetIndexWithHysteresis(rects, 0, 1, 50), 0);

    // Fast swipe across multiple slots in a single frame jumps directly to slot 3
    const maxDelta = clampDragDeltaY(500, rects, 0);
    assert.equal(maxDelta, 180);
    const maxCenter = rects[0].top + rects[0].height / 2 + maxDelta; // 210
    assert.equal(computeTargetIndexWithHysteresis(rects, 0, 0, maxCenter), 3);

    // Dragging bottom row (3) to clamped top edge reliably reaches slot 0
    const minDelta = clampDragDeltaY(-500, rects, 3);
    assert.equal(minDelta, -180);
    const minCenter = rects[3].top + rects[3].height / 2 + minDelta; // 30
    assert.equal(computeTargetIndexWithHysteresis(rects, 3, 3, minCenter), 0);
  });

  it('computes exact sibling shifts and landing settle delta with zero-jump geometry for variable-height rows', () => {
    const rects = [
      { top: 0, height: 50, bottom: 50 },
      { top: 50, height: 80, bottom: 130 },
      { top: 130, height: 60, bottom: 190 },
    ];

    // Dragging row 0 (50px) to slot 2:
    // Siblings 1 and 2 shift up by -50px; row 0 settles by +140px (80 + 60)
    assert.equal(computeSiblingShiftY(0, 0, 2, 50), 0);
    assert.equal(computeSiblingShiftY(1, 0, 2, 50), -50);
    assert.equal(computeSiblingShiftY(2, 0, 2, 50), -50);
    assert.equal(computeLandingDeltaY(rects, 0, 2), 140);

    // Dragging row 2 (60px) to slot 0:
    // Siblings 0 and 1 shift down by +60px; row 2 settles by -130px -(50 + 80)
    assert.equal(computeSiblingShiftY(0, 2, 0, 60), 60);
    assert.equal(computeSiblingShiftY(1, 2, 0, 60), 60);
    assert.equal(computeSiblingShiftY(2, 2, 0, 60), 0);
    assert.equal(computeLandingDeltaY(rects, 2, 0), -130);

    // Same slot yields 0 shift and 0 landing delta
    assert.equal(computeLandingDeltaY(rects, 1, 1), 0);
    assert.equal(computeSiblingShiftY(0, 1, 1, 80), 0);
  });

  it('computes smooth velocity-proportional edge auto-scroll speeds near top and bottom edges', () => {
    // List viewport from y=100 to y=500 (height 400, edge zone 56px -> [100..156] and [444..500])
    assert.equal(computeEdgeScrollVelocity(300, 100, 500), 0);
    assert.equal(computeEdgeScrollVelocity(156, 100, 500), 0);
    assert.equal(computeEdgeScrollVelocity(444, 100, 500), 0);

    const topGentle = computeEdgeScrollVelocity(130, 100, 500);
    const topFast = computeEdgeScrollVelocity(102, 100, 500);
    assert.ok(topGentle < 0, 'expected upward scroll near top edge');
    assert.ok(topFast < topGentle, 'expected faster upward scroll closer to top edge');

    const bottomGentle = computeEdgeScrollVelocity(470, 100, 500);
    const bottomFast = computeEdgeScrollVelocity(498, 100, 500);
    assert.ok(bottomGentle > 0, 'expected downward scroll near bottom edge');
    assert.ok(bottomFast > bottomGentle, 'expected faster downward scroll closer to bottom edge');

    // Short list preserves a calm middle zone
    assert.equal(computeEdgeScrollVelocity(145, 100, 190), 0);
  });

  it('sorts by latest activity timestamp across messages, dispatches, and session.last_interaction_at in Recent mode regardless of saved custom order, and restores saved manual order in Custom mode', () => {
    const sessions = [
      makeSession({
        peer: 'custom-first-stale',
        title: 'Custom First',
        listening: true,
        last_seen_at: '2026-12-20T12:00:00.000Z',
        last_interaction_at: '2026-12-20T09:00:00.000Z',
      }),
      makeSession({
        peer: 'interaction-newest',
        title: 'Server History Newest',
        listening: true,
        last_seen_at: '2026-12-20T10:00:00.000Z',
        last_interaction_at: '2026-12-20T12:10:00.000Z',
      }),
      makeSession({
        peer: 'dispatch-recent',
        title: 'Dispatched Recently',
        listening: false,
        last_seen_at: '2026-12-20T11:00:00.000Z',
        last_interaction_at: '2026-12-20T11:00:00.000Z',
      }),
      makeSession({
        peer: 'replied-recent',
        title: 'Replied Recently',
        listening: true,
        last_seen_at: '2026-12-20T11:20:00.000Z',
      }),
      makeSession({
        peer: 'quiet-newer-seen',
        title: 'Zeta Quiet',
        listening: true,
        last_seen_at: '2026-12-20T12:05:00.000Z',
      }),
      makeSession({
        peer: 'quiet-older-seen',
        title: 'Alpha Quiet',
        listening: true,
        last_seen_at: '2026-12-20T11:50:00.000Z',
      }),
    ];

    const messages = [
      makeMessage({
        id: 'm-stale-waiting',
        agent_peer: 'custom-first-stale',
        status: 'waiting',
        created_at: '2026-12-20T09:05:00.000Z',
      }),
      makeMessage({
        id: 'm-replied',
        agent_peer: 'replied-recent',
        status: 'replied',
        created_at: '2026-12-20T11:00:00.000Z',
        replied_at: '2026-12-20T12:04:00.000Z',
      }),
    ];

    const dispatches = [
      {
        id: 'd-recent',
        peer: 'dispatch-recent',
        source: 'voxloop',
        text: 'Ship the hotfix now.',
        delivered: true,
        created_at: '2026-12-20T12:07:00.000Z',
      },
    ];

    const savedOrder = [
      'custom-first-stale',
      'quiet-older-seen',
      'replied-recent',
      'dispatch-recent',
      'interaction-newest',
      'quiet-newer-seen',
    ];

    const base = buildSessionHistoryOptions(sessions, messages, dispatches);

    // Recent mode ignores saved custom order and sorts strictly by newest activity timestamp descending,
    // then listening, waitingCount, last_seen_at, label
    const recentOrder = sortChatSessionOptions(base, 'recent', savedOrder);
    assert.deepEqual(
      recentOrder.map((o) => o.peer),
      [
        'interaction-newest', // 12:10 via session.last_interaction_at
        'dispatch-recent', // 12:07 via outgoing dispatch (even while idle)
        'replied-recent', // 12:04 via message replied_at
        'custom-first-stale', // 09:05 via waiting message (older than 12:04)
        'quiet-newer-seen', // no activity, listening, last_seen_at 12:05
        'quiet-older-seen', // no activity, listening, last_seen_at 11:50
      ],
    );

    // Custom mode restores the exact saved manual order
    const customOrder = sortChatSessionOptions(base, 'custom', savedOrder);
    assert.deepEqual(
      customOrder.map((o) => o.peer),
      savedOrder,
    );

    // Tie-breakers in sortSessionOptionsByRecent when timestamps match:
    // listening -> waitingCount -> lastSeenAt -> label
    const tied = sortSessionOptionsByRecent([
      makeOption({
        peer: 'idle-waiting',
        label: 'Idle Waiting',
        listening: false,
        waitingCount: 3,
        lastActivityAt: '2026-12-20T12:00:00.000Z',
        lastSeenAt: '2026-12-20T12:05:00.000Z',
      }),
      makeOption({
        peer: 'listen-b',
        label: 'Bravo',
        listening: true,
        waitingCount: 0,
        lastActivityAt: '2026-12-20T12:00:00.000Z',
        lastSeenAt: '2026-12-20T12:00:00.000Z',
      }),
      makeOption({
        peer: 'listen-a',
        label: 'Alpha',
        listening: true,
        waitingCount: 0,
        lastActivityAt: '2026-12-20T12:00:00.000Z',
        lastSeenAt: '2026-12-20T12:00:00.000Z',
      }),
      makeOption({
        peer: 'listen-waiting',
        label: 'Zulu Waiting',
        listening: true,
        waitingCount: 2,
        lastActivityAt: '2026-12-20T12:00:00.000Z',
        lastSeenAt: '2026-12-20T11:00:00.000Z',
      }),
    ]);
    assert.deepEqual(
      tied.map((o) => o.peer),
      ['listen-waiting', 'listen-a', 'listen-b', 'idle-waiting'],
    );
  });

  it('uses smart default for chatSessionSortMode and toggles Recent <-> Custom persistently without erasing sessionOrder', async () => {
    // 1. Brand-new install (no saved sort mode, no saved sessionOrder) defaults to 'recent'
    const freshStore = new VoxLoopStore();
    assert.equal(freshStore.chatSessionSortMode, 'recent');
    assert.equal(globalThis.localStorage.getItem(STORAGE_CHAT_SESSION_SORT_MODE), null);

    // 2. Existing user with saved non-empty sessionOrder and no saved sort mode defaults to 'custom'
    globalThis.localStorage.setItem(
      'voxloop.sessionOrder',
      JSON.stringify(['beta-agent', 'alpha-agent']),
    );
    const existingLayoutStore = new VoxLoopStore();
    assert.equal(existingLayoutStore.chatSessionSortMode, 'custom');
    assert.deepEqual(existingLayoutStore.sessionOrder, ['beta-agent', 'alpha-agent']);

    // 3. Toggling to 'recent' persists preference and NEVER erases sessionOrder
    existingLayoutStore.setChatSessionSortMode('recent');
    assert.equal(existingLayoutStore.chatSessionSortMode, 'recent');
    assert.equal(globalThis.localStorage.getItem(STORAGE_CHAT_SESSION_SORT_MODE), 'recent');
    assert.deepEqual(existingLayoutStore.sessionOrder, ['beta-agent', 'alpha-agent']);
    assert.deepEqual(
      JSON.parse(globalThis.localStorage.getItem('voxloop.sessionOrder')),
      ['beta-agent', 'alpha-agent'],
    );

    // 4. Reloading restores persisted 'recent' even though non-empty sessionOrder exists
    const reloadedRecentStore = new VoxLoopStore();
    assert.equal(reloadedRecentStore.chatSessionSortMode, 'recent');
    assert.deepEqual(reloadedRecentStore.sessionOrder, ['beta-agent', 'alpha-agent']);

    // 5. Server dispatch/config refresh does NOT override explicit 'recent' preference
    globalThis.fetch = async (url, init = {}) => {
      const urlStr = String(url);
      const method = (init.method ?? 'GET').toUpperCase();
      if (urlStr.endsWith('/api/v1/voice/sessions') && method === 'GET') {
        return jsonResponse([
          makeSession({
            peer: 'alpha-agent',
            title: 'Alpha',
            last_interaction_at: '2026-12-20T09:00:00.000Z',
          }),
          makeSession({
            peer: 'beta-agent',
            title: 'Beta',
            last_interaction_at: '2026-12-20T09:30:00.000Z',
          }),
          makeSession({
            peer: 'zulu-agent',
            title: 'Zulu',
            last_interaction_at: '2026-12-20T12:30:00.000Z',
          }),
        ]);
      }
      if (urlStr.endsWith('/api/v1/voice/dispatch/config') && method === 'GET') {
        return jsonResponse({
          default_target: null,
          friendly_names_enabled: false,
          session_nicknames: {},
          session_order: ['beta-agent', 'alpha-agent'],
        });
      }
      return jsonResponse({}, 404);
    };

    await reloadedRecentStore.refreshSessions();
    assert.equal(reloadedRecentStore.chatSessionSortMode, 'recent');
    assert.deepEqual(reloadedRecentStore.sessionOrder, ['beta-agent', 'alpha-agent']);

    // openChatView in Recent mode auto-selects the most recently active session (zulu-agent)
    reloadedRecentStore.openChatView();
    assert.equal(reloadedRecentStore.activeThreadPeer, 'zulu-agent');

    // 6. Toggling back to 'custom' persists and restores exact saved manual order
    reloadedRecentStore.setChatSessionSortMode('custom');
    assert.equal(reloadedRecentStore.chatSessionSortMode, 'custom');
    assert.equal(globalThis.localStorage.getItem(STORAGE_CHAT_SESSION_SORT_MODE), 'custom');
    assert.deepEqual(reloadedRecentStore.sessionOrder, ['beta-agent', 'alpha-agent']);

    reloadedRecentStore.selectChatSession(null);
    reloadedRecentStore.openChatView();
    assert.equal(reloadedRecentStore.activeThreadPeer, 'beta-agent');
  });
});
