import assert from 'node:assert/strict';
import { after, afterEach, before, beforeEach, describe, it } from 'node:test';
import { createServer } from 'vite';

// Minimal browser globals so store.svelte.ts, vad.svelte.ts, and androidBridge.ts run in Node.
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

class FakeScriptProcessorNode {
  constructor() {
    this.onaudioprocess = null;
    FakeAudioContext.lastProcessor = this;
  }
  connect() {}
  disconnect() {}
}

class FakeAudioContext {
  constructor(opts = {}) {
    this.sampleRate = opts.sampleRate || 16000;
    this.state = 'running';
    FakeAudioContext.lastInstance = this;
  }
  resume() {
    return Promise.resolve();
  }
  close() {
    return Promise.resolve();
  }
  createMediaStreamSource() {
    return { connect() {}, disconnect() {} };
  }
  createScriptProcessor() {
    return new FakeScriptProcessorNode();
  }
  createGain() {
    return { gain: { value: 0 }, connect() {}, disconnect() {} };
  }
  get destination() {
    return {};
  }
}
FakeAudioContext.lastInstance = null;
FakeAudioContext.lastProcessor = null;
globalThis.AudioContext = FakeAudioContext;

function makeFakeStream() {
  const track = {
    stop() {},
    addEventListener() {},
  };
  return {
    getTracks: () => [track],
    getAudioTracks: () => [track],
  };
}

Object.defineProperty(globalThis, 'navigator', {
  configurable: true,
  value: {
    onLine: true,
    userAgent: 'Linux x86_64',
    mediaDevices: {
      getUserMedia: async () => makeFakeStream(),
    },
  },
});

let viteServer;
let VoxLoopStore;
let selectRecentQuickPickSessions;
let ContinuousVadEngine;
let parseAndroidNativeStateDetail;
let setAndroidNativePinnedTarget;
let clearAndroidNativePinnedTarget;

let fetchLog = [];
let mockHandlers = {};
let activeCleanups = [];

function trackCleanup(fn) {
  activeCleanups.push(fn);
}

function installMockFetch() {
  fetchLog = [];
  globalThis.fetch = async (url, init = {}) => {
    const urlStr = String(url);
    const method = (init.method || 'GET').toUpperCase();
    let parsedBody = null;
    if (typeof init.body === 'string') {
      try {
        parsedBody = JSON.parse(init.body);
      } catch {
        parsedBody = init.body;
      }
    }
    fetchLog.push({ method, url: urlStr, body: parsedBody, signal: init.signal });

    const jsonResp = (data, status = 200) =>
      new Response(JSON.stringify(data), {
        status,
        headers: { 'content-type': 'application/json' },
      });

    if (urlStr.includes('/transcribe')) {
      const payload =
        typeof mockHandlers.transcribe === 'function'
          ? await mockHandlers.transcribe({ url: urlStr, init })
          : { text: 'Scotty, check the server logs', inference_ms: 30, duration_ms: 1600 };
      return jsonResp(payload);
    }

    if (urlStr.includes('/dispatch/match')) {
      const payload =
        typeof mockHandlers.matchDispatch === 'function'
          ? await mockHandlers.matchDispatch(parsedBody, init)
          : {
              matched: null,
              candidates: [],
              cleaned_body: parsedBody?.transcript ?? '',
              explicit_address: false,
            };
      return jsonResp(payload);
    }

    if (urlStr.includes('/dispatch/config')) {
      return jsonResp({ default_target: null, friendly_names_enabled: false, session_nicknames: {} });
    }

    if (urlStr.endsWith('/sessions')) {
      const sessions =
        typeof mockHandlers.sessions === 'function' ? await mockHandlers.sessions() : [];
      return jsonResp(sessions);
    }

    const replyMatch = urlStr.match(/\/messages\/([^/]+)\/reply$/);
    if (replyMatch) {
      const msgId = decodeURIComponent(replyMatch[1]);
      if (typeof mockHandlers.reply === 'function') {
        return jsonResp(await mockHandlers.reply(msgId, parsedBody));
      }
      return jsonResp({
        message: {
          id: msgId,
          mode: 'ask',
          status: 'replied',
          agent_peer: 'session-a',
          harness: 'claude',
          host: 'dev-box',
          project: 'proj-a',
          spoken_text: 'Deploy?',
          lang: 'en',
          voice_id: 'us_warm_female',
          choices: [],
          reply_text: parsedBody?.text ?? '',
          reply_via: parsedBody?.via ?? 'voice',
          created_at: '2026-12-20T12:00:00.000Z',
          replied_at: new Date().toISOString(),
        },
      });
    }

    if (urlStr.endsWith('/dispatch/send')) {
      const payload =
        typeof mockHandlers.dispatch === 'function'
          ? await mockHandlers.dispatch(parsedBody)
          : {
              id: `disp-${fetchLog.length}`,
              peer: parsedBody?.peer ?? '',
              source: parsedBody?.source ?? 'voxloop',
              recipient_listening: true,
            };
      return jsonResp(payload);
    }

    return jsonResp({});
  };
}

