import assert from 'node:assert/strict';
import { after, afterEach, before, beforeEach, describe, it } from 'node:test';
import { createServer } from 'vite';

// Minimal browser globals so store.svelte.ts, ptt.svelte.ts, and vad.svelte.ts run natively in Node.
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
let PttController;
let ContinuousVadEngine;
let STICKY_TARGET_TTL_MS;
let FRESH_NOTIFY_WINDOW_MS;
let isNotifyFreshForAutoReply;
let shouldStickyOverrideNotify;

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
          : { text: 'Yes, go ahead', inference_ms: 42, duration_ms: 1200, language: 'en' };
      return jsonResp(payload);
    }

    if (urlStr.includes('/dispatch/match')) {
      const payload =
        typeof mockHandlers.matchDispatch === 'function'
          ? await mockHandlers.matchDispatch(parsedBody)
          : { matched: null, candidates: [], cleaned_body: parsedBody?.transcript ?? '', explicit_address: false };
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
          spoken_text: 'Question?',
          lang: 'en',
          voice_id: 'us_warm_female',
          choices: [],
          reply_text: parsedBody?.text ?? '',
          reply_via: parsedBody?.via ?? 'voice',
          created_at: '2026-12-18T22:26:21.000Z',
          replied_at: new Date().toISOString(),
        },
      });
    }

    const dismissMatch = urlStr.match(/\/messages\/([^/]+)\/dismiss$/);
    if (dismissMatch) {
      return jsonResp({ ok: true });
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
    created_at: '2026-12-18T22:26:21.000Z',
    ...overrides,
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
    last_seen_at: '2026-12-18T22:26:00.000Z',
    ...overrides,
  };
}

let activeCleanups = [];

function trackCleanup(fn) {
  activeCleanups.push(fn);
}

