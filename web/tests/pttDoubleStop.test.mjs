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

let recorderBehavior = {
  stopDelayMs: 0,
  emitChunkOnStop: true,
  chunkBytes: 1024,
  throwOnStop: false,
  skipOnStop: false,
};

class ConfigurableMediaRecorder {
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
    ConfigurableMediaRecorder.lastInstance = this;
  }
  start() {
    this.state = 'recording';
  }
  emitChunk(bytes = 1024) {
    const payload = new Uint8Array(bytes).fill(7);
    this.ondataavailable?.({ data: new Blob([payload], { type: this.mimeType }) });
  }
  stop() {
    if (recorderBehavior.throwOnStop) {
      throw new Error('InvalidStateError: recorder failed');
    }
    this.state = 'inactive';
    const finalize = () => {
      if (recorderBehavior.emitChunkOnStop) {
        const payload = new Uint8Array(recorderBehavior.chunkBytes).fill(1);
        this.ondataavailable?.({ data: new Blob([payload], { type: this.mimeType }) });
      }
      if (!recorderBehavior.skipOnStop) {
        this.onstop?.();
      }
    };
    if (recorderBehavior.stopDelayMs > 0) {
      setTimeout(finalize, recorderBehavior.stopDelayMs);
    } else {
      finalize();
    }
  }
}
ConfigurableMediaRecorder.lastInstance = null;
globalThis.MediaRecorder = ConfigurableMediaRecorder;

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
          : { text: 'Ship the patch now', inference_ms: 35, duration_ms: 1100, language: 'en' };
      return jsonResp(payload);
    }

    if (urlStr.includes('/dispatch/match')) {
      const payload =
        typeof mockHandlers.matchDispatch === 'function'
          ? await mockHandlers.matchDispatch(parsedBody)
          : {
              matched: null,
              candidates: [],
              cleaned_body: parsedBody?.transcript ?? '',
              explicit_address: false,
            };
      return jsonResp(payload);
    }

    if (urlStr.includes('/dispatch/config')) {
      return jsonResp({
        default_target: null,
        friendly_names_enabled: false,
        session_nicknames: {},
      });
    }

    if (urlStr.endsWith('/sessions')) {
      const sessions =
        typeof mockHandlers.sessions === 'function' ? await mockHandlers.sessions() : [];
      return jsonResp(sessions);
    }

    const replyMatch = urlStr.match(/\/messages\/([^/]+)\/reply$/);
    if (replyMatch) {
      const msgId = decodeURIComponent(replyMatch[1]);
      return jsonResp({
        message: {
          id: msgId,
          mode: 'ask',
          status: 'replied',
          agent_peer: 'session-alpha',
          harness: 'claude',
          host: 'dev-host',
          project: 'proj-alpha',
          spoken_text: 'Proceed with rollout?',
          lang: 'en',
          voice_id: 'us_warm_female',
          choices: [],
          reply_text: parsedBody?.text ?? '',
          reply_via: parsedBody?.via ?? 'voice',
          created_at: '2026-12-20T01:00:00.000Z',
          replied_at: new Date().toISOString(),
        },
      });
    }

    if (urlStr.endsWith('/dispatch/send')) {
      return jsonResp({
        id: `disp-${fetchLog.length}`,
        peer: parsedBody?.peer ?? '',
        source: parsedBody?.source ?? 'voxloop',
        recipient_listening: true,
      });
    }

    return jsonResp({});
  };
}

function makeMessage(overrides = {}) {
  return {
    id: 'msg-alpha',
    mode: 'ask',
    status: 'waiting',
    agent_peer: 'session-alpha',
    harness: 'claude',
    host: 'dev-host',
    project: 'proj-alpha',
    session_title: 'Session Alpha',
    spoken_text: 'Proceed with rollout?',
    lang: 'en',
    voice_id: 'us_warm_female',
    choices: [],
    created_at: '2026-12-20T01:00:00.000Z',
    ...overrides,
  };
}

function makeSession(peer, overrides = {}) {
  return {
    id: `voxloop:${peer}`,
    peer,
    harness: 'claude',
    host: 'dev-host',
    project: peer,
    title: peer,
    source: 'voxloop',
    listening: true,
    last_seen_at: '2026-12-20T01:00:00.000Z',
    ...overrides,
  };
}

