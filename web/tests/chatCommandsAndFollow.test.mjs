import assert from 'node:assert/strict';
import { after, afterEach, before, beforeEach, describe, it } from 'node:test';
import { createServer } from 'vite';

// Minimal browser globals so store.svelte.ts, ptt.svelte.ts, and voiceCommands.ts run natively in Node.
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

class FakeMediaRecorder {
  static isTypeSupported() {
    return true;
  }
  constructor(stream, opts = {}) {
    this.stream = stream;
    this.mimeType = opts.mimeType || 'audio/webm;codecs=opus';
    this.state = 'inactive';
    this.ondataavailable = null;
    this.onerror = null;
    this.onstop = null;
    FakeMediaRecorder.lastInstance = this;
  }
  start() {
    this.state = 'recording';
  }
  stop() {
    this.state = 'inactive';
    const payload = new Uint8Array(1024).fill(1);
    this.ondataavailable?.({ data: new Blob([payload], { type: this.mimeType }) });
    this.onstop?.();
  }
}
FakeMediaRecorder.lastInstance = null;
globalThis.MediaRecorder = FakeMediaRecorder;

class FakeAudioContext {
  constructor(opts = {}) {
    this.sampleRate = opts.sampleRate || 16000;
    this.state = 'running';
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
  createAnalyser() {
    return {
      fftSize: 64,
      smoothingTimeConstant: 0.68,
      frequencyBinCount: 32,
      connect() {},
      disconnect() {},
      getByteFrequencyData(arr) {
        arr.fill(40);
      },
    };
  }
  createScriptProcessor() {
    return { connect() {}, disconnect() {}, onaudioprocess: null };
  }
  createGain() {
    return { gain: { value: 0 }, connect() {}, disconnect() {} };
  }
  get destination() {
    return {};
  }
}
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

// Node 22 globalThis.navigator is a read-only getter; override via Object.defineProperty.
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
let PttController;
let AudioQueue;
let parseSwitchChatCommand;
let resolveMatchedSwitchSession;
let isBareSessionAddress;

let fetchLog = [];
let mockHandlers = {};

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
    fetchLog.push({ method, url: urlStr, body: parsedBody });

    const jsonResp = (data, status = 200) =>
      new Response(JSON.stringify(data), {
        status,
        headers: { 'content-type': 'application/json' },
      });

    if (urlStr.includes('/transcribe')) {
      const payload =
        typeof mockHandlers.transcribe === 'function'
          ? await mockHandlers.transcribe({ url: urlStr, init })
          : { text: 'Switch chat Scotty.', inference_ms: 35, duration_ms: 900, language: 'en' };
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
              routed_by: 'none',
            };
      return jsonResp(payload);
    }

    if (urlStr.includes('/dispatch/config')) {
      return jsonResp({ default_target: null, friendly_names_enabled: true, session_nicknames: {} });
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
          agent_peer: 'session-b',
          harness: 'claude',
          host: 'dev-box',
          project: 'proj-b',
          spoken_text: 'Approve deploy?',
          lang: 'en',
          voice_id: 'us_warm_female',
          choices: [],
          reply_text: parsedBody?.text ?? '',
          reply_via: parsedBody?.via ?? 'text',
          created_at: '2026-12-20T15:00:00.000Z',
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
    last_seen_at: '2026-12-20T15:00:00.000Z',
    ...overrides,
  };
}

function makeMessage(overrides = {}) {
  return {
    id: 'msg-1',
    mode: 'notify',
    status: 'waiting',
    agent_peer: 'session-b',
    harness: 'claude',
    host: 'dev-box',
    project: 'proj-b',
    session_title: 'Session B',
    spoken_text: 'Build finished.',
    lang: 'en',
    voice_id: 'us_warm_female',
    choices: [],
    created_at: '2026-12-20T15:00:00.000Z',
    ...overrides,
  };
}

async function flushMicrotasks(rounds = 8) {
  for (let i = 0; i < rounds; i += 1) {
    await new Promise((r) => setTimeout(r, 0));
  }
}

before(async () => {
  viteServer = await createServer({
    root: new URL('..', import.meta.url).pathname,
    logLevel: 'error',
    server: { middlewareMode: true, hmr: false },
  });
  const voiceCmdMod = await viteServer.ssrLoadModule('/src/lib/voiceCommands.ts');
  const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
  const pttMod = await viteServer.ssrLoadModule('/src/lib/ptt.svelte.ts');
  const audioMod = await viteServer.ssrLoadModule('/src/lib/audio.svelte.ts');
  parseSwitchChatCommand = voiceCmdMod.parseSwitchChatCommand;
  resolveMatchedSwitchSession = voiceCmdMod.resolveMatchedSwitchSession;
  isBareSessionAddress = voiceCmdMod.isBareSessionAddress;
  VoxLoopStore = storeMod.VoxLoopStore;
  PttController = pttMod.PttController;
  AudioQueue = audioMod.AudioQueue;
});

after(async () => {
  await viteServer?.close();
});

beforeEach(() => {
  memoryStorage.clear();
  mockHandlers = {};
  installMockFetch();
});

afterEach(() => {
  mockHandlers = {};
});

describe('parseSwitchChatCommand', () => {
  it('parses natural switch-chat phrasings with optional wake/fillers and punctuation', () => {
    assert.equal(parseSwitchChatCommand('Switch chat Scotty.'), 'Scotty');
    assert.equal(parseSwitchChatCommand('open chat growth dashboard'), 'growth dashboard');
    assert.equal(
      parseSwitchChatCommand('hey voxloop, switch to chat mobile designer'),
      'mobile designer',
    );
    assert.equal(parseSwitchChatCommand('go to chat voice inbox'), 'voice inbox');
    assert.equal(parseSwitchChatCommand('switch chat to Scotty'), 'Scotty');
    assert.equal(parseSwitchChatCommand('switch the chat to Scotty!'), 'Scotty');
    assert.equal(parseSwitchChatCommand('switch thread backend api'), 'backend api');
    assert.equal(parseSwitchChatCommand('switch tab docs'), 'docs');
    assert.equal(parseSwitchChatCommand('switch session release ops'), 'release ops');
    assert.equal(parseSwitchChatCommand('voxloop, show chat Scotty?'), 'Scotty');
    assert.equal(parseSwitchChatCommand('ok, please open chat voice inbox.'), 'voice inbox');
  });

  it('rejects normal messages, empty targets, multi-sentence commands, and long utterances', () => {
    assert.equal(parseSwitchChatCommand(''), null);
    assert.equal(parseSwitchChatCommand('Yes, go ahead'), null);
    assert.equal(parseSwitchChatCommand('Scotty, check the build logs.'), null);
    assert.equal(parseSwitchChatCommand('Can we switch to the staging branch?'), null);
    assert.equal(parseSwitchChatCommand('Switch chat.'), null);
    assert.equal(parseSwitchChatCommand('Switch chat to'), null);
    assert.equal(parseSwitchChatCommand('Open chat Scotty. Tell him to deploy now.'), null);
    assert.equal(
      parseSwitchChatCommand('Switch chat growth dashboard? Check the conversion funnel.'),
      null,
    );
    assert.equal(
      parseSwitchChatCommand(
        'open chat settings and then fix the sidebar overflow bug on narrow portrait screens please',
      ),
      null,
    );
  });

  it('ignores unaddressed fallback matches in resolveMatchedSwitchSession', () => {
    const scotty = makeSession('scotty', { nickname: 'Scotty' });
    assert.equal(
      resolveMatchedSwitchSession({
        matched: { session: scotty, score: 120, reason: 'nickname match' },
        candidates: [],
        cleaned_body: 'Scotty',
        explicit_address: true,
        routed_by: 'rules',
      })?.peer,
      'scotty',
    );
    assert.equal(
      resolveMatchedSwitchSession({
        matched: { session: scotty, score: 60, reason: 'default target' },
        candidates: [],
        cleaned_body: 'xyz',
        explicit_address: false,
        routed_by: 'default',
      }),
      null,
    );
    assert.equal(
      resolveMatchedSwitchSession({
        matched: { session: scotty, score: 50, reason: 'sole listening session' },
        candidates: [],
        cleaned_body: 'xyz',
        explicit_address: false,
        routed_by: 'sole_session',
      }),
      null,
    );
  });
});