function wireStoreAndPtt(previewSecs = 0) {
  const store = new VoxLoopStore();
  store.updateSettings({ previewSecs });

  const ptt = new PttController({
    getBaseUrl: () => store.baseUrl,
    getPreviewSecs: () => store.settings.previewSecs,
    getStripFillers: () => store.settings.stripFillers,
    getVerifySpeaker: () => false,
    captureVoiceTarget: () => store.captureVoiceTarget(),
    canCommitReply: (target) => store.canCommitLockedReply(target),
    getLockedReplyStatus: (target) =>
      target ? (store.getMessageById(target.id)?.status ?? null) : null,
    onNotice: (text, tone) => store.showToast(text, tone ?? 'info'),
    getSessions: () => store.sessions,
    refreshSessions: () => store.refreshSessions(),
    canRecord: () => store.canCompose,
    onBeforeRecord: () => {},
    onCommitReply: async (text, via, lockedTarget) =>
      lockedTarget
        ? store.replyToLockedMessage(lockedTarget, text, via)
        : store.replyToActive(text, via),
    onCommitDispatch: async (target, text, opts) => store.dispatchToSession(target, text, opts),
    onUnpinSession: () => {
      store.unpinSession();
      store.showToast('Session unpinned', 'info');
    },
  });

  store.setExternalVoiceCaptureProvider(() => ptt.lockedCapture);
  trackCleanup(() => {
    ptt.destroy();
    store.destroy();
  });
  return { store, ptt };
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

function makeSpeechFrame(len = 1024, sampleRate = 16000, amp = 0.25) {
  const frame = new Float32Array(len);
  for (let i = 0; i < len; i += 1) {
    // 260 Hz fundamental + 520 Hz harmonic: steady sub-frames, low crest factor, speech-band ZCR (~0.032)
    frame[i] =
      amp * Math.sin((2 * Math.PI * 260 * i) / sampleRate) +
      amp * 0.4 * Math.sin((2 * Math.PI * 520 * i) / sampleRate);
  }
  return frame;
}

function makeSilenceFrame(len = 1024) {
  return new Float32Array(len);
}

before(async () => {
  viteServer = await createServer({
    root: new URL('..', import.meta.url).pathname,
    server: { middlewareMode: true },
    appType: 'custom',
    logLevel: 'silent',
  });
  const typesMod = await viteServer.ssrLoadModule('/src/lib/types.ts');
  const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
  const pttMod = await viteServer.ssrLoadModule('/src/lib/ptt.svelte.ts');
  const vadMod = await viteServer.ssrLoadModule('/src/lib/vad.svelte.ts');
  STICKY_TARGET_TTL_MS = typesMod.STICKY_TARGET_TTL_MS;
  FRESH_NOTIFY_WINDOW_MS = typesMod.FRESH_NOTIFY_WINDOW_MS;
  isNotifyFreshForAutoReply = typesMod.isNotifyFreshForAutoReply;
  shouldStickyOverrideNotify = typesMod.shouldStickyOverrideNotify;
  VoxLoopStore = storeMod.VoxLoopStore;
  PttController = pttMod.PttController;
  ContinuousVadEngine = vadMod.ContinuousVadEngine;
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
  while (activeCleanups.length > 0) {
    const fn = activeCleanups.pop();
    try {
      fn();
    } catch {
      // ignore
    }
  }
});

describe('Recording-start reply target locking', () => {
  it('locks PTT reply to Message A when Message B arrives mid-recording', async () => {
    const { store, ptt } = wireStoreAndPtt(0);
    const msgA = makeMessage({
      id: 'msg-a',
      mode: 'ask',
      agent_peer: 'session-a',
      session_title: 'Session A',
      created_at: '2026-12-18T22:26:21.000Z',
    });
    const msgB = makeMessage({
      id: 'msg-b',
      mode: 'ask',
      agent_peer: 'session-b',
      session_title: 'Session B',
      spoken_text: 'Different question',
      created_at: '2026-12-18T22:26:33.000Z',
    });

    store.messages = [msgA];
    store.selectedMessageId = null; // implicit activeMessage = msgA
    store.sessions = [makeSession('session-a'), makeSession('session-b')];

    mockHandlers.transcribe = () => ({
      text: 'Yes, deploy it now',
      inference_ms: 35,
      duration_ms: 900,
      language: 'en',
    });
    mockHandlers.matchDispatch = () => ({
      matched: null,
      candidates: [],
      cleaned_body: 'Yes, deploy it now',
      explicit_address: false,
    });
    mockHandlers.sessions = () => store.sessions;

    await ptt.startExternal();
    assert.equal(ptt.phase, 'recording');
    assert.equal(ptt.lockedCapture?.replyMessage?.id, 'msg-a');

    // Message B arrives from another session mid-recording
    store.applyStreamEvent({
      type: 'message_created',
      message: msgB,
      unread_count: 2,
    });

    // Selection must NOT jump to msg-b while recording is locked
    assert.equal(store.activeMessage?.id, 'msg-a');

    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'idle');

    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(replyCalls.length, 1);
    assert.match(replyCalls[0].url, /\/messages\/msg-a\/reply$/);
    assert.equal(replyCalls[0].body.text, 'Yes, deploy it now');
    assert.equal(dispatchCalls.length, 0);

    ptt.destroy();
    store.destroy();
  });

  it('prevents the 22:26 notify-auto-dismiss + older-sticky hijack (active speaker)', async () => {
    const { store, ptt } = wireStoreAndPtt(0);
    store.activeSpeakerDeviceId = store.deviceId; // this client is the active speaker

    const claudeSession = makeSession('claude-main-ws', { title: 'Claude Main' });
    const agySession = makeSession('agy-scratch-8d03', { title: 'Agy Scratch' });
    store.sessions = [claudeSession, agySession];

    // Earlier dispatch to agy-scratch-8d03 set sticky lock 21s ago
    const now = Date.now();
    const stickySetAt = now - 21_000;
    store.setStickyTarget('agy-scratch-8d03', 'voxloop', 'Agy Scratch', stickySetAt);

    // 5s ago: claude-main-ws sends a BRAND-NEW fresh notify card (newer than sticky.setAt and <=60s old!)
    const msgClaude = makeMessage({
      id: 'msg-01MA5M6VMV898TA26FQ093FNMS',
      mode: 'notify',
      agent_peer: 'claude-main-ws',
      session_title: 'Claude Main',
      spoken_text: 'The Growth session confirmed you asked for the single bar.',
      created_at: new Date(now - 5_000).toISOString(),
    });
    store.applyStreamEvent({
      type: 'message_created',
      message: msgClaude,
      unread_count: 1,
    });
    assert.equal(store.activeMessage?.id, msgClaude.id);

    mockHandlers.transcribe = () => ({
      text: 'Yes, I asked for this replacement. The single bar is working fine now.',
      inference_ms: 48,
      duration_ms: 2100,
      language: 'en',
    });
    let capturedMatchBody = null;
    mockHandlers.matchDispatch = (body) => {
      capturedMatchBody = body;
      return {
        matched: { session: claudeSession, score: 0.7, reason: 'active_notify' },
        candidates: [],
        cleaned_body: body.transcript,
        explicit_address: false,
      };
    };
    mockHandlers.sessions = () => store.sessions;
    mockHandlers.reply = (msgId, body) => ({
      message: { ...msgClaude, id: msgId, status: 'replied', reply_text: body.text },
    });

    // 22:26:26Z: Milan starts recording his reply to claude-main-ws
    await ptt.startExternal();
    assert.equal(ptt.lockedCapture?.replyMessage?.id, msgClaude.id);

    // 22:26:33Z (mid-recording): agy-scratch-8d03 sends a new notify card
    const msgAgy = makeMessage({
      id: 'msg-01MA5M76ESS6PZBPEYGJNSVMPS',
      mode: 'notify',
      agent_peer: 'agy-scratch-8d03',
      session_title: 'Agy Scratch',
      spoken_text: 'Finished checking logs.',
      created_at: '2026-12-18T22:26:33.049Z',
    });
    store.applyStreamEvent({
      type: 'message_created',
      message: msgAgy,
      unread_count: 2,
    });

    // claude-main-ws notify card MUST NOT have been auto-dismissed while locked!
    assert.equal(store.getMessageById(msgClaude.id)?.status, 'waiting');
    assert.equal(fetchLog.filter((c) => c.url.includes('/dismiss')).length, 0);

    // 22:26:34Z: recording finishes
    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'idle');

    // Matcher received LOCKED claude-main-ws peer, NOT agy-scratch-8d03!
    assert.equal(capturedMatchBody?.active_notify_peer, 'claude-main-ws');

    // Reply went to claude-main-ws's message, NEVER dispatched to agy-scratch-8d03!
    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(replyCalls.length, 1);
    assert.match(replyCalls[0].url, new RegExp(`/messages/${msgClaude.id}/reply$`));
    assert.equal(dispatchCalls.length, 0);
    assert.equal(store.getMessageById(msgAgy.id)?.status, 'waiting');

    ptt.destroy();
    store.destroy();
  });

  it('falls back cleanly to dispatch to locked peer if another device auto-dismissed locked notify mid-recording', async () => {
    const { store, ptt } = wireStoreAndPtt(0);
    const claudeSession = makeSession('claude-main-ws', { title: 'Claude Main' });
    const agySession = makeSession('agy-scratch-8d03', { title: 'Agy Scratch' });
    store.sessions = [claudeSession, agySession];

    const msgClaude = makeMessage({
      id: 'msg-claude-remote-dismiss',
      mode: 'notify',
      agent_peer: 'claude-main-ws',
      session_title: 'Claude Main',
      created_at: new Date(Date.now() - 5_000).toISOString(),
    });
    store.messages = [msgClaude];
    store.selectedMessageId = msgClaude.id;

    mockHandlers.transcribe = () => ({
      text: 'Yes, I asked for this replacement.',
      inference_ms: 40,
      duration_ms: 1500,
      language: 'en',
    });
    mockHandlers.matchDispatch = (body) => ({
      matched: null,
      candidates: [],
      cleaned_body: body.transcript,
      explicit_address: false,
    });
    mockHandlers.sessions = () => store.sessions;

    await ptt.startExternal();
    assert.equal(ptt.lockedCapture?.replyMessage?.id, msgClaude.id);

    // Another device received agy-scratch-8d03 notify and auto-dismissed msgClaude on the server
    const msgAgy = makeMessage({
      id: 'msg-agy-new',
      mode: 'notify',
      agent_peer: 'agy-scratch-8d03',
      session_title: 'Agy Scratch',
      created_at: new Date().toISOString(),
    });
    store.applyStreamEvent({ type: 'message_created', message: msgAgy, unread_count: 2 });
    store.applyStreamEvent({
      type: 'message_dismissed',
      id: msgClaude.id,
      unread_count: 1,
    });
    assert.equal(store.getMessageById(msgClaude.id)?.status, 'dismissed');

    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'idle');

    // Must dispatch cleanly to locked claude-main-ws peer, NEVER hijack to msgAgy / agy-scratch-8d03!
    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(replyCalls.length, 0);
    assert.equal(dispatchCalls.length, 1);
    assert.equal(dispatchCalls[0].body.peer, 'claude-main-ws');
    assert.equal(dispatchCalls[0].body.text, 'Yes, I asked for this replacement.');
    assert.equal(store.getMessageById(msgAgy.id)?.status, 'waiting');

    ptt.destroy();
    store.destroy();
  });

  it('allows explicit fuzzy routing to override locked target even when Message B arrives mid-recording', async () => {
    const { store, ptt } = wireStoreAndPtt(0);
    const sessionA = makeSession('session-a', { title: 'Session A' });
    const sessionB = makeSession('session-b', { title: 'Session B' });
    const sessionC = makeSession('session-c', { title: 'Session C' });
    store.sessions = [sessionA, sessionB, sessionC];

    const msgA = makeMessage({ id: 'msg-a', mode: 'ask', agent_peer: 'session-a' });
    const msgB = makeMessage({
      id: 'msg-b',
      mode: 'notify',
      agent_peer: 'session-b',
      created_at: '2026-12-18T22:26:33.000Z',
    });
    store.messages = [msgA];
    store.selectedMessageId = msgA.id;

    mockHandlers.transcribe = () => ({
      text: 'Session C, check the build',
      inference_ms: 30,
      duration_ms: 1100,
      language: 'en',
    });
    mockHandlers.matchDispatch = () => ({
      matched: { session: sessionC, score: 0.96, reason: 'explicit_address' },
      candidates: [],
      address_phrase: 'Session C',
      cleaned_body: 'check the build',
      explicit_address: true,
    });
    mockHandlers.sessions = () => store.sessions;

    await ptt.startExternal();
    store.applyStreamEvent({ type: 'message_created', message: msgB, unread_count: 2 });
    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'idle');

    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(replyCalls.length, 0);
    assert.equal(dispatchCalls.length, 1);
    assert.equal(dispatchCalls[0].body.peer, 'session-c');
    assert.equal(dispatchCalls[0].body.text, 'check the build');

    ptt.destroy();
    store.destroy();
  });

  it('locks Hands-Free VAD target at speech onset before Message B arrives mid-utterance', async () => {
    const store = new VoxLoopStore();
    store.activeSpeakerDeviceId = store.deviceId;
    store.updateSettings({ handsFreeSilenceMs: 2000, handsFreeSensitivity: 'medium' });

    const claudeSession = makeSession('claude-main-ws', { title: 'Claude Main' });
    const agySession = makeSession('agy-scratch-8d03', { title: 'Agy Scratch' });
    store.sessions = [claudeSession, agySession];

    // Earlier sticky lock for agy-scratch-8d03 21s ago
    const now = Date.now();
    const stickySetAt = now - 21_000;
    store.setStickyTarget('agy-scratch-8d03', 'voxloop', 'Agy Scratch', stickySetAt);

    // Newer fresh notify from claude-main-ws 5s ago
    const msgClaude = makeMessage({
      id: 'msg-vad-claude',
      mode: 'notify',
      agent_peer: 'claude-main-ws',
      session_title: 'Claude Main',
      created_at: new Date(now - 5_000).toISOString(),
    });
    store.applyStreamEvent({ type: 'message_created', message: msgClaude, unread_count: 1 });

    mockHandlers.transcribe = () => ({
      text: 'Yes, keep the single bar',
      inference_ms: 33,
      duration_ms: 1400,
      language: 'en',
    });
    let capturedMatchBody = null;
    mockHandlers.matchDispatch = (body) => {
      capturedMatchBody = body;
      return {
        matched: null,
        candidates: [],
        cleaned_body: body.transcript,
        explicit_address: false,
      };
    };
    mockHandlers.sessions = () => store.sessions;
    mockHandlers.reply = (msgId, body) => ({
      message: { ...msgClaude, id: msgId, status: 'replied', reply_text: body.text },
    });

    const vad = new ContinuousVadEngine({
      getSilenceMs: () => store.settings.handsFreeSilenceMs,
      getSensitivity: () => store.settings.handsFreeSensitivity,
      isAgentSpeaking: () => false,
      onSpeechStart: () => {
        store.beginHandsFreeSpeech();
      },
      onSpeechCancel: () => {
        store.cancelHandsFreeSpeech();
      },
      onUtterance: (wavBlob) => {
        store.enqueueHandsFreeUtterance(wavBlob);
      },
    });
    trackCleanup(() => {
      vad.destroy();
      store.destroy();
    });

    await vad.start();
    assert.equal(vad.phase, 'listening');

    const processor = FakeAudioContext.lastProcessor;
    assert.ok(processor?.onaudioprocess, 'expected ScriptProcessorNode onaudioprocess');

    const speechFrame = makeSpeechFrame(1024, 16000, 0.25);
    const silenceFrame = makeSilenceFrame(1024);

    // 5 frames * 64ms = 320ms >= ONSET_MIN_MS (256ms) -> triggers onSpeechStart!
    for (let i = 0; i < 5; i += 1) {
      processor.onaudioprocess({ inputBuffer: { getChannelData: () => speechFrame } });
    }
    assert.equal(vad.phase, 'speaking');
    assert.equal(store.handsFreeLockedCapture?.replyMessage?.id, msgClaude.id);

    // Message B arrives from agy-scratch-8d03 BEFORE speech ends!
    const msgAgy = makeMessage({
      id: 'msg-vad-agy',
      mode: 'notify',
      agent_peer: 'agy-scratch-8d03',
      session_title: 'Agy Scratch',
      created_at: '2026-12-18T22:26:33.049Z',
    });
    store.applyStreamEvent({ type: 'message_created', message: msgAgy, unread_count: 2 });

    // Locked notify card must stay waiting & selected
    assert.equal(store.getMessageById(msgClaude.id)?.status, 'waiting');
    assert.equal(store.activeMessage?.id, msgClaude.id);

    // Feed silence frames until 2000ms silence triggers finalizeUtterance -> onUtterance
    for (let i = 0; i < 34; i += 1) {
      processor.onaudioprocess({ inputBuffer: { getChannelData: () => silenceFrame } });
    }

    await waitUntil(() => store.lastHandsFreeSent !== null);

    assert.equal(capturedMatchBody?.active_notify_peer, 'claude-main-ws');
    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(replyCalls.length, 1);
    assert.match(replyCalls[0].url, /\/messages\/msg-vad-claude\/reply$/);
    assert.equal(replyCalls[0].body.text, 'Yes, keep the single bar');
    assert.equal(dispatchCalls.length, 0);

    vad.destroy();
    store.destroy();
  });

  it('keeps preview locked to Message A when Message B arrives, and cancels cleanly if Message A is answered elsewhere', async () => {
    // Part A: Message B arrives during preview -> does NOT cancel and still sends to Message A
    {
      const { store, ptt } = wireStoreAndPtt(5);
      const msgA = makeMessage({ id: 'msg-prev-a', mode: 'ask', agent_peer: 'session-a' });
      const msgB = makeMessage({
        id: 'msg-prev-b',
        mode: 'ask',
        agent_peer: 'session-b',
        created_at: '2026-12-18T22:26:35.000Z',
      });
      store.messages = [msgA];
      store.selectedMessageId = msgA.id;
      store.sessions = [makeSession('session-a'), makeSession('session-b')];

      mockHandlers.transcribe = () => ({
        text: 'Ship it',
        inference_ms: 25,
        duration_ms: 700,
        language: 'en',
      });
      mockHandlers.matchDispatch = () => ({
        matched: null,
        candidates: [],
        cleaned_body: 'Ship it',
        explicit_address: false,
      });
      mockHandlers.sessions = () => store.sessions;

      await ptt.startExternal();
      ptt.stopExternal();
      await waitUntil(() => ptt.phase === 'preview');
      assert.equal(ptt.previewMode, 'reply');
      assert.equal(ptt.lockedCapture?.replyMessage?.id, 'msg-prev-a');

      // Message B arrives AND user clicks Message B during preview countdown
      store.applyStreamEvent({ type: 'message_created', message: msgB, unread_count: 2 });
      store.selectMessage('msg-prev-b');
      assert.equal(store.activeMessage?.id, 'msg-prev-b');

      // Stale-preview guard checks locked message, so it remains committable!
      assert.equal(store.canCommitLockedReply(ptt.lockedCapture?.replyMessage), true);

      await ptt.commitPreview();
      assert.equal(ptt.phase, 'idle');

      const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
      assert.equal(replyCalls.length, 1);
      assert.match(replyCalls[0].url, /\/messages\/msg-prev-a\/reply$/);

      ptt.destroy();
      store.destroy();
    }

    // Part B: Message A is answered on Android during preview -> cancels cleanly, never sends to Message B
    {
      installMockFetch();
      const { store, ptt } = wireStoreAndPtt(5);
      const msgA = makeMessage({ id: 'msg-prev-a2', mode: 'ask', agent_peer: 'session-a' });
      const msgB = makeMessage({
        id: 'msg-prev-b2',
        mode: 'ask',
        agent_peer: 'session-b',
        created_at: '2026-12-18T22:26:35.000Z',
      });
      store.messages = [msgA];
      store.selectedMessageId = msgA.id;
      store.sessions = [makeSession('session-a'), makeSession('session-b')];

      mockHandlers.transcribe = () => ({
        text: 'Ship it',
        inference_ms: 25,
        duration_ms: 700,
        language: 'en',
      });
      mockHandlers.matchDispatch = () => ({
        matched: null,
        candidates: [],
        cleaned_body: 'Ship it',
        explicit_address: false,
      });
      mockHandlers.sessions = () => store.sessions;

      await ptt.startExternal();
      ptt.stopExternal();
      await waitUntil(() => ptt.phase === 'preview');

      // Message B arrives, and Message A is answered on Android
      store.applyStreamEvent({ type: 'message_created', message: msgB, unread_count: 2 });
      store.applyStreamEvent({
        type: 'message_replied',
        message: { ...msgA, status: 'replied', reply_text: 'Answered on Android' },
        unread_count: 1,
      });

      // Stale-preview guard sees locked message A is no longer committable
      assert.equal(store.canCommitLockedReply(ptt.lockedCapture?.replyMessage), false);

      // Even if commitPreview() races before the reactive effect runs, commitPreview cancels cleanly!
      await ptt.commitPreview();
      assert.equal(ptt.phase, 'idle');
      assert.equal(fetchLog.filter((c) => c.url.includes('/reply')).length, 0);
      assert.equal(fetchLog.filter((c) => c.url.endsWith('/dispatch/send')).length, 0);

      ptt.destroy();
      store.destroy();
    }
  });

  it('enforces sticky lock timestamp and freshness invariants', async () => {
    const now = Date.parse('2026-12-18T22:26:30.000Z');
    const stickySetAt = now - 25_000; // 22:26:05Z
    const sticky = {
      peer: 'agy-scratch-8d03',
      source: 'voxloop',
      label: 'Agy Scratch',
      setAt: stickySetAt,
      expiresAt: stickySetAt + STICKY_TARGET_TTL_MS,
    };

    const newerFreshNotify = makeMessage({
      mode: 'notify',
      agent_peer: 'claude-main-ws',
      created_at: new Date(now - 9_000).toISOString(), // newer than sticky.setAt AND <=60s
    });
    const olderNotify = makeMessage({
      mode: 'notify',
      agent_peer: 'claude-main-ws',
      created_at: new Date(now - 40_000).toISOString(), // older than sticky.setAt
    });
    const samePeerNotify = makeMessage({
      mode: 'notify',
      agent_peer: 'agy-scratch-8d03',
      created_at: new Date(now - 120_000).toISOString(),
    });

    assert.equal(shouldStickyOverrideNotify(sticky, newerFreshNotify, now), false);
    assert.equal(shouldStickyOverrideNotify(sticky, olderNotify, now), true);
    assert.equal(shouldStickyOverrideNotify(sticky, samePeerNotify, now), false);

    // Stale notify (>60s) from another peer MUST yield to sticky even if created AFTER sticky.setAt
    const laterNow = stickySetAt + 240_000; // 4 minutes after sticky.setAt (still inside 5m TTL)
    const newerButStaleNotify = makeMessage({
      mode: 'notify',
      agent_peer: 'claude-main-ws',
      created_at: new Date(stickySetAt + 120_000).toISOString(), // 2m after sticky, 2m old at laterNow
    });
    assert.equal(shouldStickyOverrideNotify(sticky, newerButStaleNotify, laterNow), true);

    // End-to-end check: older stale notify yields to active 5m sticky target
    const { store, ptt } = wireStoreAndPtt(0);
    const claudeSession = makeSession('claude-main-ws');
    const agySession = makeSession('agy-scratch-8d03');
    store.sessions = [claudeSession, agySession];
    const wallNow = Date.now();
    const wallStickySetAt = wallNow - 30_000;
    const wallOlderNotify = makeMessage({
      mode: 'notify',
      agent_peer: 'claude-main-ws',
      created_at: new Date(wallNow - 45_000).toISOString(),
    });
    store.messages = [wallOlderNotify];
    store.selectedMessageId = wallOlderNotify.id;
    store.setStickyTarget('agy-scratch-8d03', 'voxloop', 'Agy Scratch', wallStickySetAt);

    mockHandlers.transcribe = () => ({
      text: 'Also check the other test',
      inference_ms: 22,
      duration_ms: 800,
      language: 'en',
    });
    mockHandlers.matchDispatch = () => ({
      matched: null,
      candidates: [],
      cleaned_body: 'Also check the other test',
      explicit_address: false,
    });
    mockHandlers.sessions = () => store.sessions;

    await ptt.startExternal();
    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'idle');

    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(dispatchCalls.length, 1);
    assert.equal(dispatchCalls[0].body.peer, 'agy-scratch-8d03');

    ptt.destroy();
    store.destroy();
  });

  it('keeps dispatch/sticky target locked when a new notify arrives mid-recording', async () => {
    const { store, ptt } = wireStoreAndPtt(0);
    const sessionA = makeSession('session-a', { title: 'Session A' });
    const sessionB = makeSession('session-b', { title: 'Session B' });
    store.sessions = [sessionA, sessionB];
    store.messages = []; // dispatch mode (no waiting card)
    store.setStickyTarget('session-a', 'voxloop', 'Session A');

    mockHandlers.transcribe = () => ({
      text: 'Check the logs',
      inference_ms: 28,
      duration_ms: 900,
      language: 'en',
    });
    mockHandlers.matchDispatch = () => ({
      matched: null,
      candidates: [],
      cleaned_body: 'Check the logs',
      explicit_address: false,
    });
    mockHandlers.sessions = () => store.sessions;

    await ptt.startExternal();
    assert.equal(ptt.lockedCapture?.composerMode, 'dispatch');
    assert.equal(ptt.lockedCapture?.stickyTarget?.peer, 'session-a');

    // Session B sends a waiting notify mid-recording
    const msgB = makeMessage({
      id: 'msg-b-mid-dispatch',
      mode: 'notify',
      agent_peer: 'session-b',
      created_at: new Date().toISOString(),
    });
    store.applyStreamEvent({ type: 'message_created', message: msgB, unread_count: 1 });

    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'idle');

    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(replyCalls.length, 0);
    assert.equal(dispatchCalls.length, 1);
    assert.equal(dispatchCalls[0].body.peer, 'session-a');
    assert.equal(dispatchCalls[0].body.text, 'Check the logs');

    ptt.destroy();
    store.destroy();
  });

  it('locks click-to-record mic toggle target at pointerdown before Message B arrives', async () => {
    const { store, ptt } = wireStoreAndPtt(0);
    const msgA = makeMessage({
      id: 'msg-click-a',
      mode: 'ask',
      agent_peer: 'session-a',
      session_title: 'Session A',
    });
    const msgB = makeMessage({
      id: 'msg-click-b',
      mode: 'notify',
      agent_peer: 'session-b',
      session_title: 'Session B',
      created_at: '2026-12-18T22:26:35.000Z',
    });
    store.messages = [msgA];
    store.selectedMessageId = msgA.id;
    store.sessions = [makeSession('session-a'), makeSession('session-b')];

    mockHandlers.transcribe = () => ({
      text: 'Looks good to me',
      inference_ms: 20,
      duration_ms: 850,
      language: 'en',
    });
    mockHandlers.matchDispatch = () => ({
      matched: null,
      candidates: [],
      cleaned_body: 'Looks good to me',
      explicit_address: false,
    });
    mockHandlers.sessions = () => store.sessions;

    const fakePointerEvent = { button: 0, pointerType: 'mouse', pointerId: 1, currentTarget: null };
    await ptt.onPointerDown(fakePointerEvent);
    ptt.onPointerUp(); // quick tap enters toggle-locked recording
    assert.equal(ptt.phase, 'recording');
    assert.equal(ptt.toggleLocked, true);
    assert.equal(ptt.lockedCapture?.replyMessage?.id, 'msg-click-a');

    // Message B arrives mid-recording
    store.applyStreamEvent({ type: 'message_created', message: msgB, unread_count: 2 });

    // Second tap stops recording
    await ptt.onPointerDown(fakePointerEvent);
    await waitUntil(() => ptt.phase === 'idle');

    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    assert.equal(replyCalls.length, 1);
    assert.match(replyCalls[0].url, /\/messages\/msg-click-a\/reply$/);
    assert.equal(fetchLog.filter((c) => c.url.endsWith('/dispatch/send')).length, 0);
  });

  it('hands-free VAD falls back to locked peer dispatch on remote notify dismiss and honors explicit override', async () => {
    // Part A: remote auto-dismiss of locked notify mid-utterance dispatches to locked peer
    {
      const store = new VoxLoopStore();
      store.updateSettings({ handsFreeSilenceMs: 2000, handsFreeSensitivity: 'medium' });
      const claudeSession = makeSession('claude-main-ws', { title: 'Claude Main' });
      const agySession = makeSession('agy-scratch-8d03', { title: 'Agy Scratch' });
      store.sessions = [claudeSession, agySession];

      const msgClaude = makeMessage({
        id: 'msg-vad-remote-claude',
        mode: 'notify',
        agent_peer: 'claude-main-ws',
        session_title: 'Claude Main',
        created_at: new Date(Date.now() - 5_000).toISOString(),
      });
      store.messages = [msgClaude];
      store.selectedMessageId = msgClaude.id;

      mockHandlers.transcribe = () => ({
        text: 'Confirmed, looks great',
        inference_ms: 25,
        duration_ms: 1000,
        language: 'en',
      });
      mockHandlers.matchDispatch = () => ({
        matched: null,
        candidates: [],
        cleaned_body: 'Confirmed, looks great',
        explicit_address: false,
      });
      mockHandlers.sessions = () => store.sessions;

      const vad = new ContinuousVadEngine({
        getSilenceMs: () => store.settings.handsFreeSilenceMs,
        getSensitivity: () => store.settings.handsFreeSensitivity,
        isAgentSpeaking: () => false,
        onSpeechStart: () => store.beginHandsFreeSpeech(),
        onSpeechCancel: () => store.cancelHandsFreeSpeech(),
        onUtterance: (wavBlob) => store.enqueueHandsFreeUtterance(wavBlob),
      });
      trackCleanup(() => {
        vad.destroy();
        store.destroy();
      });

      await vad.start();
      const processor = FakeAudioContext.lastProcessor;
      const speechFrame = makeSpeechFrame(1024, 16000, 0.25);
      const silenceFrame = makeSilenceFrame(1024);

      for (let i = 0; i < 5; i += 1) {
        processor.onaudioprocess({ inputBuffer: { getChannelData: () => speechFrame } });
      }
      assert.equal(vad.phase, 'speaking');

      // Message B arrives and another device dismisses msgClaude remotely
      const msgAgy = makeMessage({
        id: 'msg-vad-remote-agy',
        mode: 'notify',
        agent_peer: 'agy-scratch-8d03',
        created_at: '2026-12-18T22:26:33.049Z',
      });
      store.applyStreamEvent({ type: 'message_created', message: msgAgy, unread_count: 2 });
      store.applyStreamEvent({ type: 'message_dismissed', id: msgClaude.id, unread_count: 1 });

      for (let i = 0; i < 34; i += 1) {
        processor.onaudioprocess({ inputBuffer: { getChannelData: () => silenceFrame } });
      }
      await waitUntil(() => store.lastHandsFreeSent !== null);

      const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
      assert.equal(fetchLog.filter((c) => c.url.includes('/reply')).length, 0);
      assert.equal(dispatchCalls.length, 1);
      assert.equal(dispatchCalls[0].body.peer, 'claude-main-ws');
    }

    // Part B: explicit address during Hands-Free VAD still overrides locked target
    {
      installMockFetch();
      const store = new VoxLoopStore();
      store.updateSettings({ handsFreeSilenceMs: 2000, handsFreeSensitivity: 'medium' });
      const sessionA = makeSession('session-a');
      const sessionC = makeSession('session-c', { title: 'Session C' });
      store.sessions = [sessionA, sessionC];
      const msgA = makeMessage({ id: 'msg-vad-exp-a', mode: 'ask', agent_peer: 'session-a' });
      store.messages = [msgA];
      store.selectedMessageId = msgA.id;

      mockHandlers.transcribe = () => ({
        text: 'Session C, check the build',
        inference_ms: 25,
        duration_ms: 1000,
        language: 'en',
      });
      mockHandlers.matchDispatch = () => ({
        matched: { session: sessionC, score: 0.95, reason: 'explicit_address' },
        candidates: [],
        address_phrase: 'Session C',
        cleaned_body: 'check the build',
        explicit_address: true,
      });
      mockHandlers.sessions = () => store.sessions;

      const vad = new ContinuousVadEngine({
        getSilenceMs: () => store.settings.handsFreeSilenceMs,
        getSensitivity: () => store.settings.handsFreeSensitivity,
        isAgentSpeaking: () => false,
        onSpeechStart: () => store.beginHandsFreeSpeech(),
        onSpeechCancel: () => store.cancelHandsFreeSpeech(),
        onUtterance: (wavBlob) => store.enqueueHandsFreeUtterance(wavBlob),
      });
      trackCleanup(() => {
        vad.destroy();
        store.destroy();
      });

      await vad.start();
      const processor = FakeAudioContext.lastProcessor;
      const speechFrame = makeSpeechFrame(1024, 16000, 0.25);
      const silenceFrame = makeSilenceFrame(1024);

      for (let i = 0; i < 5; i += 1) {
        processor.onaudioprocess({ inputBuffer: { getChannelData: () => speechFrame } });
      }
      for (let i = 0; i < 34; i += 1) {
        processor.onaudioprocess({ inputBuffer: { getChannelData: () => silenceFrame } });
      }
      await waitUntil(() => store.lastHandsFreeSent !== null);

      const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
      assert.equal(dispatchCalls.length, 1);
      assert.equal(dispatchCalls[0].body.peer, 'session-c');
      assert.equal(dispatchCalls[0].body.text, 'check the build');
    }
  });

  it('keeps sticky conversation target alive for 5 minutes and expires it past 5 minutes', () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    const now = Date.now();
    // 4 minutes ago -> still active under 5m TTL
    store.setStickyTarget('session-a', 'voxloop', 'Session A', now - 240_000);
    assert.equal(store.stickyTarget?.expiresAt, now - 240_000 + STICKY_TARGET_TTL_MS);
    assert.equal(store.getActiveStickyTarget()?.peer, 'session-a');

    // 5 minutes + 1s ago -> expired
    store.setStickyTarget('session-a', 'voxloop', 'Session A', now - 301_000);
    assert.equal(store.getActiveStickyTarget(), null);
    assert.equal(store.stickyTarget, null);
  });

  it('evaluates notify freshness strictly against the 60s auto-reply window', () => {
    const now = Date.parse('2026-12-22T12:00:00.000Z');
    assert.equal(
      isNotifyFreshForAutoReply(
        { mode: 'notify', created_at: new Date(now - 30_000).toISOString() },
        now,
      ),
      true,
    );
    assert.equal(
      isNotifyFreshForAutoReply(
        { mode: 'notify', created_at: new Date(now - FRESH_NOTIFY_WINDOW_MS).toISOString() },
        now,
      ),
      true,
    );
    assert.equal(
      isNotifyFreshForAutoReply(
        { mode: 'notify', created_at: new Date(now - FRESH_NOTIFY_WINDOW_MS - 1).toISOString() },
        now,
      ),
      false,
    );
    assert.equal(
      isNotifyFreshForAutoReply(
        { mode: 'ask', created_at: new Date(now - 1_000).toISOString() },
        now,
      ),
      false,
    );
    assert.equal(isNotifyFreshForAutoReply({ mode: 'notify', created_at: 'not-a-date' }, now), false);
    assert.equal(isNotifyFreshForAutoReply(null, now), false);
  });

  it('prevents stale (>60s) notify from hijacking Hands-Free VAD when no sticky is active, falling back to defaultDispatchTarget', async () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    const staleSession = makeSession('agent-stale', { title: 'Agent Stale' });
    const defaultSession = makeSession('agent-default', { nickname: 'DefaultAgent', title: 'Agent Default' });
    store.sessions = [staleSession, defaultSession];
    store.defaultDispatchTarget = 'agent-default';

    // Unanswered notify from 2 minutes ago (>60s stale)
    const staleNotify = makeMessage({
      id: 'msg-stale-notify',
      mode: 'notify',
      agent_peer: 'agent-stale',
      session_title: 'Agent Stale',
      created_at: new Date(Date.now() - 120_000).toISOString(),
    });
    store.messages = [staleNotify];
    store.selectedMessageId = staleNotify.id;

    // Live target baseline must point to defaultDispatchTarget, NOT the stale notify!
    store.beginHandsFreeSpeech();
    assert.equal(store.liveTargetPeer, 'agent-default');
    assert.equal(store.liveTargetLabel, 'DefaultAgent');

    let capturedMatchBody = null;
    mockHandlers.transcribe = () => ({
      text: 'Check the build status please',
      inference_ms: 24,
      duration_ms: 1100,
      language: 'en',
    });
    mockHandlers.matchDispatch = (body) => {
      capturedMatchBody = body;
      return {
        matched: { session: defaultSession, score: 0.5, reason: 'default_target' },
        candidates: [],
        cleaned_body: body.transcript,
        explicit_address: false,
      };
    };
    mockHandlers.sessions = () => store.sessions;

    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    await waitUntil(() => store.lastHandsFreeSent !== null);

    // Stale notify must NOT be passed as active_notify_peer to /dispatch/match
    assert.equal(capturedMatchBody?.active_notify_peer, undefined);
    assert.equal(capturedMatchBody?.active_notify_age_secs, undefined);

    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(replyCalls.length, 0);
    assert.equal(dispatchCalls.length, 1);
    assert.equal(dispatchCalls[0].body.peer, 'agent-default');
    assert.equal(dispatchCalls[0].body.text, 'Check the build status please');
  });

  it('lets 5-minute sticky thread win over a newer but stale (>60s) notify in Hands-Free VAD', async () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    const activeSession = makeSession('agent-alpha', { nickname: 'Alpha' });
    const otherSession = makeSession('agent-beta', { nickname: 'Beta' });
    store.sessions = [activeSession, otherSession];

    const now = Date.now();
    // Sticky thread set 4 minutes ago (still inside 5-minute TTL)
    store.setStickyTarget('agent-alpha', 'voxloop', 'Alpha', now - 240_000);

    // Another agent sent a notify 2 minutes ago (newer than sticky.setAt, but >60s stale)
    const ignoredNotify = makeMessage({
      id: 'msg-ignored-notify',
      mode: 'notify',
      agent_peer: 'agent-beta',
      sender_nickname: 'Beta',
      created_at: new Date(now - 120_000).toISOString(),
    });
    store.messages = [ignoredNotify];
    store.selectedMessageId = ignoredNotify.id;

    store.beginHandsFreeSpeech();
    assert.equal(store.liveTargetPeer, 'agent-alpha');
    assert.equal(store.liveTargetLabel, 'Alpha');

    let capturedMatchBody = null;
    mockHandlers.transcribe = () => ({
      text: 'Go ahead with step two',
      inference_ms: 20,
      duration_ms: 950,
      language: 'en',
    });
    mockHandlers.matchDispatch = (body) => {
      capturedMatchBody = body;
      return {
        matched: null,
        candidates: [],
        cleaned_body: body.transcript,
        explicit_address: false,
      };
    };
    mockHandlers.sessions = () => store.sessions;

    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    await waitUntil(() => store.lastHandsFreeSent !== null);

    assert.equal(capturedMatchBody?.active_notify_peer, undefined);
    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(replyCalls.length, 0);
    assert.equal(dispatchCalls.length, 1);
    assert.equal(dispatchCalls[0].body.peer, 'agent-alpha');
    assert.equal(dispatchCalls[0].body.text, 'Go ahead with step two');
  });

  it('syncs sticky target across devices when SSE message_replied or dispatch_sent arrives', () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    const sessionA = makeSession('agent-alpha', { nickname: 'Alpha', title: 'Alpha Ops' });
    const sessionB = makeSession('agent-beta', { title: 'Beta Worker' });
    store.sessions = [sessionA, sessionB];
    store.sessionNicknames = { 'agent-alpha': 'Alpha' };

    const msgA = makeMessage({
      id: 'msg-sse-reply',
      mode: 'ask',
      status: 'waiting',
      agent_peer: 'agent-alpha',
      session_title: 'Alpha Ops',
    });
    store.messages = [msgA];

    // Replied from another device -> SSE message_replied locks sticky onto agent-alpha
    store.applyStreamEvent({
      type: 'message_replied',
      message: {
        ...msgA,
        status: 'replied',
        reply_text: 'Sounds good',
        replied_at: new Date().toISOString(),
      },
      unread_count: 0,
    });
    assert.equal(store.stickyTarget?.peer, 'agent-alpha');
    assert.equal(store.stickyTarget?.label, 'Alpha');
    assert.equal(
      store.stickyTarget.expiresAt - store.stickyTarget.setAt,
      STICKY_TARGET_TTL_MS,
    );

    // Dispatched from another device -> SSE dispatch_sent moves sticky onto agent-beta
    store.applyStreamEvent({
      type: 'dispatch_sent',
      dispatch: {
        id: 'disp-remote-1',
        peer: 'agent-beta',
        source: 'voxloop',
        title: 'Beta Worker',
        text: 'Run the linter',
        from_device: 'other-device-id',
        delivered: true,
        created_at: new Date().toISOString(),
      },
    });
    assert.equal(store.stickyTarget?.peer, 'agent-beta');
    assert.equal(store.stickyTarget?.label, 'Beta Worker');
    assert.equal(
      store.stickyTarget.expiresAt - store.stickyTarget.setAt,
      STICKY_TARGET_TTL_MS,
    );
  });

  it('applies 60s freshness gate to stale notify cards in PTT (routes as dispatch instead of hijacking), while keeping waiting ask cards eligible regardless of age', async () => {
    const { store, ptt } = wireStoreAndPtt(0);
    const staleSession = makeSession('agent-stale', { title: 'Agent Stale' });
    const defaultSession = makeSession('voxloop', { title: 'VoxLoop' });
    store.sessions = [staleSession, defaultSession];
    store.defaultDispatchTarget = 'voxloop';

    // 1. Stale (>60s) notify in Inbox: PTT must NOT reply to the stale notify; routes via normal dispatch
    const staleNotify = makeMessage({
      id: 'msg-ptt-stale-notify',
      mode: 'notify',
      agent_peer: 'agent-stale',
      session_title: 'Agent Stale',
      created_at: new Date(Date.now() - 180_000).toISOString(),
    });
    store.messages = [staleNotify];
    store.selectedMessageId = staleNotify.id;

    let capturedMatchBody = null;
    mockHandlers.transcribe = () => ({
      text: 'Check the staging build',
      inference_ms: 22,
      duration_ms: 800,
      language: 'en',
    });
    mockHandlers.matchDispatch = (body) => {
      capturedMatchBody = body;
      return {
        matched: { session: defaultSession, score: 60, reason: 'default session' },
        candidates: [],
        cleaned_body: body.transcript,
        explicit_address: false,
        routed_by: 'default',
      };
    };
    mockHandlers.sessions = () => store.sessions;

    await ptt.startExternal();
    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'idle');

    assert.equal(capturedMatchBody?.active_notify_peer, undefined);
    assert.equal(fetchLog.filter((c) => c.url.includes('/reply')).length, 0);
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(dispatchCalls.length, 1);
    assert.equal(dispatchCalls[0].body.peer, 'voxloop');
    assert.equal(dispatchCalls[0].body.text, 'Check the staging build');

    // 2. Waiting `ask` message > 60s old (10m old) MUST STILL stay eligible as PTT reply target
    ptt.destroy();
    store.destroy();
    const { store: storeAsk, ptt: pttAsk } = wireStoreAndPtt(0);
    storeAsk.sessions = [staleSession, defaultSession];
    storeAsk.defaultDispatchTarget = 'voxloop';
    fetchLog = [];
    const oldAsk = makeMessage({
      id: 'msg-ptt-old-ask',
      mode: 'ask',
      agent_peer: 'agent-stale',
      session_title: 'Agent Stale',
      created_at: new Date(Date.now() - 600_000).toISOString(),
    });
    storeAsk.messages = [oldAsk];
    storeAsk.selectMessage(oldAsk.id);

    mockHandlers.transcribe = () => ({
      text: 'Yes, approve it',
      inference_ms: 22,
      duration_ms: 700,
      language: 'en',
    });
    mockHandlers.matchDispatch = (body) => ({
      matched: { session: defaultSession, score: 60, reason: 'default session' },
      candidates: [],
      cleaned_body: body.transcript,
      explicit_address: false,
      routed_by: 'default',
    });
    mockHandlers.reply = (msgId, body) => ({
      message: { ...oldAsk, id: msgId, status: 'replied', reply_text: body.text },
    });

    await pttAsk.startExternal();
    pttAsk.stopExternal();
    await waitUntil(() => pttAsk.phase === 'idle');

    const askReplyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    assert.equal(askReplyCalls.length, 1);
    assert.match(askReplyCalls[0].url, /\/messages\/msg-ptt-old-ask\/reply$/);
    assert.equal(askReplyCalls[0].body.text, 'Yes, approve it');

    // 3. Fresh (<=60s) notify in Inbox STILL replies cleanly via PTT when unaddressed
    pttAsk.destroy();
    storeAsk.destroy();
    const { store: storeFresh, ptt: pttFresh } = wireStoreAndPtt(0);
    storeFresh.sessions = [staleSession, defaultSession];
    storeFresh.defaultDispatchTarget = 'voxloop';
    fetchLog = [];
    const freshNotify = makeMessage({
      id: 'msg-ptt-fresh-notify',
      mode: 'notify',
      agent_peer: 'agent-stale',
      session_title: 'Agent Stale',
      created_at: new Date(Date.now() - 10_000).toISOString(),
    });
    storeFresh.messages = [freshNotify];
    storeFresh.selectMessage(freshNotify.id);

    mockHandlers.transcribe = () => ({
      text: 'Thanks, noted',
      inference_ms: 22,
      duration_ms: 700,
      language: 'en',
    });
    mockHandlers.reply = (msgId, body) => ({
      message: { ...freshNotify, id: msgId, status: 'replied', reply_text: body.text },
    });

    await pttFresh.startExternal();
    pttFresh.stopExternal();
    await waitUntil(() => pttFresh.phase === 'idle');

    const freshReplyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    assert.equal(freshReplyCalls.length, 1);
    assert.match(freshReplyCalls[0].url, /\/messages\/msg-ptt-fresh-notify\/reply$/);
    assert.equal(freshReplyCalls[0].body.text, 'Thanks, noted');

    pttFresh.destroy();
    storeFresh.destroy();
  });

  it('strips spoken same-peer explicit name prefix in PTT reply mode (matching Hands-Free and Android)', async () => {
    const { store, ptt } = wireStoreAndPtt(0);
    const voxloopSession = makeSession('voxloop', { title: 'VoxLoop' });
    store.sessions = [voxloopSession];

    // 1. Waiting `ask` from voxloop + explicit same-peer prefix ("VoxLoop. So I'm thinking...")
    const askMsg = makeMessage({
      id: 'msg-same-peer-ask',
      mode: 'ask',
      agent_peer: 'voxloop',
      session_title: 'VoxLoop',
      created_at: new Date(Date.now() - 15_000).toISOString(),
    });
    store.messages = [askMsg];
    store.selectedMessageId = askMsg.id;

    mockHandlers.transcribe = () => ({
      text: "VoxLoop. So I'm thinking we should deploy.",
      inference_ms: 24,
      duration_ms: 1100,
      language: 'en',
    });
    mockHandlers.matchDispatch = () => ({
      matched: { session: voxloopSession, score: 150, reason: 'explicit' },
      candidates: [{ session: voxloopSession, score: 150, reason: 'explicit' }],
      address_phrase: 'VoxLoop',
      cleaned_body: "So I'm thinking we should deploy.",
      explicit_address: true,
      routed_by: 'rules',
    });
    mockHandlers.sessions = () => store.sessions;
    mockHandlers.reply = (msgId, body) => ({
      message: { ...askMsg, id: msgId, status: 'replied', reply_text: body.text },
    });

    await ptt.startExternal();
    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'idle');

    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    assert.equal(replyCalls.length, 1);
    assert.match(replyCalls[0].url, /\/messages\/msg-same-peer-ask\/reply$/);
    assert.equal(replyCalls[0].body.text, "So I'm thinking we should deploy.");
    assert.equal(fetchLog.filter((c) => c.url.endsWith('/dispatch/send')).length, 0);

    // 2. Fresh `notify` from voxloop + explicit same-peer prefix with preview countdown enabled
    ptt.destroy();
    const { store: store2, ptt: pttPreview } = wireStoreAndPtt(3);
    store2.sessions = [voxloopSession];
    const notifyMsg = makeMessage({
      id: 'msg-same-peer-notify',
      mode: 'notify',
      agent_peer: 'voxloop',
      session_title: 'VoxLoop',
      created_at: new Date(Date.now() - 10_000).toISOString(),
    });
    store2.messages = [notifyMsg];
    store2.selectedMessageId = notifyMsg.id;

    mockHandlers.transcribe = () => ({
      text: 'VoxLoop, got it thanks.',
      inference_ms: 20,
      duration_ms: 800,
      language: 'en',
    });
    mockHandlers.matchDispatch = () => ({
      matched: { session: voxloopSession, score: 150, reason: 'explicit' },
      candidates: [{ session: voxloopSession, score: 150, reason: 'explicit' }],
      address_phrase: 'VoxLoop',
      cleaned_body: 'got it thanks.',
      explicit_address: true,
      routed_by: 'rules',
    });

    await pttPreview.startExternal();
    pttPreview.stopExternal();
    await waitUntil(() => pttPreview.phase === 'preview');

    assert.equal(pttPreview.previewMode, 'reply');
    assert.equal(pttPreview.previewText, 'got it thanks.');

    pttPreview.destroy();
    store2.destroy();
    store.destroy();
  });
});

