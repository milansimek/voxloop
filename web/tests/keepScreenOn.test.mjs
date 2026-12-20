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

const docListeners = new Map();
function addDocListener(type, fn) {
  let set = docListeners.get(type);
  if (!set) {
    set = new Set();
    docListeners.set(type, set);
  }
  set.add(fn);
}
function removeDocListener(type, fn) {
  docListeners.get(type)?.delete(fn);
}
function dispatchDocEvent(type) {
  for (const fn of [...(docListeners.get(type) ?? [])]) {
    fn({ type });
  }
}

globalThis.document = {
  title: '',
  visibilityState: 'visible',
  documentElement: { dataset: {} },
  addEventListener: addDocListener,
  removeEventListener: removeDocListener,
};

globalThis.window = globalThis;
globalThis.location = {
  search: '',
  origin: 'http://127.0.0.1:8787',
  href: 'http://127.0.0.1:8787/',
};

function createFakeSentinel(id, log) {
  const releaseListeners = new Set();
  const sentinel = {
    id,
    released: false,
    addEventListener(type, fn) {
      if (type === 'release') releaseListeners.add(fn);
    },
    removeEventListener(type, fn) {
      if (type === 'release') releaseListeners.delete(fn);
    },
    async release() {
      if (sentinel.released) return;
      sentinel.released = true;
      log.push(`release:${id}`);
      for (const fn of [...releaseListeners]) {
        fn({ type: 'release' });
      }
    },
    simulateOsRelease() {
      if (sentinel.released) return;
      sentinel.released = true;
      log.push(`os-release:${id}`);
      for (const fn of [...releaseListeners]) {
        fn({ type: 'release' });
      }
    },
  };
  return sentinel;
}

async function flushMicrotasks(rounds = 6) {
  for (let i = 0; i < rounds; i += 1) {
    await new Promise((r) => setTimeout(r, 0));
  }
}

let viteServer;
let VoxLoopStore;
let wakeLockImpl = null;

