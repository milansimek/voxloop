import assert from 'node:assert/strict'
import { EventEmitter } from 'node:events'
import { PassThrough } from 'node:stream'
import test from 'node:test'

import {
  LineBuffer,
  createVoxloopBridge,
  formatDispatchPrompt,
  parseDispatchLine,
  resolveVoxloopBin,
} from '../bridge.ts'

function createMockChild() {
  const child = new EventEmitter()
  child.stdout = new PassThrough()
  child.stderr = new PassThrough()
  child.exitCode = null
  child.killed = false
  child.killSignals = []
  child.kill = (signal = 'SIGTERM') => {
    child.killSignals.push(signal)
    child.killed = true
    child.exitCode = 0
    child.stdout.end()
    child.stderr.end()
    queueMicrotask(() => {
      child.emit('exit', 0, signal)
      child.emit('close', 0, signal)
    })
    return true
  }
  child.crash = (code = 1) => {
    child.exitCode = code
    child.stdout.end()
    child.stderr.end()
    child.emit('exit', code, null)
    child.emit('close', code, null)
  }
  return child
}

function createEventBus() {
  const queue = []
  const waiters = []
  let closed = false

  function push(event) {
    if (closed) return
    const waiter = waiters.shift()
    if (waiter) {
      waiter({ value: event, done: false })
    } else {
      queue.push(event)
    }
  }

  function close() {
    if (closed) return
    closed = true
    while (waiters.length > 0) {
      waiters.shift()({ value: undefined, done: true })
    }
  }

  function subscribe({ signal } = {}) {
    signal?.addEventListener('abort', close, { once: true })
    return {
      [Symbol.asyncIterator]() {
        return {
          next() {
            if (queue.length > 0) {
              return Promise.resolve({ value: queue.shift(), done: false })
            }
            if (closed || signal?.aborted) {
              return Promise.resolve({ value: undefined, done: true })
            }
            return new Promise((resolve) => waiters.push(resolve))
          },
        }
      },
    }
  }

  return { push, close, subscribe }
}

async function flushAsync(turns = 6) {
  for (let i = 0; i < turns; i++) {
    await new Promise((resolve) => setImmediate(resolve))
  }
}

test('LineBuffer reassembles NDJSON lines across arbitrary chunk and UTF-8 boundaries', () => {
  const buffer = new LineBuffer()
  const payload = JSON.stringify({
    type: 'dispatch',
    id: 'dsp-utf8',
    text: 'Check café metrics — 🚀',
  })
  const raw = Buffer.from(`${payload}\r\n{"type":"ready"}\n{"type":"dispatch","id":"dsp-2","text":"Done"}`, 'utf8')

  const collected = []
  for (let i = 0; i < raw.length; i += 3) {
    collected.push(...buffer.push(raw.subarray(i, i + 3)))
  }
  collected.push(...buffer.flush())

  assert.equal(collected.length, 3)
  assert.deepEqual(parseDispatchLine(collected[0]), {
    type: 'dispatch',
    id: 'dsp-utf8',
    peer: undefined,
    text: 'Check café metrics — 🚀',
    from_device: undefined,
    created_at: undefined,
    attachments: [],
  })
  assert.equal(parseDispatchLine(collected[1]), null)
  assert.equal(parseDispatchLine(collected[2])?.id, 'dsp-2')
})