describe('Hard Pin Session routing and lifecycle', () => {
  it('routes Hands-Free directly to hardPinnedSession, beating explicit spoken names, other-peer waiting ask, fresh notify, and sticky', async () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    const alpha = makeSession('agent-alpha', { title: 'Alpha', nickname: 'Alpha' });
    const beta = makeSession('agent-beta', { title: 'Beta', nickname: 'Beta' });
    store.sessions = [alpha, beta];
    store.pinSession(alpha);

    // Competing state: waiting ask from beta, fresh notify from beta, and sticky on beta
    const betaAsk = makeMessage({
      id: 'ask-beta',
      mode: 'ask',
      status: 'waiting',
      agent_peer: 'agent-beta',
      session_title: 'Beta',
      created_at: new Date().toISOString(),
    });
    store.messages = [betaAsk];
    store.selectedMessageId = betaAsk.id;
    store.setStickyTarget('agent-beta', 'voxloop', 'Beta');

    let matchCalled = false;
    mockHandlers.matchDispatch = () => {
      matchCalled = true;
      return {
        matched: { session: beta, score: 200, reason: 'explicit' },
        candidates: [],
        cleaned_body: 'deploy staging',
        explicit_address: true,
      };
    };
    mockHandlers.transcribe = () => ({
      text: 'Beta, deploy staging now',
      inference_ms: 25,
      duration_ms: 1100,
    });

    store.beginHandsFreeSpeech();
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(128)], { type: 'audio/wav' }));
    await waitUntil(() => store.lastHandsFreeSent?.seq === 1);

    assert.equal(matchCalled, false, 'hard pin must bypass /dispatch/match');
    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    assert.equal(replyCalls.length, 0, 'must not reply to other peer ask');
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(dispatchCalls.length, 1);
    assert.equal(dispatchCalls[0].body.peer, 'agent-alpha');
    assert.equal(dispatchCalls[0].body.text, 'Beta, deploy staging now');

    // Now test against a fresh notify from beta as active card
    const betaNotify = makeMessage({
      id: 'notify-beta',
      mode: 'notify',
      status: 'waiting',
      agent_peer: 'agent-beta',
      session_title: 'Beta',
      created_at: new Date().toISOString(),
    });
    store.messages = [betaNotify];
    store.selectedMessageId = betaNotify.id;

    mockHandlers.transcribe = () => ({
      text: 'Keep working on the tests',
      inference_ms: 20,
      duration_ms: 900,
    });

    store.beginHandsFreeSpeech();
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(128)], { type: 'audio/wav' }));
    await waitUntil(() => store.lastHandsFreeSent?.seq === 2);

    const dispatchCalls2 = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(dispatchCalls2.length, 2);
    assert.equal(dispatchCalls2[1].body.peer, 'agent-alpha');
    assert.equal(dispatchCalls2[1].body.text, 'Keep working on the tests');
  });

  it('replies cleanly to pinned peer own waiting ask and notify in Hands-Free and PTT', async () => {
    const { store, ptt } = wireStoreAndPtt(0);
    const alpha = makeSession('agent-alpha', { title: 'Alpha', nickname: 'Alpha' });
    const beta = makeSession('agent-beta', { title: 'Beta', nickname: 'Beta' });
    store.sessions = [alpha, beta];
    store.pinSession(alpha);

    const alphaAsk = makeMessage({
      id: 'ask-alpha',
      mode: 'ask',
      status: 'waiting',
      agent_peer: 'agent-alpha',
      session_title: 'Alpha',
      created_at: new Date().toISOString(),
    });
    store.messages = [alphaAsk];
    store.selectedMessageId = alphaAsk.id;

    let matchCalled = false;
    mockHandlers.matchDispatch = () => {
      matchCalled = true;
      return {
        matched: { session: beta, score: 200, reason: 'explicit' },
        candidates: [],
        cleaned_body: 'ship it',
        explicit_address: true,
      };
    };
    mockHandlers.transcribe = () => ({
      text: 'Beta, ship it',
      inference_ms: 20,
      duration_ms: 900,
    });
    mockHandlers.reply = (msgId, body) => ({
      message: { ...alphaAsk, id: msgId, status: 'replied', reply_text: body.text },
    });

    // Hands-Free replies to pinned peer's ask card
    store.beginHandsFreeSpeech();
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(128)], { type: 'audio/wav' }));
    await waitUntil(() => store.lastHandsFreeSent?.seq === 1);

    assert.equal(matchCalled, false);
    const hfReplies = fetchLog.filter((c) => c.url.endsWith('/messages/ask-alpha/reply'));
    assert.equal(hfReplies.length, 1);
    assert.equal(hfReplies[0].body.text, 'Beta, ship it');

    // Pinned peer's waiting notify card via Hands-Free
    const alphaNotify = makeMessage({
      id: 'notify-alpha',
      mode: 'notify',
      status: 'waiting',
      agent_peer: 'agent-alpha',
      session_title: 'Alpha',
      created_at: new Date(Date.now() - 180_000).toISOString(),
    });
    store.messages = [alphaNotify];
    store.selectedMessageId = alphaNotify.id;
    mockHandlers.reply = (msgId, body) => ({
      message: { ...alphaNotify, id: msgId, status: 'replied', reply_text: body.text },
    });
    mockHandlers.transcribe = () => ({
      text: 'Got it, next step',
      inference_ms: 18,
      duration_ms: 800,
    });

    store.beginHandsFreeSpeech();
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(128)], { type: 'audio/wav' }));
    await waitUntil(() => store.lastHandsFreeSent?.seq === 2);

    const notifyReplies = fetchLog.filter((c) => c.url.endsWith('/messages/notify-alpha/reply'));
    assert.equal(notifyReplies.length, 1);
    assert.equal(notifyReplies[0].body.text, 'Got it, next step');

    // PTT replies directly to pinned peer's waiting ask card, skipping smart override
    const alphaAsk2 = makeMessage({
      id: 'ask-alpha-2',
      mode: 'ask',
      status: 'waiting',
      agent_peer: 'agent-alpha',
      session_title: 'Alpha',
      created_at: new Date().toISOString(),
    });
    store.messages = [alphaAsk2];
    store.selectedMessageId = alphaAsk2.id;
    mockHandlers.reply = (msgId, body) => ({
      message: { ...alphaAsk2, id: msgId, status: 'replied', reply_text: body.text },
    });
    mockHandlers.transcribe = () => ({
      text: 'Beta, approve deploy',
      inference_ms: 21,
      duration_ms: 850,
    });

    await ptt.startExternal();
    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'idle');

    assert.equal(matchCalled, false);
    const pttReplies = fetchLog.filter((c) => c.url.endsWith('/messages/ask-alpha-2/reply'));
    assert.equal(pttReplies.length, 1);
    assert.equal(pttReplies[0].body.text, 'Beta, approve deploy');
  });

  it('routes PTT directly to hardPinnedSession, supports spoken "unpin", and disables checkNotifyTextOverride', async () => {
    const { store, ptt } = wireStoreAndPtt(0);
    const alpha = makeSession('agent-alpha', { title: 'Alpha', nickname: 'Alpha' });
    const beta = makeSession('agent-beta', { title: 'Beta', nickname: 'Beta' });
    store.sessions = [alpha, beta];
    store.pinSession(alpha);

    const betaAsk = makeMessage({
      id: 'ask-beta-ptt',
      mode: 'ask',
      status: 'waiting',
      agent_peer: 'agent-beta',
      session_title: 'Beta',
      created_at: new Date().toISOString(),
    });
    store.messages = [betaAsk];
    store.selectedMessageId = betaAsk.id;

    let matchCalled = false;
    mockHandlers.matchDispatch = () => {
      matchCalled = true;
      return {
        matched: { session: beta, score: 200, reason: 'explicit' },
        candidates: [],
        cleaned_body: 'check logs',
        explicit_address: true,
      };
    };
    mockHandlers.transcribe = () => ({
      text: 'Beta, check logs',
      inference_ms: 22,
      duration_ms: 900,
    });

    // checkNotifyTextOverride returns false immediately while hard-pinned
    const overrideResult = await ptt.checkNotifyTextOverride('Beta, check logs', {
      id: 'notify-beta-text',
      mode: 'notify',
      agent_peer: 'agent-beta',
      label: 'Beta',
      source: 'voxloop',
      created_at: new Date().toISOString(),
    });
    assert.equal(overrideResult, false);
    assert.equal(matchCalled, false);

    // PTT with other peer waiting ask still dispatches to hardPinnedSession
    await ptt.startExternal();
    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'idle');

    assert.equal(matchCalled, false);
    const dispatches = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(dispatches.length, 1);
    assert.equal(dispatches[0].body.peer, 'agent-alpha');
    assert.equal(dispatches[0].body.text, 'Beta, check logs');

    // Spoken "unpin session" via PTT unpins cleanly without sending (wait past RESTART_COOLDOWN_MS)
    await new Promise((r) => setTimeout(r, 200));
    mockHandlers.transcribe = () => ({
      text: 'Okay, unpin session please.',
      inference_ms: 19,
      duration_ms: 700,
    });
    await ptt.startExternal();
    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'idle' && store.hardPinnedSession === null);

    assert.equal(store.hardPinnedSession, null);
    assert.equal(store.toast?.text, 'Session unpinned');
    assert.equal(fetchLog.filter((c) => c.url.endsWith('/dispatch/send')).length, 1);

    // Re-pin and test spoken "unpin" via Hands-Free
    store.pinSession(alpha);
    mockHandlers.transcribe = () => ({
      text: 'Unpin!',
      inference_ms: 16,
      duration_ms: 500,
    });
    store.beginHandsFreeSpeech();
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(128)], { type: 'audio/wav' }));
    await waitUntil(() => store.hardPinnedSession === null);

    assert.equal(store.handsFreeNotice?.text, 'Session unpinned');
    assert.equal(fetchLog.filter((c) => c.url.endsWith('/dispatch/send')).length, 1);
  });

  it('persists hardPinnedSession in localStorage, survives thread navigation & reconnects, and clears on serverUrl change', async () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    const alpha = makeSession('agent-alpha', {
      title: 'Alpha Workspace',
      nickname: 'Alpha',
      source: 'agent-bus',
    });
    const beta = makeSession('agent-beta', { title: 'Beta Workspace' });
    store.sessions = [alpha, beta];

    store.pinSession(alpha);
    assert.equal(store.hardPinnedSession?.peer, 'agent-alpha');
    const persistedRaw = localStorage.getItem('voxloop_hard_pin_target');
    assert.ok(persistedRaw);
    assert.deepEqual(JSON.parse(persistedRaw), {
      peer: 'agent-alpha',
      source: 'agent-bus',
      label: 'Alpha',
    });

    // Survives bindSessionThread & clearThreadViewState
    store.openSessionThread('agent-beta');
    assert.equal(store.activeThreadPeer, 'agent-beta');
    assert.equal(store.hardPinnedSession?.peer, 'agent-alpha');

    store.closeSessionThread();
    assert.equal(store.activeThreadPeer, null);
    assert.equal(store.hardPinnedSession?.peer, 'agent-alpha');

    // Survives refreshSessions when momentarily absent, refreshes metadata when present
    mockHandlers.sessions = () => [beta];
    await store.refreshSessions();
    assert.equal(store.hardPinnedSession?.peer, 'agent-alpha');

    mockHandlers.sessions = () => [
      makeSession('agent-alpha', {
        title: 'Alpha Renamed',
        nickname: 'AlphaPrime',
        source: 'agent-bus',
      }),
      beta,
    ];
    await store.refreshSessions();
    assert.equal(store.hardPinnedSession?.nickname, 'AlphaPrime');
    assert.equal(JSON.parse(localStorage.getItem('voxloop_hard_pin_target')).label, 'AlphaPrime');

    // Hydrates from localStorage on fresh store instance
    const reloaded = new VoxLoopStore();
    trackCleanup(() => reloaded.destroy());
    assert.equal(reloaded.hardPinnedSession?.peer, 'agent-alpha');
    assert.equal(reloaded.hardPinnedSession?.source, 'agent-bus');
    assert.equal(reloaded.hardPinnedLabel, 'AlphaPrime');

    // togglePinSession unpins when already pinned to same peer
    reloaded.togglePinSession(alpha);
    assert.equal(reloaded.hardPinnedSession, null);
    assert.equal(localStorage.getItem('voxloop_hard_pin_target'), null);

    // Cleared when serverUrl changes
    reloaded.pinSession(beta);
    assert.equal(reloaded.hardPinnedSession?.peer, 'agent-beta');
    reloaded.updateSettings({ serverUrl: 'http://127.0.0.1:9999' });
    assert.equal(reloaded.hardPinnedSession, null);
    assert.equal(localStorage.getItem('voxloop_hard_pin_target'), null);
  });
});