describe('VoxLoopStore chat auto-follow toggles', () => {
  it('defaults chatFollowOutgoing=true and chatFollowIncoming=false and persists changes', () => {
    const store = new VoxLoopStore();
    assert.equal(store.settings.chatFollowOutgoing, true);
    assert.equal(store.settings.chatFollowIncoming, false);

    store.updateSettings({ chatFollowOutgoing: false, chatFollowIncoming: true });
    store.destroy();

    const reloaded = new VoxLoopStore();
    assert.equal(reloaded.settings.chatFollowOutgoing, false);
    assert.equal(reloaded.settings.chatFollowIncoming, true);
    reloaded.destroy();
  });

  it('follows dispatch_sent from same deviceId when chatFollowOutgoing is true, ignoring other devices and locked voice capture', () => {
    const store = new VoxLoopStore();
    store.sessions = [
      makeSession('session-a', { title: 'Session A' }),
      makeSession('scotty', { nickname: 'Scotty' }),
      makeSession('session-c', { title: 'Session C' }),
    ];
    store.openChatView('session-a');
    assert.equal(store.viewMode, 'chat');
    assert.equal(store.activeThreadPeer, 'session-a');

    // Dispatch from a DIFFERENT device must NOT steal focus
    store.applyStreamEvent({
      type: 'dispatch_sent',
      dispatch: {
        id: 'disp-other',
        peer: 'session-c',
        source: 'voxloop',
        text: 'From laptop',
        from_device: 'other-device-999',
        delivered: true,
        created_at: '2026-12-20T15:01:00.000Z',
      },
    });
    assert.equal(store.activeThreadPeer, 'session-a');

    // Dispatch from THIS device while actively recording must NOT rip focus away
    store.setExternalVoiceCaptureProvider(() => ({
      composerMode: 'dispatch',
      replyMessage: null,
      pinnedDispatchTarget: null,
      stickyTarget: null,
      stickySession: null,
      capturedAt: Date.now(),
    }));
    store.applyStreamEvent({
      type: 'dispatch_sent',
      dispatch: {
        id: 'disp-locked',
        peer: 'scotty',
        source: 'voxloop',
        text: 'Locked test',
        from_device: store.deviceId,
        delivered: true,
        created_at: '2026-12-20T15:02:00.000Z',
      },
    });
    assert.equal(store.activeThreadPeer, 'session-a');
    store.setExternalVoiceCaptureProvider(null);

    // Dispatch from THIS device (e.g. native Android Hands-Free/PTT) switches activeThreadPeer
    store.applyStreamEvent({
      type: 'dispatch_sent',
      dispatch: {
        id: 'disp-self',
        peer: 'scotty',
        source: 'voxloop',
        text: 'Check the build',
        from_device: store.deviceId,
        delivered: true,
        created_at: '2026-12-20T15:03:00.000Z',
      },
    });
    assert.equal(store.activeThreadPeer, 'scotty');

    // Turning chatFollowOutgoing off stops switching on self dispatches
    store.updateSettings({ chatFollowOutgoing: false });
    store.applyStreamEvent({
      type: 'dispatch_sent',
      dispatch: {
        id: 'disp-self-off',
        peer: 'session-c',
        source: 'voxloop',
        text: 'Another dispatch',
        from_device: store.deviceId,
        delivered: true,
        created_at: '2026-12-20T15:04:00.000Z',
      },
    });
    assert.equal(store.activeThreadPeer, 'scotty');
    store.destroy();
  });

  it('follows local replyToMessage in Chat view when chatFollowOutgoing is true', async () => {
    const store = new VoxLoopStore();
    store.sessions = [makeSession('session-a'), makeSession('session-b')];
    store.messages = [makeMessage({ id: 'msg-b', mode: 'ask', agent_peer: 'session-b' })];
    store.openChatView('session-a');
    assert.equal(store.activeThreadPeer, 'session-a');

    const ok = await store.replyToMessage('msg-b', 'Approved', 'text');
    assert.equal(ok, true);
    assert.equal(store.activeThreadPeer, 'session-b');
    store.destroy();
  });

  it('only follows incoming message_created when chatFollowIncoming is true and never while voice capture is locked', () => {
    const store = new VoxLoopStore();
    store.sessions = [
      makeSession('session-a'),
      makeSession('session-b'),
      makeSession('session-c'),
    ];
    store.openChatView('session-a');
    assert.equal(store.settings.chatFollowIncoming, false);

    // Default OFF: incoming agent message does NOT switch thread
    store.applyStreamEvent({
      type: 'message_created',
      message: makeMessage({ id: 'msg-in-1', agent_peer: 'session-b' }),
      unread_count: 1,
    });
    assert.equal(store.activeThreadPeer, 'session-a');

    // Toggle ON: incoming agent message switches activeThreadPeer
    store.updateSettings({ chatFollowIncoming: true });
    store.applyStreamEvent({
      type: 'message_created',
      message: makeMessage({ id: 'msg-in-2', agent_peer: 'session-b' }),
      unread_count: 2,
    });
    assert.equal(store.activeThreadPeer, 'session-b');

    // While voice capture is locked: incoming message NEVER switches thread
    store.setExternalVoiceCaptureProvider(() => ({
      composerMode: 'dispatch',
      replyMessage: null,
      pinnedDispatchTarget: null,
      stickyTarget: null,
      stickySession: null,
      capturedAt: Date.now(),
    }));
    store.applyStreamEvent({
      type: 'message_created',
      message: makeMessage({ id: 'msg-in-3', agent_peer: 'session-c' }),
      unread_count: 3,
    });
    assert.equal(store.activeThreadPeer, 'session-b');

    // While settings panel is open: incoming message does NOT switch thread or close settings
    store.setExternalVoiceCaptureProvider(null);
    store.settingsOpen = true;
    store.applyStreamEvent({
      type: 'message_created',
      message: makeMessage({ id: 'msg-in-4', agent_peer: 'session-c' }),
      unread_count: 4,
    });
    assert.equal(store.activeThreadPeer, 'session-b');
    assert.equal(store.settingsOpen, true);
    store.destroy();
  });
});