test('formatDispatchPrompt formats device, local attachment paths, fallback URLs, and notify reminder', () => {
  const formatted = formatDispatchPrompt({
    type: 'dispatch',
    id: 'dsp-42',
    peer: 'opencode-demo-a1b2',
    text: 'Look at this failing trace and explain what broke.',
    from_device: 'Phone',
    created_at: '2026-01-01T12:00:00Z',
    attachments: [
      {
        id: 'att-1',
        url: 'https://voice.example.ts.net/api/v1/attachments/att-1',
        mime: 'image/png',
        filename: 'trace.png',
        local_path: '/tmp/voxloop-attachments/att-1-trace.png',
      },
      {
        id: 'att-2',
        url: 'https://voice.example.ts.net/api/v1/attachments/att-2',
        mime: 'text/plain',
      },
    ],
  })

  assert.equal(formatted.description, 'VoxLoop voice dispatch from Phone')
  assert.match(formatted.text, /\[VoxLoop Voice Dispatch\]/)
  assert.match(formatted.text, /From: Phone/)
  assert.match(formatted.text, /Peer: opencode-demo-a1b2/)
  assert.match(formatted.text, /Look at this failing trace and explain what broke\./)
  assert.match(formatted.text, /- \/tmp\/voxloop-attachments\/att-1-trace\.png \(trace\.png, image\/png\)/)
  assert.match(formatted.text, /- https:\/\/voice\.example\.ts\.net\/api\/v1\/attachments\/att-2 \(text\/plain\)/)
  assert.match(formatted.text, /voxloop notify/)
  assert.equal(formatted.metadata.source, 'voxloop')
  assert.equal(formatted.metadata.dispatchId, 'dsp-42')
  assert.equal(formatted.metadata.fromDevice, 'Phone')
  assert.equal(formatted.metadata.attachments.length, 2)
})

test('bridge spawns one listener per top-level session, streams NDJSON dispatches, deduplicates IDs, and cleans up on delete', async () => {
  const bus = createEventBus()
  const spawns = []
  const synthetics = []

  const bridge = createVoxloopBridge(
    {
      location: { directory: '/workspace/demo-app' },
      event: { subscribe: bus.subscribe },
      session: {
        synthetic: async (input) => {
          synthetics.push(input)
        },
      },
    },
    {
      bin: '/usr/local/bin/voxloop',
      spawn: (command, args, opts) => {
        const child = createMockChild()
        spawns.push({ command, args, opts, child })
        return child
      },
    }
  )

  bridge.start()

  // Child subagent session with parentID must be ignored.
  bus.push({
    type: 'session.created',
    data: { sessionID: 'ses-subagent', parentID: 'ses-main' },
  })
  // Top-level session creates exactly one listener even if repeated events arrive.
  bus.push({
    type: 'session.created',
    data: { sessionID: 'ses-main' },
  })
  bus.push({
    type: 'session.viewed',
    data: { sessionID: 'ses-main' },
  })
  await flushAsync()

  assert.equal(spawns.length, 1)
  assert.equal(spawns[0].command, '/usr/local/bin/voxloop')
  assert.deepEqual(spawns[0].args, ['listen', '--stream'])
  assert.equal(spawns[0].opts.cwd, '/workspace/demo-app')
  assert.equal(spawns[0].opts.env.OPENCODE, '1')
  assert.equal(spawns[0].opts.env.OPENCODE_SESSION_ID, 'ses-main')
  assert.deepEqual(bridge.activeSessionIDs(), ['ses-main'])

  const child = spawns[0].child
  // Non-dispatch lines and malformed lines are safely ignored.
  child.stdout.write('not-json\n{"type":"ready","peer":"opencode-demo-sesm"}\n')

  // Split a dispatch across two chunks, then send a duplicate ID and a second unique dispatch.
  const first = JSON.stringify({
    type: 'dispatch',
    id: 'dsp-100',
    peer: 'opencode-demo-sesm',
    text: 'Run the billing tests',
    from_device: 'Desktop',
    attachments: [{ id: 'att-9', local_path: '/var/tmp/log.txt', mime: 'text/plain' }],
  })
  child.stdout.write(first.slice(0, 28))
  child.stdout.write(`${first.slice(28)}\n`)
  child.stdout.write(`${first}\n`)
  child.stdout.write(
    `${JSON.stringify({ type: 'dispatch', id: 'dsp-101', text: 'Summarize failures' })}\n`
  )
  await flushAsync()

  assert.equal(synthetics.length, 2)
  assert.equal(synthetics[0].sessionID, 'ses-main')
  assert.equal(synthetics[0].resume, true)
  assert.equal(synthetics[0].description, 'VoxLoop voice dispatch from Desktop')
  assert.equal(synthetics[0].metadata.dispatchId, 'dsp-100')
  assert.match(synthetics[0].text, /Run the billing tests/)
  assert.match(synthetics[0].text, /\/var\/tmp\/log\.txt/)
  assert.equal(synthetics[1].metadata.dispatchId, 'dsp-101')
  assert.match(synthetics[1].text, /Summarize failures/)

  // Session deletion kills the child cleanly and stops tracking the session.
  bus.push({
    type: 'session.deleted',
    data: { sessionID: 'ses-main' },
  })
  await flushAsync()

  assert.deepEqual(child.killSignals, ['SIGTERM'])
  assert.deepEqual(bridge.activeSessionIDs(), [])

  await bridge.dispose()
})