function makeSession(peer, overrides = {}) {
  return {
    id: `voxloop:${peer}`,
    peer,
    harness: 'claude',
    host: 'dev-box',
    project: peer,
    title: peer,
    source: 'voxloop',
    listening: true,
    last_seen_at: '2026-12-20T12:00:00.000Z',
    ...overrides,
  };
}

function makeMessage(overrides = {}) {
  return {
    id: 'msg-a',
    mode: 'ask',
    status: 'waiting',
    agent_peer: 'session-a',
    harness: 'claude',
    host: 'dev-box',
    project: 'proj-a',
    session_title: 'Session A',
    spoken_text: 'Ready to deploy?',
    lang: 'en',
    voice_id: 'us_warm_female',
    choices: [],
    created_at: '2026-12-20T12:00:00.000Z',
    ...overrides,
  };
}

function makeDispatch(overrides = {}) {
  return {
    id: 'disp-1',
    peer: 'session-a',
    source: 'voxloop',
    text: 'Check status',
    delivered: true,
    created_at: '2026-12-20T12:05:00.000Z',
    ...overrides,
  };
}

function makeSpeechFrame(len = 1024, sampleRate = 16000, amp = 0.25) {
  const frame = new Float32Array(len);
  for (let i = 0; i < len; i += 1) {
    frame[i] =
      amp * Math.sin((2 * Math.PI * 260 * i) / sampleRate) +
      amp * 0.4 * Math.sin((2 * Math.PI * 520 * i) / sampleRate);
  }
  return frame;
}

function makeSilenceFrame(len = 1024) {
  return new Float32Array(len);
}

async function waitUntil(predicate, timeoutMs = 1500) {
  const start = Date.now();
  while (!predicate()) {
    if (Date.now() - start > timeoutMs) {
      throw new Error('Timed out waiting for condition');
    }
    await new Promise((r) => setTimeout(r, 10));
  }
}

before(async () => {
  viteServer = await createServer({
    root: new URL('..', import.meta.url).pathname,
    server: { middlewareMode: true, hmr: false },
    appType: 'custom',
    logLevel: 'silent',
  });
  const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
  const vadMod = await viteServer.ssrLoadModule('/src/lib/vad.svelte.ts');
  const androidMod = await viteServer.ssrLoadModule('/src/lib/androidBridge.ts');
  VoxLoopStore = storeMod.VoxLoopStore;
  selectRecentQuickPickSessions = storeMod.selectRecentQuickPickSessions;
  ContinuousVadEngine = vadMod.ContinuousVadEngine;
  parseAndroidNativeStateDetail = androidMod.parseAndroidNativeStateDetail;
  setAndroidNativePinnedTarget = androidMod.setAndroidNativePinnedTarget;
  clearAndroidNativePinnedTarget = androidMod.clearAndroidNativePinnedTarget;
});

after(async () => {
  await viteServer?.close();
});

beforeEach(() => {
  memoryStorage.clear();
  mockHandlers = {};
  delete globalThis.window.VoxLoopAndroid;
  installMockFetch();
});

afterEach(() => {
  delete globalThis.window.VoxLoopAndroid;
  while (activeCleanups.length > 0) {
    const fn = activeCleanups.pop();
    try {
      fn();
    } catch {
      // ignore
    }
  }
});