describe('Voice "Switch chat <name>" interception', () => {
  it('PttController intercepts "Switch chat Beacon.", calls /dispatch/match and onSwitchChat, and never sends dispatch or reply', async () => {
    const beacon = makeSession('beacon', { nickname: 'Beacon', title: 'Beacon Agent' });
    mockHandlers.transcribe = async () => ({
      text: 'Switch chat Beacon.',
      inference_ms: 28,
      duration_ms: 850,
      language: 'en',
    });
    mockHandlers.matchDispatch = async (body) => {
      assert.equal(body.transcript, 'send to Beacon: switch');
      return {
        matched: { session: beacon, score: 130, reason: 'nickname match' },
        candidates: [{ session: beacon, score: 130, reason: 'nickname match' }],
        cleaned_body: 'switch',
        explicit_address: true,
        routed_by: 'rules',
      };
    };

    const switchedSessions = [];
    const notices = [];
    let replyCalls = 0;
    let dispatchCalls = 0;

    const ptt = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getPreviewSecs: () => 0,
      getStripFillers: () => true,
      captureVoiceTarget: () => ({
        composerMode: 'dispatch',
        replyMessage: null,
        pinnedDispatchTarget: makeSession('session-a'),
        stickyTarget: null,
        stickySession: null,
        capturedAt: Date.now(),
      }),
      canCommitReply: () => true,
      onNotice: (text, tone) => notices.push({ text, tone }),
      getSessions: () => [makeSession('session-a'), beacon],
      refreshSessions: async () => [makeSession('session-a'), beacon],
      canRecord: () => true,
      onBeforeRecord: () => {},
      onCommitReply: async () => {
        replyCalls += 1;
        return true;
      },
      onCommitDispatch: async () => {
        dispatchCalls += 1;
        return true;
      },
      onSwitchChat: (session) => {
        switchedSessions.push(session);
      },
    });

    await ptt.startExternal();
    assert.equal(ptt.phase, 'recording');
    ptt.stopExternal();
    await flushMicrotasks(12);

    assert.equal(ptt.phase, 'idle');
    assert.equal(ptt.lockedCapture, null);
    assert.equal(switchedSessions.length, 1);
    assert.equal(switchedSessions[0].peer, 'beacon');
    assert.equal(replyCalls, 0);
    assert.equal(dispatchCalls, 0);
    assert.equal(
      fetchLog.some(
        (req) =>
          req.url.includes('/dispatch/match') &&
          req.body?.transcript === 'send to Beacon: switch',
      ),
      true,
    );
    assert.equal(
      fetchLog.some((req) => req.url.endsWith('/dispatch/send') || req.url.includes('/reply')),
      false,
    );
    assert.equal(notices.length, 0);
    ptt.destroy();
  });

  it('PttController shows "No session matched" notice and never sends text when switch target does not match', async () => {
    mockHandlers.transcribe = async () => ({
      text: 'open chat nonexistent agent',
      inference_ms: 25,
      duration_ms: 800,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: null,
      candidates: [],
      cleaned_body: 'nonexistent agent',
      explicit_address: false,
      routed_by: 'none',
    });

    const switchedSessions = [];
    const notices = [];
    let replyCalls = 0;
    let dispatchCalls = 0;

    const ptt = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getPreviewSecs: () => 0,
      getStripFillers: () => true,
      captureVoiceTarget: () => ({
        composerMode: 'reply',
        replyMessage: {
          id: 'msg-a',
          mode: 'ask',
          agent_peer: 'session-a',
          label: 'Session A',
          source: 'voxloop',
          created_at: '2026-12-20T15:00:00.000Z',
        },
        pinnedDispatchTarget: null,
        stickyTarget: null,
        stickySession: null,
        capturedAt: Date.now(),
      }),
      canCommitReply: () => true,
      onNotice: (text, tone) => notices.push({ text, tone }),
      getSessions: () => [makeSession('session-a')],
      refreshSessions: async () => [makeSession('session-a')],
      canRecord: () => true,
      onBeforeRecord: () => {},
      onCommitReply: async () => {
        replyCalls += 1;
        return true;
      },
      onCommitDispatch: async () => {
        dispatchCalls += 1;
        return true;
      },
      onSwitchChat: (session) => {
        switchedSessions.push(session);
      },
    });

    await ptt.startExternal();
    ptt.stopExternal();
    await flushMicrotasks(12);

    assert.equal(ptt.phase, 'idle');
    assert.equal(switchedSessions.length, 0);
    assert.equal(replyCalls, 0);
    assert.equal(dispatchCalls, 0);
    assert.equal(notices.length, 1);
    assert.equal(notices[0].text, 'No session matched "nonexistent agent"');
    ptt.destroy();
  });

  it('VoxLoopStore Hands-Free pipeline intercepts "Switch chat Beacon.", opens Chat view, pins sticky target, and never dispatches', async () => {
    const beacon = makeSession('beacon', { nickname: 'Beacon', title: 'Beacon Agent' });
    mockHandlers.transcribe = async () => ({
      text: 'hey voxloop, switch chat Beacon.',
      inference_ms: 30,
      duration_ms: 900,
      language: 'en',
    });
    mockHandlers.matchDispatch = async (body) => {
      assert.equal(body.transcript, 'send to Beacon: switch');
      return {
        matched: { session: beacon, score: 130, reason: 'nickname match' },
        candidates: [{ session: beacon, score: 130, reason: 'nickname match' }],
        cleaned_body: 'switch',
        explicit_address: true,
        routed_by: 'rules',
      };
    };
    mockHandlers.sessions = async () => [makeSession('session-a'), beacon];

    const store = new VoxLoopStore();
    store.sessions = [makeSession('session-a'), beacon];
    assert.equal(store.viewMode, 'inbox');

    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    await flushMicrotasks(15);

    assert.equal(store.viewMode, 'chat');
    assert.equal(store.activeThreadPeer, 'beacon');
    assert.equal(store.stickyTarget?.peer, 'beacon');
    assert.equal(store.toast?.text, 'Switched chat to Beacon');
    assert.equal(
      fetchLog.some((req) => req.url.endsWith('/dispatch/send') || req.url.includes('/reply')),
      false,
    );
    store.destroy();
  });

  it('wraps short/fuzzy switch-chat queries ("ops", "Etlas", "box loop") and open/show/go-to session|tab|thread in Explicit mode', async () => {
    const ops = makeSession('agy-ops', { nickname: 'Ops', title: 'Ops Agent' });
    const voxloop = makeSession('voxloop', { title: 'VoxLoop' });
    const matchedQueries = [];

    mockHandlers.sessions = async () => [ops, voxloop];
    mockHandlers.matchDispatch = async (body) => {
      matchedQueries.push(body.transcript);
      if (body.transcript === 'send to ops: switch') {
        return {
          matched: { session: ops, score: 120, reason: 'explicit' },
          candidates: [{ session: ops, score: 120, reason: 'explicit' }],
          cleaned_body: 'switch',
          explicit_address: true,
          routed_by: 'rules',
        };
      }
      if (body.transcript === 'send to box loop: switch') {
        return {
          matched: { session: voxloop, score: 115, reason: 'explicit' },
          candidates: [{ session: voxloop, score: 115, reason: 'explicit' }],
          cleaned_body: 'switch',
          explicit_address: true,
          routed_by: 'rules',
        };
      }
      return {
        matched: null,
        candidates: [],
        cleaned_body: body.transcript,
        explicit_address: false,
        routed_by: 'none',
      };
    };

    const store = new VoxLoopStore();
    store.sessions = [ops, voxloop];

    // Hands-Free: "Open session ops." -> sends "send to ops: switch"
    mockHandlers.transcribe = async () => ({
      text: 'Open session ops.',
      inference_ms: 20,
      duration_ms: 650,
      language: 'en',
    });
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    await flushMicrotasks(15);
    assert.equal(store.activeThreadPeer, 'agy-ops');

    // PTT: "Show thread box loop." -> sends "send to box loop: switch"
    const switched = [];
    const ptt = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getPreviewSecs: () => 0,
      getStripFillers: () => true,
      captureVoiceTarget: () => store.captureVoiceTarget(),
      canCommitReply: () => true,
      getSessions: () => store.sessions,
      refreshSessions: async () => store.sessions,
      canRecord: () => true,
      onBeforeRecord: () => {},
      onCommitReply: async () => true,
      onCommitDispatch: async () => true,
      onSwitchChat: (s) => switched.push(s),
    });
    mockHandlers.transcribe = async () => ({
      text: 'Show thread box loop.',
      inference_ms: 20,
      duration_ms: 650,
      language: 'en',
    });
    await ptt.startExternal();
    ptt.stopExternal();
    await flushMicrotasks(15);

    assert.deepEqual(matchedQueries, ['send to ops: switch', 'send to box loop: switch']);
    assert.equal(switched.length, 1);
    assert.equal(switched[0].peer, 'voxloop');
    ptt.destroy();
    store.destroy();
  });
});