function wireStoreAndPtt(previewSecs = 0) {
  const store = new VoxLoopStore();
  store.updateSettings({ previewSecs });
  const notices = [];

  const ptt = new PttController({
    getBaseUrl: () => store.baseUrl,
    getPreviewSecs: () => store.settings.previewSecs,
    getStripFillers: () => store.settings.stripFillers,
    getVerifySpeaker: () => false,
    captureVoiceTarget: () => store.captureVoiceTarget(),
    canCommitReply: (target) => store.canCommitLockedReply(target),
    getLockedReplyStatus: (target) =>
      target ? (store.getMessageById(target.id)?.status ?? null) : null,
    onNotice: (text, tone) => {
      notices.push({ text, tone });
      store.showToast(text, tone ?? 'info');
    },
    getSessions: () => store.sessions,
    refreshSessions: () => store.refreshSessions(),
    canRecord: () => store.canCompose,
    onBeforeRecord: () => {},
    onCommitReply: async (text, via, lockedTarget) =>
      lockedTarget
        ? store.replyToLockedMessage(lockedTarget, text, via)
        : store.replyToActive(text, via),
    onCommitDispatch: async (target, text, opts) => store.dispatchToSession(target, text, opts),
  });

  store.setExternalVoiceCaptureProvider(() => ptt.lockedCapture);
  trackCleanup(() => {
    ptt.destroy();
    store.destroy();
  });
  return { store, ptt, notices };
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
    frame[i] =
      amp * Math.sin((2 * Math.PI * 260 * i) / sampleRate) +
      amp * 0.4 * Math.sin((2 * Math.PI * 520 * i) / sampleRate);
  }
  return frame;
}