describe('Hands-Free back-to-back utterance races', () => {
  it('dispatches Utterance 2 as a follow-up instead of dropping it when Utterance 1 finishes replying to a locked notify card', async () => {
    const store = new VoxLoopStore();
    trackCleanup(() => store.destroy());

    const alpha = makeSession('agent-alpha', { title: 'Alpha', nickname: 'Alpha' });
    store.sessions = [alpha];

    const alphaNotify = makeMessage({
      id: 'notify-back-to-back',
      mode: 'notify',
      status: 'waiting',
      agent_peer: 'agent-alpha',
      session_title: 'Alpha',
      created_at: new Date().toISOString(),
    });
    store.messages = [alphaNotify];
    store.selectedMessageId = alphaNotify.id;

    let transcribeCall = 0;
    let releaseFirstTranscribe;
    mockHandlers.transcribe = () => {
      transcribeCall += 1;
      if (transcribeCall === 1) {
        return new Promise((resolve) => {
          releaseFirstTranscribe = () =>
            resolve({
              text: 'Got it, check the logs',
              inference_ms: 25,
              duration_ms: 900,
              language: 'en',
            });
        });
      }
      return {
        text: 'And also check the database migration',
        inference_ms: 22,
        duration_ms: 1000,
        language: 'en',
      };
    };
    mockHandlers.matchDispatch = (body) => ({
      matched: null,
      candidates: [],
      cleaned_body: body.transcript,
      explicit_address: false,
    });
    mockHandlers.sessions = () => store.sessions;
    mockHandlers.reply = (msgId, body) => ({
      message: { ...alphaNotify, id: msgId, status: 'replied', reply_text: body.text },
    });

    // Utterance 1 starts while notify is waiting and sticky is null
    store.beginHandsFreeSpeech();
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
    await waitUntil(() => typeof releaseFirstTranscribe === 'function');

    // Utterance 2 starts BEFORE Utterance 1 finishes replying (captures the same waiting notify)
    store.beginHandsFreeSpeech();
    store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));

    releaseFirstTranscribe();
    await waitUntil(() => store.lastHandsFreeSent?.seq === 2);

    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(replyCalls.length, 1);
    assert.match(replyCalls[0].url, /\/messages\/notify-back-to-back\/reply$/);
    assert.equal(replyCalls[0].body.text, 'Got it, check the logs');

    assert.equal(dispatchCalls.length, 1);
    assert.equal(dispatchCalls[0].body.peer, 'agent-alpha');
    assert.equal(dispatchCalls[0].body.text, 'And also check the database migration');
    assert.equal(store.handsFreeNotice, null);
  });

  it('dispatches Utterance 2 as a follow-up when Utterance 1 answers a locked ask card, but still drops dismissed ask cards', async () => {
    // Part A: Utterance 1 answers ask card -> Utterance 2 dispatches follow-up to same peer
    {
      const store = new VoxLoopStore();
      trackCleanup(() => store.destroy());

      const alpha = makeSession('agent-alpha', { title: 'Alpha', nickname: 'Alpha' });
      store.sessions = [alpha];

      const alphaAsk = makeMessage({
        id: 'ask-back-to-back',
        mode: 'ask',
        status: 'waiting',
        agent_peer: 'agent-alpha',
        session_title: 'Alpha',
        created_at: new Date().toISOString(),
      });
      store.messages = [alphaAsk];
      store.selectedMessageId = alphaAsk.id;

      let transcribeCall = 0;
      let releaseFirstTranscribe;
      mockHandlers.transcribe = () => {
        transcribeCall += 1;
        if (transcribeCall === 1) {
          return new Promise((resolve) => {
            releaseFirstTranscribe = () =>
              resolve({
                text: 'Yes, deploy to staging',
                inference_ms: 24,
                duration_ms: 850,
                language: 'en',
              });
          });
        }
        return {
          text: 'Watch the error logs right after',
          inference_ms: 21,
          duration_ms: 950,
          language: 'en',
        };
      };
      mockHandlers.matchDispatch = (body) => ({
        matched: null,
        candidates: [],
        cleaned_body: body.transcript,
        explicit_address: false,
      });
      mockHandlers.sessions = () => store.sessions;
      mockHandlers.reply = (msgId, body) => ({
        message: { ...alphaAsk, id: msgId, status: 'replied', reply_text: body.text },
      });

      store.beginHandsFreeSpeech();
      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      await waitUntil(() => typeof releaseFirstTranscribe === 'function');

      store.beginHandsFreeSpeech();
      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));

      releaseFirstTranscribe();
      await waitUntil(() => store.lastHandsFreeSent?.seq === 2);

      const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
      const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
      assert.equal(replyCalls.length, 1);
      assert.match(replyCalls[0].url, /\/messages\/ask-back-to-back\/reply$/);
      assert.equal(replyCalls[0].body.text, 'Yes, deploy to staging');

      assert.equal(dispatchCalls.length, 1);
      assert.equal(dispatchCalls[0].body.peer, 'agent-alpha');
      assert.equal(dispatchCalls[0].body.text, 'Watch the error logs right after');
      assert.equal(store.handsFreeNotice, null);
    }

    // Part B: Locked ask card dismissed before transcription finishes -> notice shown, nothing sent
    {
      installMockFetch();
      const store = new VoxLoopStore();
      trackCleanup(() => store.destroy());

      const alpha = makeSession('agent-alpha', { title: 'Alpha', nickname: 'Alpha' });
      store.sessions = [alpha];

      const dismissedAsk = makeMessage({
        id: 'ask-dismissed-hf',
        mode: 'ask',
        status: 'waiting',
        agent_peer: 'agent-alpha',
        session_title: 'Alpha',
        created_at: new Date().toISOString(),
      });
      store.messages = [dismissedAsk];
      store.selectedMessageId = dismissedAsk.id;

      let releaseTranscribe;
      mockHandlers.transcribe = () =>
        new Promise((resolve) => {
          releaseTranscribe = () =>
            resolve({
              text: 'Go ahead',
              inference_ms: 20,
              duration_ms: 700,
              language: 'en',
            });
        });
      mockHandlers.matchDispatch = (body) => ({
        matched: null,
        candidates: [],
        cleaned_body: body.transcript,
        explicit_address: false,
      });
      mockHandlers.sessions = () => store.sessions;

      store.beginHandsFreeSpeech();
      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      await waitUntil(() => typeof releaseTranscribe === 'function');

      store.applyStreamEvent({
        type: 'message_dismissed',
        id: 'ask-dismissed-hf',
        unread_count: 0,
      });

      releaseTranscribe();
      await waitUntil(() => store.handsFreeNotice !== null);

      assert.match(store.handsFreeNotice.text, /Already answered/);
      assert.equal(fetchLog.filter((c) => c.url.includes('/reply')).length, 0);
      assert.equal(fetchLog.filter((c) => c.url.endsWith('/dispatch/send')).length, 0);
    }
  });

  it('prefers fresh live sticky updated after snapshot.capturedAt over null or stale snapshot sticky', async () => {
    // Part A: Utterance 2 started with null sticky while Utterance 1 explicitly addressed Beta
    {
      const store = new VoxLoopStore();
      trackCleanup(() => store.destroy());

      const beta = makeSession('agent-beta', { title: 'Beta', nickname: 'Beta' });
      const fallback = makeSession('agent-default', { title: 'Default', nickname: 'Default' });
      store.sessions = [beta, fallback];
      store.defaultDispatchTarget = 'agent-default';

      let transcribeCall = 0;
      let releaseFirstTranscribe;
      mockHandlers.transcribe = () => {
        transcribeCall += 1;
        if (transcribeCall === 1) {
          return new Promise((resolve) => {
            releaseFirstTranscribe = () =>
              resolve({
                text: 'Beta, inspect the staging logs',
                inference_ms: 25,
                duration_ms: 1000,
                language: 'en',
              });
          });
        }
        return {
          text: 'And restart the worker if it is stuck',
          inference_ms: 20,
          duration_ms: 950,
          language: 'en',
        };
      };
      mockHandlers.matchDispatch = (body) => {
        if (/^Beta/i.test(body.transcript)) {
          return {
            matched: { session: beta, score: 200, reason: 'explicit' },
            candidates: [],
            address_phrase: 'Beta',
            cleaned_body: 'inspect the staging logs',
            explicit_address: true,
          };
        }
        return {
          matched: { session: fallback, score: 0.5, reason: 'default_target' },
          candidates: [],
          cleaned_body: body.transcript,
          explicit_address: false,
        };
      };
      mockHandlers.sessions = () => store.sessions;

      store.beginHandsFreeSpeech();
      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      await waitUntil(() => typeof releaseFirstTranscribe === 'function');

      // Utterance 2 starts while Utterance 1 is in flight -> snapshot2.stickyTarget is null
      const snapshot2 = store.beginHandsFreeSpeech();
      assert.equal(snapshot2.stickyTarget, null);
      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));

      releaseFirstTranscribe();
      await waitUntil(() => store.lastHandsFreeSent?.seq === 2);

      const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
      assert.equal(dispatchCalls.length, 2);
      assert.equal(dispatchCalls[0].body.peer, 'agent-beta');
      assert.equal(dispatchCalls[0].body.text, 'inspect the staging logs');
      assert.equal(dispatchCalls[1].body.peer, 'agent-beta');
      assert.equal(dispatchCalls[1].body.text, 'And restart the worker if it is stuck');
    }

    // Part B: Utterance 2 started with older sticky on Alpha while Utterance 1 switched sticky to Beta
    {
      installMockFetch();
      const store = new VoxLoopStore();
      trackCleanup(() => store.destroy());

      const alpha = makeSession('agent-alpha', { title: 'Alpha', nickname: 'Alpha' });
      const beta = makeSession('agent-beta', { title: 'Beta', nickname: 'Beta' });
      store.sessions = [alpha, beta];
      store.setStickyTarget('agent-alpha', 'voxloop', 'Alpha', Date.now() - 30_000);

      let transcribeCall = 0;
      let releaseFirstTranscribe;
      mockHandlers.transcribe = () => {
        transcribeCall += 1;
        if (transcribeCall === 1) {
          return new Promise((resolve) => {
            releaseFirstTranscribe = () =>
              resolve({
                text: 'Beta, check the deployment',
                inference_ms: 23,
                duration_ms: 900,
                language: 'en',
              });
          });
        }
        return {
          text: 'Also tail the worker errors',
          inference_ms: 19,
          duration_ms: 850,
          language: 'en',
        };
      };
      mockHandlers.matchDispatch = (body) => {
        if (/^Beta/i.test(body.transcript)) {
          return {
            matched: { session: beta, score: 200, reason: 'explicit' },
            candidates: [],
            address_phrase: 'Beta',
            cleaned_body: 'check the deployment',
            explicit_address: true,
          };
        }
        return {
          matched: null,
          candidates: [],
          cleaned_body: body.transcript,
          explicit_address: false,
        };
      };
      mockHandlers.sessions = () => store.sessions;

      store.beginHandsFreeSpeech();
      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));
      await waitUntil(() => typeof releaseFirstTranscribe === 'function');

      // Utterance 2 starts while Utterance 1 is in flight -> snapshot2 still has older Alpha sticky
      const snapshot2 = store.beginHandsFreeSpeech();
      assert.equal(snapshot2.stickyTarget?.peer, 'agent-alpha');
      store.enqueueHandsFreeUtterance(new Blob([new Uint8Array(64)], { type: 'audio/wav' }));

      releaseFirstTranscribe();
      await waitUntil(() => store.lastHandsFreeSent?.seq === 2);

      const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
      assert.equal(dispatchCalls.length, 2);
      assert.equal(dispatchCalls[0].body.peer, 'agent-beta');
      assert.equal(dispatchCalls[0].body.text, 'check the deployment');
      assert.equal(dispatchCalls[1].body.peer, 'agent-beta');
      assert.equal(dispatchCalls[1].body.text, 'Also tail the worker errors');
    }
  });
});