describe('Bare-session-name chat switching', () => {
  it('isBareSessionAddress returns matched session only when explicit, body-free, and no attachments pending', () => {
    const scotty = makeSession('agy-ops-3337', { nickname: 'Scotty', title: 'Ops Agent' });
    const mobile = makeSession('claude-mobile-designer', {
      title: 'Mobile Designer',
      project: 'mobile-designer',
    });

    // Empty cleaned_body + 0 attachments -> switches
    assert.equal(
      isBareSessionAddress(
        {
          matched: { session: scotty, score: 130, reason: 'name match (Scotty)' },
          candidates: [],
          address_phrase: 'Scotty',
          cleaned_body: '',
          explicit_address: true,
          routed_by: 'rules',
        },
        false,
      )?.peer,
      'agy-ops-3337',
    );

    // Server implicit bare match (address_phrase: null, cleaned_body: "Scotty.") -> switches
    assert.equal(
      isBareSessionAddress(
        {
          matched: { session: scotty, score: 130, reason: 'name match (Scotty)' },
          candidates: [],
          address_phrase: null,
          cleaned_body: 'Scotty.',
          explicit_address: true,
          routed_by: 'rules',
        },
        false,
      )?.peer,
      'agy-ops-3337',
    );

    // Leading filler + multi-word session title ("Hey Mobile Designer!") -> switches
    assert.equal(
      isBareSessionAddress(
        {
          matched: { session: mobile, score: 115, reason: 'title match' },
          candidates: [],
          address_phrase: null,
          cleaned_body: 'Hey Mobile Designer!',
          explicit_address: true,
          routed_by: 'rules',
        },
        false,
      )?.peer,
      'claude-mobile-designer',
    );

    // Pending attachment -> NEVER switch-only
    assert.equal(
      isBareSessionAddress(
        {
          matched: { session: mobile, score: 115, reason: 'title match' },
          candidates: [],
          address_phrase: 'Mobile Designer',
          cleaned_body: '',
          explicit_address: true,
          routed_by: 'rules',
        },
        true,
      ),
      null,
    );

    // Real body after address ("Scotty, check the server.") -> NOT bare switch
    assert.equal(
      isBareSessionAddress(
        {
          matched: { session: scotty, score: 130, reason: 'name match (Scotty)' },
          candidates: [],
          address_phrase: 'Scotty',
          cleaned_body: 'check the server.',
          explicit_address: true,
          routed_by: 'rules',
        },
        false,
      ),
      null,
    );

    // Unpunctuated real body ("Scotty check the server.") -> NOT bare switch
    assert.equal(
      isBareSessionAddress(
        {
          matched: { session: scotty, score: 130, reason: 'name match (Scotty)' },
          candidates: [],
          address_phrase: null,
          cleaned_body: 'Scotty check the server.',
          explicit_address: true,
          routed_by: 'rules',
        },
        false,
      ),
      null,
    );

    // Unaddressed match -> NOT bare switch
    assert.equal(
      isBareSessionAddress(
        {
          matched: { session: scotty, score: 60, reason: 'default session' },
          candidates: [],
          address_phrase: null,
          cleaned_body: '',
          explicit_address: false,
          routed_by: 'default',
        },
        false,
      ),
      null,
    );
  });

  it('PttController switches chat on bare "Scotty." with 0 attachments without dispatching or replying', async () => {
    const scotty = makeSession('scotty', { nickname: 'Scotty', title: 'Scotty Agent' });
    mockHandlers.transcribe = async () => ({
      text: 'Scotty.',
      inference_ms: 24,
      duration_ms: 650,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: { session: scotty, score: 130, reason: 'name match (Scotty)' },
      candidates: [{ session: scotty, score: 130, reason: 'name match (Scotty)' }],
      address_phrase: 'Scotty',
      cleaned_body: '',
      explicit_address: true,
      routed_by: 'rules',
    });

    const switchedSessions = [];
    let replyCalls = 0;
    let dispatchCalls = 0;

    const ptt = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getPreviewSecs: () => 0,
      getStripFillers: () => true,
      captureVoiceTarget: () => ({
        composerMode: 'dispatch',
        replyMessage: null,
        pinnedDispatchTarget: null,
        stickyTarget: null,
        stickySession: null,
        capturedAt: Date.now(),
      }),
      canCommitReply: () => true,
      getSessions: () => [makeSession('session-a'), scotty],
      refreshSessions: async () => [makeSession('session-a'), scotty],
      hasPendingAttachments: () => false,
      canRecord: () => true,
      onBeforeRecord: () => {},
      onCommitReply: async () => {
        replyCalls += 1;
        return true;
      },
      onCommitDispatch: async () => {
        dispatchCalls += 1;
        return true;
      },
      onSwitchChat: (session) => {
        switchedSessions.push(session);
      },
    });

    await ptt.startExternal();
    ptt.stopExternal();
    await flushMicrotasks(12);

    assert.equal(ptt.phase, 'idle');
    assert.equal(switchedSessions.length, 1);
    assert.equal(switchedSessions[0].peer, 'scotty');
    assert.equal(replyCalls, 0);
    assert.equal(dispatchCalls, 0);
    ptt.destroy();
  });

  it('PttController switches chat on bare "Scotty." even in reply mode when no attachments are pending', async () => {
    const scotty = makeSession('scotty', { nickname: 'Scotty', title: 'Scotty Agent' });
    mockHandlers.transcribe = async () => ({
      text: 'Scotty.',
      inference_ms: 22,
      duration_ms: 600,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: { session: scotty, score: 130, reason: 'name match (Scotty)' },
      candidates: [{ session: scotty, score: 130, reason: 'name match (Scotty)' }],
      address_phrase: null,
      cleaned_body: 'Scotty.',
      explicit_address: true,
      routed_by: 'rules',
    });

    const switchedSessions = [];
    let replyCalls = 0;
    let dispatchCalls = 0;

    const ptt = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getPreviewSecs: () => 0,
      getStripFillers: () => true,
      captureVoiceTarget: () => ({
        composerMode: 'reply',
        replyMessage: {
          id: 'msg-a',
          mode: 'notify',
          agent_peer: 'session-a',
          label: 'Session A',
          source: 'voxloop',
          created_at: '2026-12-20T15:00:00.000Z',
        },
        pinnedDispatchTarget: null,
        stickyTarget: null,
        stickySession: null,
        capturedAt: Date.now(),
      }),
      canCommitReply: () => true,
      getSessions: () => [makeSession('session-a'), scotty],
      refreshSessions: async () => [makeSession('session-a'), scotty],
      hasPendingAttachments: () => false,
      canRecord: () => true,
      onBeforeRecord: () => {},
      onCommitReply: async () => {
        replyCalls += 1;
        return true;
      },
      onCommitDispatch: async () => {
        dispatchCalls += 1;
        return true;
      },
      onSwitchChat: (session) => {
        switchedSessions.push(session);
      },
    });

    await ptt.startExternal();
    ptt.stopExternal();
    await flushMicrotasks(12);

    assert.equal(ptt.phase, 'idle');
    assert.equal(switchedSessions.length, 1);
    assert.equal(switchedSessions[0].peer, 'scotty');
    assert.equal(replyCalls, 0);
    assert.equal(dispatchCalls, 0);
    ptt.destroy();
  });

  it('PttController does NOT switch-only on bare "Mobile Designer" when a screenshot attachment is pending', async () => {
    const mobile = makeSession('mobile-designer', {
      title: 'Mobile Designer',
      project: 'mobile-designer',
    });
    mockHandlers.transcribe = async () => ({
      text: 'Mobile Designer',
      inference_ms: 25,
      duration_ms: 700,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: { session: mobile, score: 120, reason: 'title match' },
      candidates: [{ session: mobile, score: 120, reason: 'title match' }],
      address_phrase: 'Mobile Designer',
      cleaned_body: '',
      explicit_address: true,
      routed_by: 'rules',
    });

    const switchedSessions = [];
    const dispatches = [];

    const ptt = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getPreviewSecs: () => 0,
      getStripFillers: () => true,
      captureVoiceTarget: () => ({
        composerMode: 'dispatch',
        replyMessage: null,
        pinnedDispatchTarget: null,
        stickyTarget: null,
        stickySession: null,
        capturedAt: Date.now(),
      }),
      canCommitReply: () => true,
      getSessions: () => [mobile],
      refreshSessions: async () => [mobile],
      hasPendingAttachments: () => true,
      canRecord: () => true,
      onBeforeRecord: () => {},
      onCommitReply: async () => true,
      onCommitDispatch: async (target, text) => {
        dispatches.push({ peer: target.peer, text });
        return true;
      },
      onSwitchChat: (session) => {
        switchedSessions.push(session);
      },
    });

    await ptt.startExternal();
    ptt.stopExternal();
    await flushMicrotasks(12);

    assert.equal(ptt.phase, 'idle');
    assert.equal(switchedSessions.length, 0);
    assert.equal(dispatches.length, 1);
    assert.equal(dispatches[0].peer, 'mobile-designer');
    assert.equal(dispatches[0].text, '');
    ptt.destroy();
  });

  it('PttController dispatches normally for "Scotty, check the server." instead of switch-only', async () => {
    const scotty = makeSession('scotty', { nickname: 'Scotty', title: 'Scotty Agent' });
    mockHandlers.transcribe = async () => ({
      text: 'Scotty, check the server.',
      inference_ms: 26,
      duration_ms: 950,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: { session: scotty, score: 130, reason: 'name match (Scotty)' },
      candidates: [{ session: scotty, score: 130, reason: 'name match (Scotty)' }],
      address_phrase: 'Scotty',
      cleaned_body: 'check the server.',
      explicit_address: true,
      routed_by: 'rules',
    });

    const switchedSessions = [];
    const dispatches = [];

    const ptt = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getPreviewSecs: () => 0,
      getStripFillers: () => true,
      captureVoiceTarget: () => ({
        composerMode: 'dispatch',
        replyMessage: null,
        pinnedDispatchTarget: null,
        stickyTarget: null,
        stickySession: null,
        capturedAt: Date.now(),
      }),
      canCommitReply: () => true,
      getSessions: () => [scotty],
      refreshSessions: async () => [scotty],
      hasPendingAttachments: () => false,
      canRecord: () => true,
      onBeforeRecord: () => {},
      onCommitReply: async () => true,
      onCommitDispatch: async (target, text) => {
        dispatches.push({ peer: target.peer, text });
        return true;
      },
      onSwitchChat: (session) => {
        switchedSessions.push(session);
      },
    });

    await ptt.startExternal();
    ptt.stopExternal();
    await flushMicrotasks(12);

    assert.equal(ptt.phase, 'idle');
    assert.equal(switchedSessions.length, 0);
    assert.equal(dispatches.length, 1);
    assert.equal(dispatches[0].peer, 'scotty');
    assert.equal(dispatches[0].text, 'check the server.');
    ptt.destroy();
  });

  it('VoxLoopStore Hands-Free switches chat on bare "Scotty." with 0 attachments and sends attachment when pending', async () => {
    const scotty = makeSession('scotty', { nickname: 'Scotty', title: 'Scotty Agent' });
    const mobile = makeSession('mobile-designer', {
      title: 'Mobile Designer',
      project: 'mobile-designer',
    });
    mockHandlers.sessions = async () => [makeSession('session-a'), scotty, mobile];

    const store = new VoxLoopStore();
    store.sessions = [makeSession('session-a'), scotty, mobile];
    store.openChatView('session-a');

    // 1. Bare "Scotty." with 0 attachments while pinned to session-a -> switches chat, no dispatch
    mockHandlers.transcribe = async () => ({
      text: 'Scotty.',
      inference_ms: 24,
      duration_ms: 600,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: { session: scotty, score: 130, reason: 'name match (Scotty)' },
      candidates: [{ session: scotty, score: 130, reason: 'name match (Scotty)' }],
      address_phrase: 'Scotty',
      cleaned_body: '',
      explicit_address: true,
      routed_by: 'rules',
    });

    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    await flushMicrotasks(15);

    assert.equal(store.viewMode, 'chat');
    assert.equal(store.activeThreadPeer, 'scotty');
    assert.equal(
      fetchLog.some((req) => req.url.endsWith('/dispatch/send') || req.url.includes('/reply')),
      false,
    );

    // 2. Bare "Mobile Designer" WITH pending screenshot -> sends attachment to Mobile Designer
    store.setPinnedDispatchTarget(null);
    store.addPendingAttachment({
      id: 'att-shot-1',
      url: '/attachments/att-shot-1',
      mime: 'image/png',
      filename: 'screenshot.png',
      width: 1280,
      height: 720,
      bytes: 42000,
    });
    mockHandlers.transcribe = async () => ({
      text: 'Mobile Designer',
      inference_ms: 25,
      duration_ms: 650,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: { session: mobile, score: 120, reason: 'title match' },
      candidates: [{ session: mobile, score: 120, reason: 'title match' }],
      address_phrase: 'Mobile Designer',
      cleaned_body: '',
      explicit_address: true,
      routed_by: 'rules',
    });

    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    await flushMicrotasks(15);

    const dispatchReq = fetchLog.find((req) => req.url.endsWith('/dispatch/send'));
    assert.ok(dispatchReq, 'expected /dispatch/send when pending attachment is present');
    assert.equal(dispatchReq.body.peer, 'mobile-designer');
    assert.deepEqual(dispatchReq.body.attachment_ids, ['att-shot-1']);
    assert.equal(store.pendingAttachments.length, 0);
    store.destroy();
  });

  it('explicit spoken address overrides a pinned/open chat in both PTT and Hands-Free, while unaddressed speech stays pinned', async () => {
    const growth = makeSession('growth-dashboard', { title: 'Growth Dashboard' });
    const scotty = makeSession('scotty', { nickname: 'Scotty', title: 'Scotty Agent' });
    const voxloop = makeSession('voxloop', { title: 'VoxLoop' });
    mockHandlers.sessions = async () => [growth, scotty, voxloop];

    // 1. PTT while Growth Dashboard chat is pinned: explicit "Scotty, ..." overrides pinned chat
    const committed = [];
    const ptt = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getStripFillers: () => true,
      getPreviewSecs: () => 0,
      getComposerMode: () => 'dispatch',
      getSessions: () => [growth, scotty, voxloop],
      refreshSessions: async () => [growth, scotty, voxloop],
      hasPendingAttachments: () => false,
      canRecord: () => true,
      onBeforeRecord: () => {},
      captureVoiceTarget: () => ({
        composerMode: 'dispatch',
        replyMessage: null,
        pinnedDispatchTarget: growth,
        stickyTarget: null,
        stickySession: null,
        capturedAt: Date.now(),
      }),
      canCommitReply: () => false,
      onCommitReply: async () => false,
      onCommitDispatch: async (target, text) => {
        committed.push({ peer: target.peer, text });
        return true;
      },
    });

    mockHandlers.transcribe = async () => ({
      text: 'Scotty, what was that mic filter?',
      inference_ms: 25,
      duration_ms: 900,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: { session: scotty, score: 140, reason: 'nickname match (Scotty)' },
      candidates: [{ session: scotty, score: 140, reason: 'nickname match (Scotty)' }],
      address_phrase: 'Scotty',
      cleaned_body: 'what was that mic filter?',
      explicit_address: true,
      routed_by: 'rules',
    });

    await ptt.startExternal();
    ptt.stopExternal();
    await flushMicrotasks(15);

    assert.deepEqual(committed, [{ peer: 'scotty', text: 'what was that mic filter?' }]);
    ptt.destroy();

    // 2. PTT unaddressed speech while pinned to Growth Dashboard -> stays on Growth Dashboard
    const ptt2 = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getStripFillers: () => true,
      getPreviewSecs: () => 0,
      getComposerMode: () => 'dispatch',
      getSessions: () => [growth, scotty, voxloop],
      refreshSessions: async () => [growth, scotty, voxloop],
      hasPendingAttachments: () => false,
      canRecord: () => true,
      onBeforeRecord: () => {},
      captureVoiceTarget: () => ({
        composerMode: 'dispatch',
        replyMessage: null,
        pinnedDispatchTarget: growth,
        stickyTarget: null,
        stickySession: null,
        capturedAt: Date.now(),
      }),
      canCommitReply: () => false,
      onCommitReply: async () => false,
      onCommitDispatch: async (target, text) => {
        committed.push({ peer: target.peer, text });
        return true;
      },
    });
    mockHandlers.transcribe = async () => ({
      text: 'Looks good, go ahead.',
      inference_ms: 25,
      duration_ms: 700,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: { session: voxloop, score: 100, reason: 'default session' },
      candidates: [],
      address_phrase: null,
      cleaned_body: 'Looks good, go ahead.',
      explicit_address: false,
      routed_by: 'default',
    });

    await ptt2.startExternal();
    ptt2.stopExternal();
    await flushMicrotasks(15);

    assert.deepEqual(committed[1], { peer: 'growth-dashboard', text: 'Looks good, go ahead.' });
    ptt2.destroy();

    // 3. Hands-Free while Growth Dashboard chat is open/pinned
    const store = new VoxLoopStore();
    try {
      store.sessions = [growth, scotty, voxloop];
      store.openChatView('growth-dashboard');
      fetchLog = [];

      // 3a. Unaddressed Hands-Free while pinned to Growth Dashboard stays on Growth Dashboard
      mockHandlers.transcribe = async () => ({
        text: 'Ship that change.',
        inference_ms: 20,
        duration_ms: 600,
        language: 'en',
      });
      mockHandlers.matchDispatch = async () => ({
        matched: null,
        candidates: [],
        address_phrase: null,
        cleaned_body: 'Ship that change.',
        explicit_address: false,
        routed_by: 'none',
      });

      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      await flushMicrotasks(15);

      let dispatches = fetchLog.filter((req) => req.url.endsWith('/dispatch/send'));
      assert.equal(dispatches.length, 1);
      assert.equal(dispatches[0].body.peer, 'growth-dashboard');
      assert.equal(dispatches[0].body.text, 'Ship that change.');

      // 3b. Explicit "VoxLoop, check routing." overrides pinned Growth Dashboard
      mockHandlers.transcribe = async () => ({
        text: 'VoxLoop, check routing.',
        inference_ms: 22,
        duration_ms: 700,
        language: 'en',
      });
      mockHandlers.matchDispatch = async () => ({
        matched: { session: voxloop, score: 140, reason: 'title match' },
        candidates: [{ session: voxloop, score: 140, reason: 'title match' }],
        address_phrase: 'VoxLoop',
        cleaned_body: 'check routing.',
        explicit_address: true,
        routed_by: 'rules',
      });

      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      await flushMicrotasks(15);

      dispatches = fetchLog.filter((req) => req.url.endsWith('/dispatch/send'));
      assert.equal(dispatches.length, 2);
      assert.equal(dispatches[1].body.peer, 'voxloop');
      assert.equal(dispatches[1].body.text, 'check routing.');
      assert.equal(store.activeThreadPeer, 'voxloop');
    } finally {
      store.destroy();
    }
  });

  it('store.cancelHandsFreeUtterance() aborts in-flight transcribe/match, clears queue, and never dispatches', async () => {
    const scotty = makeSession('scotty', { nickname: 'Scotty', title: 'Scotty Agent' });
    mockHandlers.sessions = async () => [scotty];

    const store = new VoxLoopStore();
    try {
      store.sessions = [scotty];
      store.openChatView('scotty');
      fetchLog = [];

      let observedSignal = null;
      let signalAborted = false;
      let resolveTranscribe;
      mockHandlers.transcribe = ({ init }) =>
        new Promise((resolve, reject) => {
          observedSignal = init.signal;
          init.signal?.addEventListener(
            'abort',
            () => {
              signalAborted = true;
              reject(new DOMException('Aborted', 'AbortError'));
            },
            { once: true },
          );
          resolveTranscribe = resolve;
        });

      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      await flushMicrotasks(4);

      assert.equal(store.handsFreePhase, 'transcribing');
      assert.ok(observedSignal, 'transcribeAudio should receive an AbortSignal');

      const cancelled = store.cancelHandsFreeUtterance();
      assert.equal(cancelled, true);
      assert.equal(signalAborted, true, 'in-flight transcribe request must be aborted');
      assert.equal(store.handsFreePhase, 'idle');
      assert.equal(store.handsFreePendingTranscript, '');
      assert.equal(store.handsFreeNotice?.text, 'Cancelled');

      // Even if a late resolver fired, nothing is dispatched and queued utterance was cleared
      resolveTranscribe?.({
        text: 'Deploy everything now',
        inference_ms: 20,
        duration_ms: 800,
        language: 'en',
      });
      await flushMicrotasks(12);

      assert.equal(
        fetchLog.some((req) => req.url.endsWith('/dispatch/send') || req.url.includes('/reply')),
        false,
      );
      assert.equal(
        fetchLog.filter((req) => req.url.includes('/transcribe')).length,
        1,
        'queued second utterance must be cleared without retrying or transcribing',
      );
    } finally {
      store.destroy();
    }
  });

  it('spoken "cancel that" and trailing "scratch that" abort Hands-Free without calling /dispatch/send', async () => {
    const scotty = makeSession('scotty', { nickname: 'Scotty', title: 'Scotty Agent' });
    mockHandlers.sessions = async () => [scotty];

    const store = new VoxLoopStore();
    try {
      store.sessions = [scotty];
      store.openChatView('scotty');
      fetchLog = [];

      // 1. Standalone "Cancel that."
      mockHandlers.transcribe = async () => ({
        text: 'Cancel that.',
        inference_ms: 18,
        duration_ms: 500,
        language: 'en',
      });

      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      await flushMicrotasks(15);

      assert.equal(store.handsFreePhase, 'idle');
      assert.equal(store.handsFreeNotice?.text, 'Cancelled');
      assert.equal(
        fetchLog.some(
          (req) =>
            req.url.includes('/dispatch/match') ||
            req.url.endsWith('/dispatch/send') ||
            req.url.includes('/reply'),
        ),
        false,
      );

      // 2. Trailing self-cancel suffix
      mockHandlers.transcribe = async () => ({
        text: 'Tell Scotty to deploy to prod, actually scratch that.',
        inference_ms: 24,
        duration_ms: 1400,
        language: 'en',
      });

      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      await flushMicrotasks(15);

      assert.equal(store.handsFreeNotice?.text, 'Cancelled');
      assert.equal(
        fetchLog.some((req) => req.url.endsWith('/dispatch/send') || req.url.includes('/reply')),
        false,
      );

      // 3. Guarded phrase "Don't forget it." still dispatches normally
      mockHandlers.transcribe = async () => ({
        text: "Don't forget it.",
        inference_ms: 20,
        duration_ms: 700,
        language: 'en',
      });
      mockHandlers.matchDispatch = async () => ({
        matched: null,
        candidates: [],
        address_phrase: null,
        cleaned_body: "Don't forget it.",
        explicit_address: false,
        routed_by: 'none',
      });

      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      await flushMicrotasks(15);

      const dispatches = fetchLog.filter((req) => req.url.endsWith('/dispatch/send'));
      assert.equal(dispatches.length, 1);
      assert.equal(dispatches[0].body.peer, 'scotty');
      assert.equal(dispatches[0].body.text, "Don't forget it.");
    } finally {
      store.destroy();
    }
  });

  it('suspends chatFollowOutgoing, chatFollowIncoming, and spoken switch-chat while hardPinnedSession is active', async () => {
    const alpha = makeSession('agent-alpha', { nickname: 'Alpha', title: 'Alpha Worker' });
    const beta = makeSession('agent-beta', { nickname: 'Beta', title: 'Beta Worker' });
    mockHandlers.sessions = async () => [alpha, beta];

    const store = new VoxLoopStore();
    try {
      store.sessions = [alpha, beta];
      store.updateSettings({ chatFollowOutgoing: true, chatFollowIncoming: true });
      store.openChatView('agent-alpha');
      store.pinSession(alpha);
      fetchLog = [];

      // 1. Incoming message_created for another peer must NOT auto-switch activeThreadPeer
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({
          id: 'msg-beta-incoming',
          agent_peer: 'agent-beta',
          session_title: 'Beta Worker',
        }),
        unread_count: 1,
      });
      assert.equal(store.activeThreadPeer, 'agent-alpha');

      // 2. Outgoing dispatch_sent from this device for another peer must NOT auto-switch activeThreadPeer
      store.applyStreamEvent({
        type: 'dispatch_sent',
        dispatch: {
          id: 'disp-beta-out',
          peer: 'agent-beta',
          source: 'voxloop',
          text: 'Manual check',
          from_device: store.deviceId,
          delivered: true,
          created_at: new Date().toISOString(),
        },
      });
      assert.equal(store.activeThreadPeer, 'agent-alpha');

      // 3. Spoken "Switch chat Beta." in Hands-Free does NOT switch away; routes to pinned alpha
      mockHandlers.transcribe = async () => ({
        text: 'Switch chat Beta.',
        inference_ms: 19,
        duration_ms: 600,
        language: 'en',
      });
      let matchCalled = false;
      mockHandlers.matchDispatch = async () => {
        matchCalled = true;
        return {
          matched: { session: beta, score: 150, reason: 'nickname' },
          candidates: [],
          address_phrase: 'Beta',
          cleaned_body: '',
          explicit_address: true,
          routed_by: 'rules',
        };
      };

      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      await flushMicrotasks(15);

      assert.equal(matchCalled, false);
      assert.equal(store.activeThreadPeer, 'agent-alpha');
      const dispatches = fetchLog.filter((req) => req.url.endsWith('/dispatch/send'));
      assert.equal(dispatches.length, 1);
      assert.equal(dispatches[0].body.peer, 'agent-alpha');
      assert.equal(dispatches[0].body.text, 'Switch chat Beta.');
    } finally {
      store.destroy();
    }
  });
});