before(async () => {
  viteServer = await createServer({
    root: new URL('..', import.meta.url).pathname,
    server: { middlewareMode: true },
    appType: 'custom',
    logLevel: 'silent',
  });
  const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
  const pttMod = await viteServer.ssrLoadModule('/src/lib/ptt.svelte.ts');
  const vadMod = await viteServer.ssrLoadModule('/src/lib/vad.svelte.ts');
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
  recorderBehavior = {
    stopDelayMs: 0,
    emitChunkOnStop: true,
    chunkBytes: 1024,
    throwOnStop: false,
    skipOnStop: false,
  };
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

describe('PTT toggle-stop double-stop race, silent drop elimination, and VAD echo-gate flush', () => {
  it('survives toggle-stop pointerdown -> pointerup (50ms) -> async onstop (120ms) without wiping lockedCapture or dropping reply', async () => {
    recorderBehavior.stopDelayMs = 120;
    const { store, ptt } = wireStoreAndPtt(0);
    const msgA = makeMessage({ id: 'msg-toggle-race', mode: 'ask', agent_peer: 'session-alpha' });
    store.messages = [msgA];
    store.selectedMessageId = msgA.id;
    store.sessions = [makeSession('session-alpha')];
    mockHandlers.sessions = () => store.sessions;
    mockHandlers.transcribe = () => ({
      text: 'Yes, deploy the fix',
      inference_ms: 28,
      duration_ms: 1100,
      language: 'en',
    });

    const pointerEv = { button: 0, pointerType: 'touch', pointerId: 1, currentTarget: null };

    // First tap enters hands-free toggle-locked recording
    await ptt.onPointerDown(pointerEv);
    ptt.onPointerUp();
    assert.equal(ptt.phase, 'recording');
    assert.equal(ptt.toggleLocked, true);
    assert.equal(ptt.lockedCapture?.replyMessage?.id, 'msg-toggle-race');

    // Simulate user talking longer than HOLD_THRESHOLD_MS (260ms)
    await new Promise((r) => setTimeout(r, 300));

    // Second tap pointerdown stops recording while recorder.onstop is still 120ms away
    await ptt.onPointerDown(pointerEv);
    assert.equal(ptt.phase, 'transcribing');
    assert.equal(ptt.toggleLocked, false);
    assert.equal(ptt.lockedCapture?.replyMessage?.id, 'msg-toggle-race');

    // 50ms later, finger lifts (pointerup) and pointercancel fires BEFORE recorder.onstop
    await new Promise((r) => setTimeout(r, 50));
    ptt.onPointerUp();
    ptt.onPointerCancel();

    // lockedCapture and transcribing phase MUST stay intact!
    assert.equal(ptt.phase, 'transcribing');
    assert.equal(ptt.lockedCapture?.replyMessage?.id, 'msg-toggle-race');

    // Wait for async onstop (at 120ms) + transcribe + reply commit
    await waitUntil(() => fetchLog.some((c) => c.url.includes('/reply')) && ptt.phase === 'idle');

    const transcribeCalls = fetchLog.filter((c) => c.url.includes('/transcribe'));
    assert.equal(transcribeCalls.length, 1);
    assert.match(transcribeCalls[0].url, /[?&]is_ptt=true(?:&|$)/);

    const replyCalls = fetchLog.filter((c) => c.url.includes('/reply'));
    assert.equal(replyCalls.length, 1);
    assert.match(replyCalls[0].url, /\/messages\/msg-toggle-race\/reply$/);
    assert.equal(replyCalls[0].body.text, 'Yes, deploy the fix');
    assert.equal(ptt.error, null);
  });

  it('preserves transcript via paused dispatch fallback when locked ask card is dismissed before transcribeBlob finishes', async () => {
    const { store, ptt, notices } = wireStoreAndPtt(0);
    const msgA = makeMessage({ id: 'msg-dismissed-mid-rec', mode: 'ask', agent_peer: 'session-alpha' });
    store.messages = [msgA];
    store.selectedMessageId = msgA.id;
    store.sessions = [makeSession('session-alpha', { title: 'Alpha' })];
    mockHandlers.sessions = () => store.sessions;

    let releaseTranscribe;
    mockHandlers.transcribe = () =>
      new Promise((resolve) => {
        releaseTranscribe = () =>
          resolve({
            text: 'Keep going with step two',
            inference_ms: 30,
            duration_ms: 950,
            language: 'en',
          });
      });

    await ptt.startExternal();
    assert.equal(ptt.lockedCapture?.replyMessage?.id, 'msg-dismissed-mid-rec');

    ptt.stopExternal();
    await waitUntil(() => typeof releaseTranscribe === 'function');

    // Card is dismissed while transcription is in flight
    store.applyStreamEvent({
      type: 'message_dismissed',
      id: 'msg-dismissed-mid-rec',
      unread_count: 0,
    });
    assert.equal(store.canCommitLockedReply(ptt.lockedCapture?.replyMessage), false);

    releaseTranscribe();
    await waitUntil(() => ptt.phase === 'preview');

    // Transcript MUST be preserved in a paused dispatch preview targeting session-alpha!
    assert.equal(ptt.previewMode, 'dispatch');
    assert.equal(ptt.previewPaused, true);
    assert.equal(ptt.previewText, 'Keep going with step two');
    assert.equal(ptt.selectedTarget?.peer, 'session-alpha');
    assert.ok(
      notices.some((n) => /follow-up/i.test(n.text)),
      'expected follow-up fallback notice',
    );

    // User taps Send -> dispatches cleanly to session-alpha
    await ptt.commitPreview();
    assert.equal(ptt.phase, 'idle');
    const dispatchCalls = fetchLog.filter((c) => c.url.endsWith('/dispatch/send'));
    assert.equal(dispatchCalls.length, 1);
    assert.equal(dispatchCalls[0].body.peer, 'session-alpha');
    assert.equal(dispatchCalls[0].body.text, 'Keep going with step two');
  });

  it('preserves transcript via paused dispatch fallback if lockedReply is null during transcribeBlob', async () => {
    const sessionBeta = makeSession('session-beta', { title: 'Beta' });
    const notices = [];
    const ptt = new PttController({
      getBaseUrl: () => 'http://127.0.0.1:8787',
      getPreviewSecs: () => 0,
      getStripFillers: () => false,
      captureVoiceTarget: () => ({
        composerMode: 'reply',
        replyMessage: null, // simulated missing/corrupted reply target
        pinnedDispatchTarget: null,
        stickyTarget: null,
        stickySession: null,
        capturedAt: Date.now(),
      }),
      canCommitReply: () => false,
      onNotice: (text, tone) => notices.push({ text, tone }),
      getSessions: () => [sessionBeta],
      refreshSessions: async () => [sessionBeta],
      canRecord: () => true,
      onBeforeRecord: () => {},
      onCommitReply: async () => true,
      onCommitDispatch: async () => true,
    });
    trackCleanup(() => ptt.destroy());

    mockHandlers.transcribe = () => ({
      text: 'Never drop these words',
      inference_ms: 25,
      duration_ms: 900,
      language: 'en',
    });
    mockHandlers.matchDispatch = () => ({
      matched: { session: sessionBeta, score: 0.88, reason: 'default_target' },
      candidates: [],
      cleaned_body: 'Never drop these words',
      explicit_address: false,
    });

    await ptt.startExternal();
    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'preview');

    assert.equal(ptt.previewMode, 'dispatch');
    assert.equal(ptt.previewPaused, true);
    assert.equal(ptt.previewText, 'Never drop these words');
    assert.equal(ptt.selectedTarget?.peer, 'session-beta');
    assert.ok(notices.length > 0);
  });

  it('converts an open reply preview into paused dispatch preview when card is dismissed instead of destroying edited text', async () => {
    const { store, ptt, notices } = wireStoreAndPtt(5);
    const msgA = makeMessage({ id: 'msg-prev-dismiss', mode: 'ask', agent_peer: 'session-alpha' });
    store.messages = [msgA];
    store.selectedMessageId = msgA.id;
    store.sessions = [makeSession('session-alpha', { title: 'Alpha' })];
    mockHandlers.sessions = () => store.sessions;

    await ptt.startExternal();
    ptt.stopExternal();
    await waitUntil(() => ptt.phase === 'preview');

    // User edits the preview text
    ptt.updatePreviewText('Edited follow-up instruction');
    assert.equal(ptt.previewMode, 'reply');

    // Card is dismissed externally
    store.applyStreamEvent({
      type: 'message_dismissed',
      id: 'msg-prev-dismiss',
      unread_count: 0,
    });

    // Calling commitPreview (or reactive convertReplyPreviewToDispatch) preserves text in dispatch mode
    await ptt.commitPreview();
    assert.equal(ptt.phase, 'preview');
    assert.equal(ptt.previewMode, 'dispatch');
    assert.equal(ptt.previewPaused, true);
    assert.equal(ptt.previewText, 'Edited follow-up instruction');
    assert.equal(ptt.selectedTarget?.peer, 'session-alpha');
    assert.ok(notices.some((n) => /follow-up/i.test(n.text)));
    assert.equal(fetchLog.filter((c) => c.url.includes('/reply')).length, 0);
    assert.equal(fetchLog.filter((c) => c.url.endsWith('/dispatch/send')).length, 0);
  });

  it('surfaces explicit error on 0-byte recorder blob and recovers buffered chunks if stop() throws or recorder goes inactive', async () => {
    // Part A: 0-byte blob in onstop -> explicit error, never posts empty form
    {
      recorderBehavior.emitChunkOnStop = false;
      const { store, ptt } = wireStoreAndPtt(0);
      store.sessions = [makeSession('session-alpha')];

      await ptt.startExternal();
      ptt.stopExternal();

      assert.equal(ptt.phase, 'idle');
      assert.equal(ptt.error, 'No audio captured from microphone.');
      assert.equal(fetchLog.filter((c) => c.url.includes('/transcribe')).length, 0);
    }

    // Part B: recorder.stop() throws with buffered chunks -> transcribes buffered chunks!
    {
      installMockFetch();
      recorderBehavior = {
        stopDelayMs: 0,
        emitChunkOnStop: false,
        chunkBytes: 1024,
        throwOnStop: true,
        skipOnStop: false,
      };
      const { store, ptt } = wireStoreAndPtt(0);
      const msgA = makeMessage({ id: 'msg-throw-recover', mode: 'ask', agent_peer: 'session-alpha' });
      store.messages = [msgA];
      store.selectedMessageId = msgA.id;
      store.sessions = [makeSession('session-alpha')];
      mockHandlers.sessions = () => store.sessions;

      await ptt.startExternal();
      ConfigurableMediaRecorder.lastInstance.emitChunk(2048);
      ptt.stopExternal();
      await waitUntil(() => fetchLog.some((c) => c.url.includes('/reply')) && ptt.phase === 'idle');

      assert.equal(fetchLog.filter((c) => c.url.includes('/transcribe')).length, 1);
      assert.equal(fetchLog.filter((c) => c.url.includes('/reply')).length, 1);
    }

    // Part C: recorder became inactive unexpectedly with zero chunks -> explicit error (not silent idle)
    {
      installMockFetch();
      recorderBehavior = {
        stopDelayMs: 0,
        emitChunkOnStop: false,
        chunkBytes: 0,
        throwOnStop: false,
        skipOnStop: false,
      };
      const { store, ptt } = wireStoreAndPtt(0);
      store.sessions = [makeSession('session-alpha')];

      await ptt.startExternal();
      ConfigurableMediaRecorder.lastInstance.state = 'inactive';
      ptt.stopExternal();

      assert.equal(ptt.phase, 'idle');
      assert.equal(ptt.error, 'Microphone stopped unexpectedly — please try again.');
    }
  });

  it('flushes ContinuousVadEngine in-progress utterance on echo-gate when >= 350ms spoken, and cancels only short fragments', async () => {
    // Part A: >= 350ms captured before agent starts speaking -> emits utterance instead of wiping!
    {
      let agentSpeaking = false;
      const emitted = [];
      let cancelCount = 0;

      const vad = new ContinuousVadEngine({
        getSilenceMs: () => 2500,
        getSensitivity: () => 'medium',
        isAgentSpeaking: () => agentSpeaking,
        onSpeechCancel: () => {
          cancelCount += 1;
        },
        onUtterance: (blob) => {
          emitted.push(blob);
        },
      });
      trackCleanup(() => vad.destroy());

      await vad.start();
      const processor = FakeAudioContext.lastProcessor;
      const speechFrame = makeSpeechFrame(1024, 16000, 0.25);

      // 7 frames * 64ms = 448ms (>= ONSET_MIN_MS 256ms AND >= 350ms flush threshold)
      for (let i = 0; i < 7; i += 1) {
        processor.onaudioprocess({ inputBuffer: { getChannelData: () => speechFrame } });
      }
      assert.equal(vad.phase, 'speaking');

      // Agent TTS begins mid-sentence -> echo-gate triggers
      agentSpeaking = true;
      processor.onaudioprocess({ inputBuffer: { getChannelData: () => speechFrame } });

      assert.equal(vad.phase, 'gated');
      assert.equal(emitted.length, 1);
      assert.ok(emitted[0].size > 44, 'expected non-empty WAV utterance flushed on echo-gate');
      assert.equal(cancelCount, 0);
    }

    // Part B: < 350ms captured (just triggered 256ms onset) -> cancels cleanly without emitting
    {
      let agentSpeaking = false;
      const emitted = [];
      let cancelCount = 0;

      const vad = new ContinuousVadEngine({
        getSilenceMs: () => 2500,
        getSensitivity: () => 'medium',
        isAgentSpeaking: () => agentSpeaking,
        onSpeechCancel: () => {
          cancelCount += 1;
        },
        onUtterance: (blob) => {
          emitted.push(blob);
        },
      });
      trackCleanup(() => vad.destroy());

      await vad.start();
      const processor = FakeAudioContext.lastProcessor;
      const speechFrame = makeSpeechFrame(1024, 16000, 0.25);

      // 4 frames * 64ms = 256ms (triggers speaking onset, < 350ms flush threshold)
      for (let i = 0; i < 4; i += 1) {
        processor.onaudioprocess({ inputBuffer: { getChannelData: () => speechFrame } });
      }
      assert.equal(vad.phase, 'speaking');

      agentSpeaking = true;
      processor.onaudioprocess({ inputBuffer: { getChannelData: () => speechFrame } });

      assert.equal(vad.phase, 'gated');
      assert.equal(emitted.length, 0);
      assert.equal(cancelCount, 1);
    }
  });
});