describe('selectRecentQuickPickSessions', () => {
  it('returns up to 3 deduplicated recent sessions ordered by interaction, listening, then last_seen_at', () => {
    const sessions = [
      makeSession('old-offline', { listening: false, last_seen_at: '2026-12-20T09:00:00.000Z' }),
      makeSession('seen-newest', { listening: true, last_seen_at: '2026-12-20T12:30:00.000Z' }),
      makeSession('seen-older', { listening: true, last_seen_at: '2026-12-20T12:10:00.000Z' }),
      // Duplicate peer: offline copy should be deduplicated in favor of listening copy
      makeSession('recent-msg', {
        id: 'agent-bus:recent-msg',
        source: 'agent-bus',
        listening: false,
        last_seen_at: '2026-12-20T11:00:00.000Z',
      }),
      makeSession('recent-msg', {
        id: 'voxloop:recent-msg',
        source: 'voxloop',
        listening: true,
        last_seen_at: '2026-12-20T10:00:00.000Z',
      }),
      makeSession('recent-dispatch', {
        listening: false,
        last_seen_at: '2026-12-20T08:00:00.000Z',
      }),
    ];

    const messages = [
      makeMessage({
        id: 'm1',
        agent_peer: 'recent-msg',
        created_at: '2026-12-20T12:40:00.000Z',
      }),
    ];
    const dispatches = [
      makeDispatch({
        id: 'd1',
        peer: 'recent-dispatch',
        created_at: '2026-12-20T12:50:00.000Z',
      }),
    ];

    const picked = selectRecentQuickPickSessions(
      sessions,
      messages,
      dispatches,
      null,
      { 'recent-dispatch': 'Scotty' },
      3,
    );

    assert.equal(picked.length, 3);
    assert.deepEqual(
      picked.map((s) => s.peer),
      ['recent-dispatch', 'recent-msg', 'seen-newest'],
    );
    assert.equal(picked[0].nickname, 'Scotty');
    assert.equal(picked[1].listening, true);
  });

  it('guarantees activePeer is included even when outside the top 3 recent sessions', () => {
    const sessions = [
      makeSession('alpha', { last_seen_at: '2026-12-20T12:50:00.000Z' }),
      makeSession('beta', { last_seen_at: '2026-12-20T12:40:00.000Z' }),
      makeSession('gamma', { last_seen_at: '2026-12-20T12:30:00.000Z' }),
      makeSession('delta', { listening: false, last_seen_at: '2026-12-20T08:00:00.000Z' }),
    ];

    const picked = selectRecentQuickPickSessions(sessions, [], [], 'delta', {}, 3);
    assert.equal(picked.length, 3);
    assert.equal(new Set(picked.map((s) => s.peer)).size, 3);
    assert.ok(picked.some((s) => s.peer === 'delta'));
    assert.equal(picked[0].peer, 'delta');
  });

  it('seeds interaction order from server last_interaction_at when messages/dispatches omit older history and merges with newer live events', () => {
    const sessions = [
      makeSession('never-chatted', {
        listening: true,
        last_seen_at: '2026-12-20T12:55:00.000Z',
        last_interaction_at: null,
      }),
      makeSession('invalid-ts', {
        listening: true,
        last_seen_at: '2026-12-20T12:50:00.000Z',
        last_interaction_at: 'not-a-timestamp',
      }),
      makeSession('server-history-newest', {
        listening: false,
        last_seen_at: '2026-12-20T09:00:00.000Z',
        last_interaction_at: '2026-12-20T11:30:00.000Z',
      }),
      makeSession('server-history-older', {
        listening: true,
        last_seen_at: '2026-12-20T10:00:00.000Z',
        last_interaction_at: '2026-12-20T11:00:00.000Z',
      }),
      makeSession('live-sse-bumped', {
        listening: true,
        last_seen_at: '2026-12-20T10:05:00.000Z',
        last_interaction_at: '2026-12-20T10:30:00.000Z',
      }),
    ];

    // Live SSE snapshot has a brand-new message for live-sse-bumped and an older message for server-history-newest
    const messages = [
      makeMessage({
        id: 'm-live',
        agent_peer: 'live-sse-bumped',
        created_at: '2026-12-20T12:40:00.000Z',
      }),
      makeMessage({
        id: 'm-stale',
        agent_peer: 'server-history-newest',
        created_at: '2026-12-20T10:00:00.000Z',
      }),
    ];

    const picked = selectRecentQuickPickSessions(sessions, messages, [], null, {}, 3);
    assert.deepEqual(
      picked.map((s) => s.peer),
      ['live-sse-bumped', 'server-history-newest', 'server-history-older'],
    );
  });

  it('preserves the newest last_interaction_at when deduplicating duplicate peer entries', () => {
    const sessions = [
      makeSession('quiet-listener', {
        listening: true,
        last_seen_at: '2026-12-20T12:55:00.000Z',
      }),
      makeSession('mid-history', {
        listening: true,
        last_seen_at: '2026-12-20T12:00:00.000Z',
        last_interaction_at: '2026-12-20T11:30:00.000Z',
      }),
      // Duplicate peer: offline copy carries newer last_interaction_at than the listening copy
      makeSession('dup-peer', {
        id: 'agent-bus:dup-peer',
        source: 'agent-bus',
        listening: false,
        last_seen_at: '2026-12-20T11:00:00.000Z',
        last_interaction_at: '2026-12-20T12:20:00.000Z',
      }),
      makeSession('dup-peer', {
        id: 'voxloop:dup-peer',
        source: 'voxloop',
        listening: true,
        last_seen_at: '2026-12-20T12:10:00.000Z',
        last_interaction_at: '2026-12-20T10:00:00.000Z',
      }),
    ];

    const picked = selectRecentQuickPickSessions(sessions, [], [], null, {}, 3);
    assert.deepEqual(
      picked.map((s) => s.peer),
      ['dup-peer', 'mid-history', 'quiet-listener'],
    );
    assert.equal(picked[0].listening, true);
    assert.equal(picked[0].last_interaction_at, '2026-12-20T12:20:00.000Z');
  });
});