describe('Playback-synced chatFollowIncoming', () => {
  class FakeAudioElement {
    constructor() {
      this.listeners = new Map();
      this.preload = '';
      this.volume = 1;
      this.playbackRate = 1;
      this.defaultPlaybackRate = 1;
      this.preservesPitch = true;
      this.src = '';
      this.currentTime = 0;
      this.duration = 8;
      this.paused = true;
      this.ended = false;
      this.readyState = 4;
      FakeAudioElement.last = this;
    }
    addEventListener(type, fn) {
      if (!this.listeners.has(type)) this.listeners.set(type, []);
      this.listeners.get(type).push(fn);
    }
    emit(type) {
      for (const fn of this.listeners.get(type) ?? []) fn();
    }
    play() {
      this.paused = false;
      this.ended = false;
      this.emit('play');
      return Promise.resolve();
    }
    pause() {
      this.paused = true;
      this.emit('pause');
    }
  }
  FakeAudioElement.last = null;

  function makeActiveSpeakerStore(opts = {}) {
    const store = new VoxLoopStore();
    store.sessions = [
      makeSession('agent-x', { title: 'Agent X' }),
      makeSession('agent-a', { title: 'Agent A' }),
      makeSession('agent-b', { title: 'Agent B' }),
      makeSession('agent-c', { title: 'Agent C' }),
    ];
    const isSpeaker = opts.isActiveSpeaker ?? true;
    const isDnd = opts.dndEnabled ?? false;
    store.activeSpeakerDeviceId = isSpeaker ? store.deviceId : 'other-speaker-device';
    store.devices = [
      {
        device_id: store.deviceId,
        label: store.deviceLabel,
        platform: store.platform,
        is_active_speaker: isSpeaker,
        dnd_enabled: isDnd,
        last_seen_at: '2026-12-20T15:00:00.000Z',
        online: true,
      },
    ];
    store.updateSettings({ chatFollowIncoming: true });
    store.openChatView(opts.initialPeer ?? 'agent-x');
    return store;
  }

  it('switches immediately on idle arrival, holds while Agent A is playing/pending, and switches on playback transition to Agent B', () => {
    const store = makeActiveSpeakerStore();
    try {
      // Rule A: idle arrival switches immediately to Agent A before TTS starts
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({
          id: 'msg-a',
          mode: 'ask',
          agent_peer: 'agent-a',
          created_at: '2026-12-20T15:01:00.000Z',
        }),
        unread_count: 1,
      });
      assert.equal(store.activeThreadPeer, 'agent-a');

      // Edge case (1-2s Android TTS synthesis window): msg-b arrives before msg-a starts speaking
      // pendingFollowMessageId must hold on Agent A so msg-b does NOT steal the chat early
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({
          id: 'msg-b',
          mode: 'ask',
          agent_peer: 'agent-b',
          created_at: '2026-12-20T15:01:01.000Z',
        }),
        unread_count: 2,
      });
      assert.equal(store.activeThreadPeer, 'agent-a');

      // Native/Web playback starts for msg-a -> stays on Agent A
      store.syncPlaybackState('msg-a', true);
      assert.equal(store.activeThreadPeer, 'agent-a');

      // Rule B: msg-c arrives while msg-a is actively playing -> stays on Agent A
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({
          id: 'msg-c',
          mode: 'ask',
          agent_peer: 'agent-c',
          created_at: '2026-12-20T15:01:02.000Z',
        }),
        unread_count: 3,
      });
      assert.equal(store.activeThreadPeer, 'agent-a');

      // Rule C: playback transitions to msg-b -> switches cleanly to Agent B
      store.syncPlaybackState('msg-b', true);
      assert.equal(store.activeThreadPeer, 'agent-b');

      // Rule C: playback transitions to msg-c -> switches cleanly to Agent C
      store.syncPlaybackState('msg-c', true);
      assert.equal(store.activeThreadPeer, 'agent-c');
    } finally {
      store.destroy();
    }
  });

  it('holds while paused for barge-in or queued in AudioQueue, and switches cleanly when AudioQueue advances to Agent B', () => {
    const origAudio = globalThis.Audio;
    globalThis.Audio = FakeAudioElement;
    FakeAudioElement.last = null;

    const store = makeActiveSpeakerStore();
    const audio = new AudioQueue({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getMessage: (id) => store.getMessageById(id),
      getSelectedMessage: () => store.activeMessage,
      onAutoFocusMessage: () => {},
    });
    const syncFromAudio = () => {
      const playingId =
        audio.isOutputActive || audio.currentPhase === 'awaiting_body'
          ? audio.currentMessageId
          : null;
      store.syncPlaybackState(playingId, audio.hasActiveOrQueuedPlayback);
    };

    try {
      store.setExternalAudioPlaybackProvider(() => audio.getPendingPlaybackIds());
      store.setLifecycleListeners({
        onMessageCreated: (msg) => {
          audio.enqueueIncoming(msg);
          syncFromAudio();
        },
      });

      // Idle arrival -> switches to Agent A and starts AudioQueue playback
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({
          id: 'msg-web-a',
          mode: 'ask',
          agent_peer: 'agent-a',
          audio_url: '/api/v1/voice/audio/msg-web-a.opus',
          created_at: '2026-12-20T15:02:00.000Z',
        }),
        unread_count: 1,
      });
      assert.equal(store.activeThreadPeer, 'agent-a');
      assert.equal(audio.isPlaying, true);
      assert.equal(audio.hasActiveOrQueuedPlayback, true);

      // Pause Agent A for user barge-in -> audio is paused but still hasActiveOrQueuedPlayback
      audio.setUserSpeaking(true);
      syncFromAudio();
      assert.equal(audio.isPlaying, false);
      assert.equal(audio.pausedForUserSpeech, true);
      assert.equal(audio.hasActiveOrQueuedPlayback, true);

      // Arrival of Agent B while Agent A is paused for barge-in -> stays on Agent A and queues B
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({
          id: 'msg-web-b',
          mode: 'ask',
          agent_peer: 'agent-b',
          audio_url: '/api/v1/voice/audio/msg-web-b.opus',
          created_at: '2026-12-20T15:02:02.000Z',
        }),
        unread_count: 2,
      });
      assert.equal(store.activeThreadPeer, 'agent-a');
      assert.deepEqual(audio.queueIds, ['msg-web-b']);

      // Simulate Agent A resuming and finishing -> AudioQueue advances to Agent B
      audio.pausedForUserSpeech = false;
      audio.setUserSpeaking(false);
      FakeAudioElement.last.ended = true;
      FakeAudioElement.last.emit('ended');
      syncFromAudio();

      assert.equal(audio.currentMessageId, 'msg-web-b');
      assert.equal(store.activeThreadPeer, 'agent-b');
    } finally {
      audio.destroy();
      store.destroy();
      globalThis.Audio = origAudio;
    }
  });

  it('does NOT yank user back to Agent A when same playingMessageId stays active or resumes after user navigates to Agent C', () => {
    const store = makeActiveSpeakerStore();
    try {
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-a', mode: 'ask', agent_peer: 'agent-a' }),
        unread_count: 1,
      });
      store.syncPlaybackState('msg-a', true);
      assert.equal(store.activeThreadPeer, 'agent-a');

      // Queue msg-b while msg-a plays
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-b', mode: 'ask', agent_peer: 'agent-b' }),
        unread_count: 2,
      });
      assert.equal(store.activeThreadPeer, 'agent-a');

      // User manually switches to Agent C mid-playback
      store.selectChatSession('agent-c');
      assert.equal(store.activeThreadPeer, 'agent-c');

      // Repeated playback state updates for the same msg-a (including pause & resume) must NOT yank back
      store.syncPlaybackState('msg-a', true);
      assert.equal(store.activeThreadPeer, 'agent-c');
      store.syncPlaybackState(null, true);
      store.syncPlaybackState('msg-a', true);
      assert.equal(store.activeThreadPeer, 'agent-c');

      // Only when playback transitions to a NEW message (msg-b) does it follow to Agent B
      store.syncPlaybackState('msg-b', true);
      assert.equal(store.activeThreadPeer, 'agent-b');
    } finally {
      store.destroy();
    }
  });

  it('never switches on arrival OR playback transition while hard-pinned', () => {
    const store = makeActiveSpeakerStore({ initialPeer: 'agent-a' });
    try {
      store.pinSession(makeSession('agent-a', { title: 'Agent A' }));

      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-b', mode: 'ask', agent_peer: 'agent-b' }),
        unread_count: 1,
      });
      assert.equal(store.activeThreadPeer, 'agent-a');

      store.syncPlaybackState('msg-b', true);
      assert.equal(store.activeThreadPeer, 'agent-a');

      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-c', mode: 'ask', agent_peer: 'agent-c' }),
        unread_count: 2,
      });
      store.syncPlaybackState('msg-c', true);
      assert.equal(store.activeThreadPeer, 'agent-a');
    } finally {
      store.destroy();
    }
  });

  it('switches immediately on arrival on silent (!isActiveSpeaker) and DND devices since audio will not play', () => {
    // 1. Non-active-speaker device
    const silentStore = makeActiveSpeakerStore({ isActiveSpeaker: false, dndEnabled: false });
    try {
      silentStore.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-s1', mode: 'ask', agent_peer: 'agent-a' }),
        unread_count: 1,
      });
      assert.equal(silentStore.activeThreadPeer, 'agent-a');

      silentStore.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-s2', mode: 'ask', agent_peer: 'agent-b' }),
        unread_count: 2,
      });
      assert.equal(silentStore.activeThreadPeer, 'agent-b');
    } finally {
      silentStore.destroy();
    }

    // 2. Active speaker with DND enabled
    const dndStore = makeActiveSpeakerStore({ isActiveSpeaker: true, dndEnabled: true });
    try {
      dndStore.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-d1', mode: 'ask', agent_peer: 'agent-a' }),
        unread_count: 1,
      });
      assert.equal(dndStore.activeThreadPeer, 'agent-a');

      dndStore.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-d2', mode: 'ask', agent_peer: 'agent-b' }),
        unread_count: 2,
      });
      assert.equal(dndStore.activeThreadPeer, 'agent-b');
    } finally {
      dndStore.destroy();
    }
  });

  it('follows cleanly when native playingMessageId arrives before message_created, and clears pending follow if Agent A resolves early', () => {
    const store = makeActiveSpeakerStore();
    try {
      // Idle arrival for msg-a -> switches to Agent A and sets pendingFollowMessageId
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-a', mode: 'ask', agent_peer: 'agent-a' }),
        unread_count: 1,
      });
      assert.equal(store.activeThreadPeer, 'agent-a');

      // Agent A is dismissed before TTS ever starts -> clears pendingFollowMessageId so playback is idle again
      store.applyStreamEvent({
        type: 'message_dismissed',
        id: 'msg-a',
        unread_count: 0,
      });

      // Next arrival msg-b sees idle playback -> switches immediately to Agent B
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-b', mode: 'ask', agent_peer: 'agent-b' }),
        unread_count: 1,
      });
      assert.equal(store.activeThreadPeer, 'agent-b');
      store.syncPlaybackState('msg-b', true);

      // Out-of-order Android update: native playback flips to msg-c before WebView SSE delivers msg-c
      store.syncPlaybackState('msg-c', true);
      assert.equal(store.activeThreadPeer, 'agent-b');

      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-c', mode: 'ask', agent_peer: 'agent-c' }),
        unread_count: 2,
      });
      assert.equal(store.activeThreadPeer, 'agent-c');
    } finally {
      store.destroy();
    }
  });

  it('respects view/settings/voice-capture guards on playback transitions', () => {
    const store = makeActiveSpeakerStore();
    try {
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-a', mode: 'ask', agent_peer: 'agent-a' }),
        unread_count: 1,
      });
      store.syncPlaybackState('msg-a', true);
      assert.equal(store.activeThreadPeer, 'agent-a');

      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-b', mode: 'ask', agent_peer: 'agent-b' }),
        unread_count: 2,
      });

      // Settings open -> playback transition must NOT close settings or switch chat
      store.settingsOpen = true;
      store.syncPlaybackState('msg-b', true);
      assert.equal(store.activeThreadPeer, 'agent-a');
      assert.equal(store.settingsOpen, true);
      store.settingsOpen = false;

      // Voice capture locked -> playback transition must NOT switch chat
      store.applyStreamEvent({
        type: 'message_created',
        message: makeMessage({ id: 'msg-c', mode: 'ask', agent_peer: 'agent-c' }),
        unread_count: 3,
      });
      store.setExternalVoiceCaptureProvider(() => ({
        composerMode: 'dispatch',
        replyMessage: null,
        hardPinnedSession: null,
        pinnedDispatchTarget: null,
        stickyTarget: null,
        stickySession: null,
        capturedAt: Date.now(),
      }));
      store.syncPlaybackState('msg-c', true);
      assert.equal(store.activeThreadPeer, 'agent-a');
      store.setExternalVoiceCaptureProvider(null);
    } finally {
      store.destroy();
    }
  });
});