test('bridge tracks resumed top-level sessions via session.get and auto-restarts crashed listener with backoff until disposed', async () => {
  const bus = createEventBus()
  const spawns = []
  const synthetics = []

  const bridge = createVoxloopBridge(
    {
      location: { directory: '/workspace/demo-app' },
      event: { subscribe: bus.subscribe },
      session: {
        get: async ({ sessionID }) => ({
          id: sessionID,
          parentID: sessionID === 'ses-child' ? 'ses-resumed' : undefined,
        }),
        synthetic: async (input) => {
          synthetics.push(input)
        },
      },
    },
    {
      bin: '/usr/local/bin/voxloop',
      initialBackoffMs: 15,
      maxBackoffMs: 60,
      backoffFactor: 2,
      spawn: (command, args, opts) => {
        const child = createMockChild()
        spawns.push({ command, args, opts, child })
        return child
      },
    }
  )

  bridge.start()

  bus.push({ type: 'session.viewed', data: { sessionID: 'ses-child' } })
  bus.push({ type: 'session.viewed', data: { sessionID: 'ses-resumed' } })
  await flushAsync()

  assert.equal(spawns.length, 1)
  assert.equal(spawns[0].opts.env.OPENCODE_SESSION_ID, 'ses-resumed')

  // Simulate unexpected exit and verify auto-restart keeps deduplicating prior IDs.
  spawns[0].child.stdout.write(`${JSON.stringify({ type: 'dispatch', id: 'dsp-keep', text: 'First pass' })}\n`)
  await flushAsync()
  spawns[0].child.crash(1)

  await new Promise((resolve) => setTimeout(resolve, 40))
  assert.equal(spawns.length, 2)

  // Duplicate dispatch after reconnect must be suppressed; new dispatch delivered.
  spawns[1].child.stdout.write(
    `${JSON.stringify({ type: 'dispatch', id: 'dsp-keep', text: 'First pass' })}\n` +
      `${JSON.stringify({ type: 'dispatch', id: 'dsp-after', text: 'Second pass' })}\n`
  )
  await flushAsync()

  assert.equal(synthetics.length, 2)
  assert.equal(synthetics[0].metadata.dispatchId, 'dsp-keep')
  assert.equal(synthetics[1].metadata.dispatchId, 'dsp-after')

  await bridge.dispose()
  assert.deepEqual(spawns[1].child.killSignals, ['SIGTERM'])
  assert.deepEqual(bridge.activeSessionIDs(), [])
})

test('resolveVoxloopBin respects VOXLOOP_BIN, PATH, and ~/.local/bin fallback', () => {
  assert.equal(resolveVoxloopBin({ VOXLOOP_BIN: '/custom/voxloop' }), '/custom/voxloop')

  const fromLocalBin = resolveVoxloopBin(
    { PATH: '/usr/bin:/bin', HOME: '/home/tester' },
    {
      platform: 'linux',
      accessSync: (candidate) => {
        if (candidate !== '/home/tester/.local/bin/voxloop') {
          throw new Error('ENOENT')
        }
      },
    }
  )
  assert.equal(fromLocalBin, '/home/tester/.local/bin/voxloop')
})