describe('ContinuousVadEngine early speech probe', () => {
  it('emits onEarlySpeechSample once at >=1600ms without truncating the final utterance and resets on next utterance', async () => {
    const earlyBlobs = [];
    const finalBlobs = [];
    const vad = new ContinuousVadEngine({
      getSilenceMs: () => 2000,
      getSensitivity: () => 'medium',
      isAgentSpeaking: () => false,
      onEarlySpeechSample: (blob) => earlyBlobs.push(blob),
      onUtterance: (blob) => finalBlobs.push(blob),
    });
    trackCleanup(() => vad.destroy());

    await vad.start();
    const proc = FakeAudioContext.lastProcessor;
    assert.ok(proc?.onaudioprocess);

    const feed = (frame) => {
      proc.onaudioprocess({
        inputBuffer: {
          getChannelData: () => frame,
        },
      });
    };

    const speech = makeSpeechFrame(1024, 16000, 0.25); // 64ms per frame
    const silence = makeSilenceFrame(1024);

    // 32 frames * 64ms = 2048ms (> 1600ms early probe threshold)
    for (let i = 0; i < 32; i += 1) {
      feed(speech);
    }
    assert.equal(vad.phase, 'speaking');
    assert.equal(earlyBlobs.length, 1);
    assert.equal(finalBlobs.length, 0);

    // Continue speaking another 640ms: early probe must NOT fire twice
    for (let i = 0; i < 10; i += 1) {
      feed(speech);
    }
    assert.equal(earlyBlobs.length, 1);

    // Feed 2100ms of silence (34 frames) to finalize utterance
    for (let i = 0; i < 34; i += 1) {
      feed(silence);
    }
    assert.equal(finalBlobs.length, 1);
    assert.ok(finalBlobs[0].size > earlyBlobs[0].size);

    // Second utterance must emit a fresh early probe
    for (let i = 0; i < 32; i += 1) {
      feed(speech);
    }
    assert.equal(earlyBlobs.length, 2);
  });
});