describe('Stale Chat auto-pin vs fresher 5m sticky switch', () => {
  it('honors fresher 5m sticky over old Chat auto-pin in Hands-Free and PTT when chatFollowOutgoing is false, while clicking a Chat thread switches target cleanly', async () => {
    const alpha = makeSession('agent-alpha', { title: 'Alpha' });
    const beta = makeSession('agent-beta', { title: 'Beta' });
    const gamma = makeSession('agent-gamma', { title: 'Gamma' });
    mockHandlers.sessions = async () => [alpha, beta, gamma];

    const store = new VoxLoopStore();
    store.sessions = [alpha, beta, gamma];
    store.updateSettings({ chatFollowOutgoing: false });
    store.openChatView('agent-alpha');
    assert.equal(store.activeThreadPeer, 'agent-alpha');

    // 1. User switches via explicit voice to Beta while Chat Alpha stays open
    mockHandlers.transcribe = async () => ({
      text: 'Beta, run the tests.',
      inference_ms: 20,
      duration_ms: 700,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: { session: beta, score: 150, reason: 'explicit' },
      candidates: [{ session: beta, score: 150, reason: 'explicit' }],
      address_phrase: 'Beta',
      cleaned_body: 'run the tests.',
      explicit_address: true,
      routed_by: 'rules',
    });
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    await flushMicrotasks(15);

    assert.equal(store.activeThreadPeer, 'agent-alpha', 'chat stays on Alpha when chatFollowOutgoing=false');
    assert.equal(store.stickyTarget?.peer, 'agent-beta');

    // 2. Unaddressed Hands-Free follow-up must stay on fresher sticky Beta, NOT snap back to Alpha
    fetchLog = [];
    mockHandlers.transcribe = async () => ({
      text: 'Now check the logs.',
      inference_ms: 20,
      duration_ms: 700,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: null,
      candidates: [],
      cleaned_body: 'Now check the logs.',
      explicit_address: false,
      routed_by: 'none',
    });
    const hfSnap = store.beginHandsFreeSpeech();
    assert.equal(store.liveTargetPeer, 'agent-beta', 'live target preview should show fresher sticky Beta');
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }), hfSnap);
    await flushMicrotasks(15);

    let dispatches = fetchLog.filter((r) => r.url.endsWith('/dispatch/send'));
    assert.equal(dispatches.length, 1);
    assert.equal(dispatches[0].body.peer, 'agent-beta');
    assert.equal(dispatches[0].body.text, 'Now check the logs.');

    // 3. Unaddressed PTT follow-up must ALSO honor fresher sticky Beta instead of snapping back to Alpha
    fetchLog = [];
    const ptt = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getPreviewSecs: () => 0,
      getStripFillers: () => true,
      captureVoiceTarget: () => store.captureVoiceTarget(),
      canCommitReply: () => false,
      getSessions: () => store.sessions,
      refreshSessions: async () => store.sessions,
      canRecord: () => true,
      onBeforeRecord: () => {},
      onCommitReply: async () => false,
      onCommitDispatch: async (target, text, opts) => store.dispatchToSession(target, text, opts),
    });
    mockHandlers.transcribe = async () => ({
      text: 'And restart the worker.',
      inference_ms: 20,
      duration_ms: 700,
      language: 'en',
    });
    await ptt.startExternal();
    ptt.stopExternal();
    await flushMicrotasks(15);

    dispatches = fetchLog.filter((r) => r.url.endsWith('/dispatch/send'));
    assert.equal(dispatches.length, 1);
    assert.equal(dispatches[0].body.peer, 'agent-beta');
    assert.equal(dispatches[0].body.text, 'And restart the worker.');

    // 4. User explicitly clicks Chat Gamma (and then Alpha) -> subsequent unaddressed speech routes to clicked chat!
    store.selectChatSession('agent-gamma');
    assert.equal(store.stickyTarget, null, 'clicking another chat thread clears conflicting sticky');
    fetchLog = [];
    mockHandlers.transcribe = async () => ({
      text: 'Status update please.',
      inference_ms: 20,
      duration_ms: 700,
      language: 'en',
    });
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    await flushMicrotasks(15);

    dispatches = fetchLog.filter((r) => r.url.endsWith('/dispatch/send'));
    assert.equal(dispatches.length, 1);
    assert.equal(dispatches[0].body.peer, 'agent-gamma');
    assert.equal(dispatches[0].body.text, 'Status update please.');

    // Clicking back to Alpha after talking to Gamma -> PTT routes to Alpha
    ptt.destroy();
    const ptt2 = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getPreviewSecs: () => 0,
      getStripFillers: () => true,
      captureVoiceTarget: () => store.captureVoiceTarget(),
      canCommitReply: () => false,
      getSessions: () => store.sessions,
      refreshSessions: async () => store.sessions,
      canRecord: () => true,
      onBeforeRecord: () => {},
      onCommitReply: async () => false,
      onCommitDispatch: async (target, text, opts) => store.dispatchToSession(target, text, opts),
    });
    store.selectChatSession('agent-alpha');
    fetchLog = [];
    mockHandlers.transcribe = async () => ({
      text: 'Back to alpha now.',
      inference_ms: 20,
      duration_ms: 700,
      language: 'en',
    });
    await ptt2.startExternal();
    ptt2.stopExternal();
    await flushMicrotasks(15);

    dispatches = fetchLog.filter((r) => r.url.endsWith('/dispatch/send'));
    assert.equal(dispatches.length, 1);
    assert.equal(dispatches[0].body.peer, 'agent-alpha');
    assert.equal(dispatches[0].body.text, 'Back to alpha now.');

    ptt2.destroy();
    store.destroy();
  });

  it('keeps explicit user pill pin taking precedence over sticky while letting fresher sticky beat auto-pin in direct PttController snapshots', async () => {
    const alpha = makeSession('agent-alpha', { title: 'Alpha' });
    const beta = makeSession('agent-beta', { title: 'Beta' });
    mockHandlers.sessions = async () => [alpha, beta];

    const store = new VoxLoopStore();
    store.sessions = [alpha, beta];
    store.setPinnedDispatchTarget(alpha); // explicit user pill pin (NOT auto-pin)
    store.setStickyTarget('agent-beta', 'voxloop', 'Beta');

    mockHandlers.transcribe = async () => ({
      text: 'Keep going on alpha.',
      inference_ms: 20,
      duration_ms: 600,
      language: 'en',
    });
    mockHandlers.matchDispatch = async () => ({
      matched: null,
      candidates: [],
      cleaned_body: 'Keep going on alpha.',
      explicit_address: false,
      routed_by: 'none',
    });

    // Explicit pill pin still beats sticky in Hands-Free
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    await flushMicrotasks(15);
    let dispatches = fetchLog.filter((r) => r.url.endsWith('/dispatch/send'));
    assert.equal(dispatches.length, 1);
    assert.equal(dispatches[0].body.peer, 'agent-alpha');

    // Direct PttController snapshot with pinnedDispatchTargetIsAuto=true + fresher sticky -> routes to sticky Beta
    const pttCommitted = [];
    const now = Date.now();
    const ptt = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getPreviewSecs: () => 0,
      getStripFillers: () => true,
      captureVoiceTarget: () => ({
        composerMode: 'dispatch',
        replyMessage: null,
        hardPinnedSession: null,
        pinnedDispatchTarget: alpha,
        pinnedDispatchTargetIsAuto: true,
        pinnedDispatchTargetSetAt: now - 30_000,
        stickyTarget: {
          peer: 'agent-beta',
          source: 'voxloop',
          label: 'Beta',
          setAt: now - 5_000,
          expiresAt: now + 295_000,
        },
        stickySession: beta,
        capturedAt: now,
      }),
      canCommitReply: () => false,
      getSessions: () => [alpha, beta],
      refreshSessions: async () => [alpha, beta],
      canRecord: () => true,
      onBeforeRecord: () => {},
      onCommitReply: async () => false,
      onCommitDispatch: async (target, text, opts) => {
        pttCommitted.push({ peer: target.peer, text, routingNote: opts?.routingNote });
        return true;
      },
    });

    await ptt.startExternal();
    ptt.stopExternal();
    await flushMicrotasks(15);

    assert.deepEqual(pttCommitted, [
      { peer: 'agent-beta', text: 'Keep going on alpha.', routingNote: '5m lock' },
    ]);

    ptt.destroy();
    store.destroy();
  });
});