describe('VoxLoopStore keepScreenOn', () => {
  before(async () => {
    Object.defineProperty(globalThis, 'navigator', {
      configurable: true,
      value: {
        onLine: true,
        userAgent: 'Linux x86_64',
        get wakeLock() {
          return wakeLockImpl;
        },
      },
    });

    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      logLevel: 'error',
      server: { middlewareMode: true, hmr: false },
    });

    const storeMod = await viteServer.ssrLoadModule('/src/lib/store.svelte.ts');
    VoxLoopStore = storeMod.VoxLoopStore;
  });

  after(async () => {
    await viteServer?.close();
  });

  beforeEach(() => {
    memoryStorage.clear();
    docListeners.clear();
    globalThis.document.visibilityState = 'visible';
    wakeLockImpl = null;
    delete globalThis.VoxLoopAndroid;
  });

  afterEach(() => {
    delete globalThis.VoxLoopAndroid;
    wakeLockImpl = null;
    docListeners.clear();
  });

  it('defaults to false, persists to localStorage, and toggles cleanly', () => {
    const store = new VoxLoopStore();
    assert.equal(store.keepScreenOn, false);
    assert.equal(localStorage.getItem('voxloop.keepScreenOn'), null);

    store.toggleKeepScreenOn();
    assert.equal(store.keepScreenOn, true);
    assert.equal(localStorage.getItem('voxloop.keepScreenOn'), 'true');

    store.setKeepScreenOn(false);
    assert.equal(store.keepScreenOn, false);
    assert.equal(localStorage.getItem('voxloop.keepScreenOn'), 'false');
    store.destroy();
  });

  it('initializes from window.VoxLoopAndroid.getKeepScreenOn, syncs localStorage, and delegates setKeepScreenOn', () => {
    localStorage.setItem('voxloop.keepScreenOn', 'false');
    const nativeCalls = [];
    const wakeLockCalls = [];

    wakeLockImpl = {
      request: async (type) => {
        wakeLockCalls.push(type);
        return createFakeSentinel('should-not-use', wakeLockCalls);
      },
    };

    globalThis.VoxLoopAndroid = {
      getKeepScreenOn: () => true,
      setKeepScreenOn: (enabled) => {
        nativeCalls.push(enabled);
      },
    };

    const store = new VoxLoopStore();
    assert.equal(store.keepScreenOn, true);
    assert.equal(localStorage.getItem('voxloop.keepScreenOn'), 'true');
    assert.deepEqual(nativeCalls, [true]);
    assert.deepEqual(wakeLockCalls, []);

    store.toggleKeepScreenOn();
    assert.equal(store.keepScreenOn, false);
    assert.equal(localStorage.getItem('voxloop.keepScreenOn'), 'false');
    assert.deepEqual(nativeCalls, [true, false]);

    store.setKeepScreenOn(true);
    assert.equal(store.keepScreenOn, true);
    assert.equal(localStorage.getItem('voxloop.keepScreenOn'), 'true');
    assert.deepEqual(nativeCalls, [true, false, true]);
    assert.deepEqual(wakeLockCalls, []);

    store.destroy();
  });

  it('prefers native getKeepScreenOn=false over stale localStorage=true on init', () => {
    localStorage.setItem('voxloop.keepScreenOn', 'true');
    const nativeCalls = [];
    globalThis.VoxLoopAndroid = {
      getKeepScreenOn: () => false,
      setKeepScreenOn: (enabled) => {
        nativeCalls.push(enabled);
      },
    };

    const store = new VoxLoopStore();
    assert.equal(store.keepScreenOn, false);
    assert.equal(localStorage.getItem('voxloop.keepScreenOn'), 'false');
    assert.deepEqual(nativeCalls, []);
    store.destroy();
  });

  it('acquires, releases, and re-acquires browser Screen Wake Lock on visibilitychange', async () => {
    const events = [];
    const sentinels = [];
    wakeLockImpl = {
      request: async (type) => {
        const id = `wl-${sentinels.length + 1}`;
        events.push(`request:${type}:${id}`);
        const s = createFakeSentinel(id, events);
        sentinels.push(s);
        return s;
      },
    };

    const store = new VoxLoopStore();
    store.setKeepScreenOn(true);
    await flushMicrotasks();

    assert.equal(store.keepScreenOn, true);
    assert.deepEqual(events, ['request:screen:wl-1']);
    assert.equal(sentinels[0].released, false);

    // Tab moves to background and OS releases wake lock
    globalThis.document.visibilityState = 'hidden';
    sentinels[0].simulateOsRelease();
    dispatchDocEvent('visibilitychange');
    await flushMicrotasks();
    assert.equal(sentinels.length, 1);

    // Returning to foreground re-acquires wake lock automatically
    globalThis.document.visibilityState = 'visible';
    dispatchDocEvent('visibilitychange');
    await flushMicrotasks();

    assert.equal(sentinels.length, 2);
    assert.equal(sentinels[1].released, false);
    assert.deepEqual(events, [
      'request:screen:wl-1',
      'os-release:wl-1',
      'request:screen:wl-2',
    ]);

    // Turning off releases the active sentinel and unbinds visibilitychange
    store.setKeepScreenOn(false);
    await flushMicrotasks();

    assert.equal(sentinels[1].released, true);
    assert.equal(docListeners.get('visibilitychange')?.size ?? 0, 0);

    // Visibility changes while off do not request a new wake lock
    dispatchDocEvent('visibilitychange');
    await flushMicrotasks();
    assert.equal(sentinels.length, 2);

    store.destroy();
  });

  it('waits until visible before acquiring Wake Lock and recovers from rejections gracefully', async () => {
    const events = [];
    let shouldReject = true;
    wakeLockImpl = {
      request: async (type) => {
        events.push(`request:${type}:${shouldReject ? 'reject' : 'ok'}`);
        if (shouldReject) {
          throw new Error('NotAllowedError: low battery');
        }
        return createFakeSentinel('wl-recovered', events);
      },
    };

    globalThis.document.visibilityState = 'hidden';
    const store = new VoxLoopStore();
    store.setKeepScreenOn(true);
    await flushMicrotasks();
    assert.deepEqual(events, []);

    // Becomes visible -> first attempt rejects gracefully
    globalThis.document.visibilityState = 'visible';
    dispatchDocEvent('visibilitychange');
    await flushMicrotasks();
    assert.equal(store.keepScreenOn, true);
    assert.deepEqual(events, ['request:screen:reject']);

    // Next visibilitychange retries and succeeds
    shouldReject = false;
    dispatchDocEvent('visibilitychange');
    await flushMicrotasks();
    assert.deepEqual(events, ['request:screen:reject', 'request:screen:ok']);

    store.destroy();
    await flushMicrotasks();
    assert.deepEqual(events, [
      'request:screen:reject',
      'request:screen:ok',
      'release:wl-recovered',
    ]);
  });

  it('syncs browser Wake Lock automatically on startup when persisted as true and releases late sentinels on disable', async () => {
    localStorage.setItem('voxloop.keepScreenOn', 'true');
    const events = [];
    let resolvePending;
    wakeLockImpl = {
      request: () =>
        new Promise((resolve) => {
          events.push('request:pending');
          resolvePending = () => resolve(createFakeSentinel('wl-late', events));
        }),
    };

    const store = new VoxLoopStore();
    assert.equal(store.keepScreenOn, true);
    assert.deepEqual(events, ['request:pending']);

    // Disabling before the in-flight request resolves must immediately release the late sentinel
    store.setKeepScreenOn(false);
    resolvePending();
    await flushMicrotasks();

    assert.deepEqual(events, ['request:pending', 'release:wl-late']);
    store.destroy();
  });
});