describe('Live early target detection & manual quick-pick override', () => {
  it('updates liveTargetPeer/Label from early probe without sending, and ignores stale probes after cancel', async () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    const scotty = makeSession('scotty-peer', { nickname: 'Scotty', title: 'Scotty Ops' });
    const alpha = makeSession('alpha-peer', { nickname: 'Alpha' });
    store.sessions = [alpha, scotty];
    store.defaultDispatchTarget = 'alpha-peer';

    store.beginHandsFreeSpeech();
    assert.equal(store.liveTargetPeer, 'alpha-peer');
    assert.equal(store.liveTargetLabel, 'Alpha');
    assert.equal(store.liveTargetSource, 'baseline');

    mockHandlers.transcribe = ({ url }) => {
      assert.ok(!url.includes('verify_speaker=true'), 'early probe must not enable speaker verification');
      return { text: 'Scotty, check deploy', inference_ms: 25, duration_ms: 1600 };
    };
    mockHandlers.matchDispatch = () => ({
      matched: { session: scotty, score: 120, reason: 'nickname match' },
      candidates: [],
      cleaned_body: 'check deploy',
      explicit_address: true,
    });

    await store.handleHandsFreeEarlySample(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));

    assert.equal(store.liveTargetPeer, 'scotty-peer');
    assert.equal(store.liveTargetLabel, 'Scotty');
    assert.equal(store.liveTargetSource, 'probe');
    assert.equal(store.handsFreePhase, 'idle');
    assert.equal(
      fetchLog.filter((r) => r.url.includes('/dispatch/send') || r.url.includes('/reply')).length,
      0,
    );

    // Start a second utterance where the probe resolves AFTER the utterance is cancelled
    let releaseStaleProbe;
    mockHandlers.transcribe = () =>
      new Promise((resolve) => {
        releaseStaleProbe = () =>
          resolve({ text: 'Scotty, nevermind', inference_ms: 25, duration_ms: 1600 });
      });

    store.beginHandsFreeSpeech();
    const probePromise = store.handleHandsFreeEarlySample(
      new Blob([new Uint8Array(64)], { type: 'audio/wav' }),
    );
    await waitUntil(() => typeof releaseStaleProbe === 'function');

    store.cancelHandsFreeSpeech();
    assert.equal(store.liveTargetPeer, null);
    assert.equal(store.liveTargetLabel, null);
    assert.equal(store.liveTargetSource, null);

    releaseStaleProbe();
    await probePromise;

    assert.equal(store.liveTargetPeer, null);
    assert.equal(store.liveTargetLabel, null);
    assert.equal(store.liveTargetSource, null);
  });

  it('overrides automatic routing 100% when user taps a quick-pick chip and clears state after sending', async () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    const askSession = makeSession('session-ask', { nickname: 'AskBot' });
    const tappedSession = makeSession('session-tapped', { nickname: 'Growth' });
    const mentionedSession = makeSession('session-mentioned', { nickname: 'Scotty' });
    store.sessions = [askSession, tappedSession, mentionedSession];
    store.messages = [
      makeMessage({
        id: 'ask-1',
        mode: 'ask',
        status: 'waiting',
        agent_peer: 'session-ask',
        sender_nickname: 'AskBot',
      }),
    ];

    store.beginHandsFreeSpeech();
    assert.equal(store.liveTargetPeer, 'session-ask');
    assert.equal(store.liveTargetSource, 'baseline');

    // User taps Growth chip while speaking
    store.setLiveTargetOverride(tappedSession);
    assert.equal(store.liveTargetPeer, 'session-tapped');
    assert.equal(store.liveTargetLabel, 'Growth');
    assert.equal(store.liveTargetSource, 'manual');
    assert.equal(store.liveTargetOverrideSession?.peer, 'session-tapped');

    // Even if transcript explicitly addresses another agent and an ask card is waiting,
    // manual override MUST dispatch directly to the tapped session without matching.
    mockHandlers.transcribe = () => ({
      text: 'Scotty, ship the dashboard update',
      inference_ms: 40,
      duration_ms: 2200,
    });
    mockHandlers.matchDispatch = () => {
      throw new Error('matchDispatchTarget should not be called when manual override is set');
    };

    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(128)], { type: 'audio/wav' }));
    await waitUntil(() => store.lastHandsFreeSent?.seq === 1);

    const dispatchCalls = fetchLog.filter((r) => r.url.endsWith('/dispatch/send'));
    const replyCalls = fetchLog.filter((r) => r.url.includes('/reply'));
    assert.equal(dispatchCalls.length, 1);
    assert.equal(replyCalls.length, 0);
    assert.equal(dispatchCalls[0].body.peer, 'session-tapped');
    assert.equal(dispatchCalls[0].body.text, 'Scotty, ship the dashboard update');

    // Live target state cleared cleanly after utterance finishes
    await waitUntil(() => store.handsFreePhase === 'idle' && store.liveTargetPeer === null);
    assert.equal(store.liveTargetPeer, null);
    assert.equal(store.liveTargetLabel, null);
    assert.equal(store.liveTargetSource, null);
    assert.equal(store.liveTargetOverrideSession, null);
  });

  it('replies to waiting ask card when manually tapped session matches the waiting ask peer', async () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    const askSession = makeSession('session-ask', { nickname: 'AskBot' });
    store.sessions = [askSession];
    store.messages = [
      makeMessage({
        id: 'ask-99',
        mode: 'ask',
        status: 'waiting',
        agent_peer: 'session-ask',
        sender_nickname: 'AskBot',
      }),
    ];

    store.beginHandsFreeSpeech();
    store.setLiveTargetOverride(askSession);

    mockHandlers.transcribe = () => ({
      text: 'Yes, proceed now',
      inference_ms: 30,
      duration_ms: 1400,
    });

    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(128)], { type: 'audio/wav' }));
    await waitUntil(() => store.lastHandsFreeSent?.seq === 1);

    const replyCalls = fetchLog.filter((r) => r.url.endsWith('/messages/ask-99/reply'));
    assert.equal(replyCalls.length, 1);
    assert.equal(replyCalls[0].body.text, 'Yes, proceed now');
  });

  it('skips early probe requests when liveTargetPreview setting is false and syncs Android bridge', async () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    assert.equal(store.settings.liveTargetPreview, true);
    store.updateSettings({ liveTargetPreview: false });
    assert.equal(store.settings.liveTargetPreview, false);

    store.beginHandsFreeSpeech();
    await store.handleHandsFreeEarlySample(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    assert.equal(fetchLog.length, 0);

    // Persists across reload
    const reloaded = new VoxLoopStore();
    trackCleanup(() => reloaded.destroy());
    assert.equal(reloaded.settings.liveTargetPreview, false);

    // Android bridge parsing & sync
    const parsedState = parseAndroidNativeStateDetail({
      isAlwaysListening: true,
      vadPhase: 'SPEAKING',
      transcribing: false,
      manualRecording: false,
      isTtsPlaying: false,
      playingMessageId: null,
      liveTargetPeer: 'scotty',
      liveTargetLabel: 'Scotty',
      liveTargetLocked: true,
    });
    assert.equal(parsedState?.liveTargetPeer, 'scotty');
    assert.equal(parsedState?.liveTargetLabel, 'Scotty');
    assert.equal(parsedState?.liveTargetLocked, true);

    const bridgeCalls = [];
    globalThis.window.VoxLoopAndroid = {
      isLiveTargetPreviewEnabled: () => true,
      setLiveTargetPreviewEnabled: (val) => bridgeCalls.push(['setPreview', val]),
      selectLiveTargetOverride: (peer) => {
        bridgeCalls.push(['selectOverride', peer]);
        return true;
      },
    };

    const androidStore = new VoxLoopStore();
    trackCleanup(() => androidStore.destroy());
    assert.equal(androidStore.settings.liveTargetPreview, true);

    androidStore.updateSettings({ liveTargetPreview: false });
    androidStore.setLiveTargetOverride(makeSession('scotty', { nickname: 'Scotty' }));
    assert.deepEqual(bridgeCalls, [
      ['setPreview', false],
      ['selectOverride', 'scotty'],
    ]);
  });

  it('locks baseline live target to hardPinnedSession, skips early probes, and syncs bidirectionally with Android bridge without feedback loops', async () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    const alpha = makeSession('agent-alpha', { title: 'Alpha', nickname: 'Alpha' });
    const beta = makeSession('agent-beta', { title: 'Beta', nickname: 'Beta' });
    store.sessions = [alpha, beta];
    store.messages = [
      makeMessage({
        id: 'ask-beta',
        mode: 'ask',
        status: 'waiting',
        agent_peer: 'agent-beta',
        sender_nickname: 'Beta',
      }),
    ];
    store.selectedMessageId = 'ask-beta';
    store.pinSession(alpha);

    // Baseline live target locks immediately to hardPinnedSession with source 'manual'
    store.beginHandsFreeSpeech();
    assert.equal(store.liveTargetPeer, 'agent-alpha');
    assert.equal(store.liveTargetLabel, 'Alpha');
    assert.equal(store.liveTargetSource, 'manual');

    // Early probe short-circuits completely (zero STT/match calls)
    await store.handleHandsFreeEarlySample(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    assert.equal(fetchLog.length, 0);
    assert.equal(store.liveTargetPeer, 'agent-alpha');

    // Android bridge parsing for pinned fields
    const parsedPinned = parseAndroidNativeStateDetail({
      isAlwaysListening: true,
      vadPhase: 'LISTENING',
      transcribing: false,
      manualRecording: false,
      isTtsPlaying: false,
      playingMessageId: null,
      pinnedPeer: 'agent-alpha',
      pinnedLabel: 'Alpha',
      pinnedSource: 'agent-bus',
    });
    assert.equal(parsedPinned?.pinnedPeer, 'agent-alpha');
    assert.equal(parsedPinned?.pinnedLabel, 'Alpha');
    assert.equal(parsedPinned?.pinnedSource, 'agent-bus');

    // Android bridge bidirectional sync & no feedback loop on syncHardPinFromNative
    const bridgeCalls = [];
    globalThis.window.VoxLoopAndroid = {
      getNativeState: () =>
        JSON.stringify({
          isAlwaysListening: true,
          vadPhase: 'LISTENING',
          transcribing: false,
          manualRecording: false,
          isTtsPlaying: false,
          playingMessageId: null,
          pinnedPeer: 'agent-beta',
          pinnedLabel: 'Beta',
          pinnedSource: 'voxloop',
        }),
      setPinnedTarget: (peer, label, source) => {
        bridgeCalls.push(['setPinnedTarget', peer, label, source]);
        return true;
      },
      clearPinnedTarget: () => {
        bridgeCalls.push(['clearPinnedTarget']);
        return true;
      },
    };

    // Hydrates from native state on init without echoing back to native
    const androidStore = new VoxLoopStore();
    trackCleanup(() => androidStore.destroy());
    assert.equal(androidStore.hardPinnedSession?.peer, 'agent-beta');
    assert.equal(androidStore.hardPinnedLabel, 'Beta');
    assert.equal(bridgeCalls.length, 0);

    // syncHardPinFromNative updates store cleanly without calling native bridge back
    androidStore.syncHardPinFromNative('agent-alpha', 'Alpha', 'agent-bus');
    assert.equal(androidStore.hardPinnedSession?.peer, 'agent-alpha');
    assert.equal(androidStore.hardPinnedSession?.source, 'agent-bus');
    assert.equal(androidStore.hardPinnedLabel, 'Alpha');
    assert.equal(bridgeCalls.length, 0);

    androidStore.syncHardPinFromNative(null, null, null);
    assert.equal(androidStore.hardPinnedSession, null);
    assert.equal(bridgeCalls.length, 0);

    // User-initiated pinSession / unpinSession calls native bridge
    androidStore.pinSession(alpha);
    androidStore.unpinSession();
    assert.deepEqual(bridgeCalls, [
      ['setPinnedTarget', 'agent-alpha', 'Alpha', 'voxloop'],
      ['clearPinnedTarget'],
    ]);

    // Direct helper smoke check
    assert.equal(setAndroidNativePinnedTarget('agent-beta', 'Beta', 'voxloop'), true);
    assert.equal(clearAndroidNativePinnedTarget(), true);
  });

  it('parses playingAgentLabel from Android native state and defaults cleanly to null when absent', () => {
    const withLabel = parseAndroidNativeStateDetail({
      isAlwaysListening: true,
      vadPhase: 'IDLE',
      transcribing: false,
      manualRecording: false,
      isTtsPlaying: true,
      playingMessageId: 'msg-123',
      playingAgentLabel: '  Worker Alpha  ',
    });
    assert.equal(withLabel?.playingMessageId, 'msg-123');
    assert.equal(withLabel?.playingAgentLabel, 'Worker Alpha');

    const withoutLabel = parseAndroidNativeStateDetail({
      isAlwaysListening: false,
      vadPhase: 'IDLE',
      transcribing: false,
      manualRecording: false,
      isTtsPlaying: true,
      playingMessageId: 'msg-124',
    });
    assert.equal(withoutLabel?.playingMessageId, 'msg-124');
    assert.equal(withoutLabel?.playingAgentLabel, null);

    const blankLabel = parseAndroidNativeStateDetail({
      isAlwaysListening: false,
      vadPhase: 'IDLE',
      transcribing: false,
      manualRecording: false,
      isTtsPlaying: true,
      playingMessageId: 'msg-125',
      playingAgentLabel: '   ',
    });
    assert.equal(blankLabel?.playingAgentLabel, null);
  });
});
