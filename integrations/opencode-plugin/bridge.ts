import { spawn as defaultSpawn, type ChildProcess } from 'node:child_process'
import { accessSync, constants as fsConstants } from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { StringDecoder } from 'node:string_decoder'

export interface AttachmentRef {
  id?: string
  url?: string
  mime?: string
  width?: number
  height?: number
  bytes?: number
  filename?: string
  local_path?: string
}

export interface DispatchEvent {
  type: 'dispatch'
  id?: string
  peer?: string
  text: string
  from_device?: string
  created_at?: string
  attachments: AttachmentRef[]
}

export interface SyntheticInput {
  sessionID: string
  text: string
  description?: string
  metadata?: Record<string, unknown>
  delivery?: 'steer' | 'queue'
  resume?: boolean
}

export interface SessionInfoLike {
  id?: string
  parentID?: string | null
}

export interface PluginEventLike {
  type: string
  location?: { directory?: string }
  data?: {
    sessionID?: string
    parentID?: string | null
    location?: { directory?: string }
  }
}

export interface PluginContextLike {
  location?: { directory?: string }
  event: {
    subscribe: (options?: { signal?: AbortSignal }) => AsyncIterable<PluginEventLike>
  }
  session: {
    synthetic: (input: SyntheticInput) => Promise<unknown>
    get?: (input: { sessionID: string }) => Promise<SessionInfoLike | undefined>
  }
}

export type SpawnLike = (
  command: string,
  args: readonly string[],
  options: {
    cwd?: string
    env?: NodeJS.ProcessEnv
    stdio: ['ignore', 'pipe', 'ignore']
  }
) => ChildProcess

export interface VoxloopBridgeOptions {
  spawn?: SpawnLike
  bin?: string
  env?: NodeJS.ProcessEnv
  initialBackoffMs?: number
  maxBackoffMs?: number
  backoffFactor?: number
  stableResetMs?: number
  killGraceMs?: number
  maxSeenIds?: number
  now?: () => number
  onError?: (error: unknown, context: string) => void
}

export interface VoxloopBridge {
  start: () => void
  ensureSession: (sessionID: string) => void
  stopSession: (sessionID: string) => void
  activeSessionIDs: () => string[]
  dispose: () => Promise<void>
}

const DEFAULT_MAX_LINE_BYTES = 1024 * 1024
const DEFAULT_INITIAL_BACKOFF_MS = 1_000
const DEFAULT_MAX_BACKOFF_MS = 30_000
const DEFAULT_BACKOFF_FACTOR = 2
const DEFAULT_STABLE_RESET_MS = 15_000
const DEFAULT_KILL_GRACE_MS = 2_000
const DEFAULT_MAX_SEEN_IDS = 512

const SESSION_ACTIVITY_EVENTS = new Set([
  'session.viewed',
  'session.status',
  'session.execution.started',
  'session.inbox.enqueued',
])

export class LineBuffer {
  private readonly decoder = new StringDecoder('utf8')
  private readonly maxBytes: number
  private remainder = ''

  constructor(maxBytes = DEFAULT_MAX_LINE_BYTES) {
    this.maxBytes = maxBytes
  }

  push(chunk: Buffer | string): string[] {
    const text = typeof chunk === 'string' ? chunk : this.decoder.write(chunk)
    if (!text) return []

    const combined = this.remainder + text
    const lines: string[] = []
    let start = 0

    for (let i = 0; i < combined.length; i++) {
      if (combined.charCodeAt(i) === 10) {
        let end = i
        if (end > start && combined.charCodeAt(end - 1) === 13) end--
        lines.push(combined.slice(start, end))
        start = i + 1
      }
    }

    const tail = combined.slice(start)
    this.remainder = Buffer.byteLength(tail, 'utf8') > this.maxBytes ? '' : tail
    return lines
  }

  flush(): string[] {
    const trailing = this.decoder.end()
    const combined = this.remainder + trailing
    this.remainder = ''
    if (!combined) return []
    const cleaned = combined.endsWith('\r') ? combined.slice(0, -1) : combined
    return cleaned ? [cleaned] : []
  }
}

function asOptionalString(value: unknown): string | undefined {
  if (typeof value !== 'string') return undefined
  const trimmed = value.trim()
  return trimmed.length > 0 ? trimmed : undefined
}

function normalizeAttachments(raw: unknown): AttachmentRef[] {
  if (!Array.isArray(raw)) return []
  const attachments: AttachmentRef[] = []
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue
    const rec = item as Record<string, unknown>
    const ref: AttachmentRef = {}
    const id = asOptionalString(rec.id)
    const url = asOptionalString(rec.url)
    const mime = asOptionalString(rec.mime)
    const filename = asOptionalString(rec.filename)
    const localPath = asOptionalString(rec.local_path)
    if (id) ref.id = id
    if (url) ref.url = url
    if (mime) ref.mime = mime
    if (filename) ref.filename = filename
    if (localPath) ref.local_path = localPath
    if (typeof rec.width === 'number' && Number.isFinite(rec.width)) ref.width = rec.width
    if (typeof rec.height === 'number' && Number.isFinite(rec.height)) ref.height = rec.height
    if (typeof rec.bytes === 'number' && Number.isFinite(rec.bytes)) ref.bytes = rec.bytes
    if (ref.local_path || ref.url || ref.id || ref.filename) {
      attachments.push(ref)
    }
  }
  return attachments
}

export function parseDispatchLine(line: string): DispatchEvent | null {
  const trimmed = line.trim()
  if (!trimmed || !trimmed.startsWith('{')) return null

  let parsed: unknown
  try {
    parsed = JSON.parse(trimmed)
  } catch {
    return null
  }

  if (!parsed || typeof parsed !== 'object') return null
  const record = parsed as Record<string, unknown>
  if (record.type !== 'dispatch') return null

  const text = typeof record.text === 'string' ? record.text.trim() : ''
  const attachments = normalizeAttachments(record.attachments)
  if (!text && attachments.length === 0) return null

  return {
    type: 'dispatch',
    id: asOptionalString(record.id),
    peer: asOptionalString(record.peer),
    text,
    from_device: asOptionalString(record.from_device),
    created_at: asOptionalString(record.created_at),
    attachments,
  }
}

function formatAttachmentLine(att: AttachmentRef): string {
  const target = att.local_path ?? att.url ?? att.id ?? att.filename ?? 'attachment'
  const details: string[] = []
  if (att.filename && att.filename !== target && !target.endsWith(`/${att.filename}`)) {
    details.push(att.filename)
  }
  if (att.mime) details.push(att.mime)
  return details.length > 0 ? `- ${target} (${details.join(', ')})` : `- ${target}`
}

export function formatDispatchPrompt(dispatch: DispatchEvent): {
  text: string
  description: string
  metadata: Record<string, unknown>
} {
  const headerLines = ['[VoxLoop Voice Dispatch]']
  if (dispatch.from_device) headerLines.push(`From: ${dispatch.from_device}`)
  if (dispatch.peer) headerLines.push(`Peer: ${dispatch.peer}`)
  if (dispatch.id) headerLines.push(`Dispatch ID: ${dispatch.id}`)

  const sections: string[] = [headerLines.join('\n')]
  if (dispatch.text) sections.push(dispatch.text)

  if (dispatch.attachments.length > 0) {
    sections.push(
      ['Attachments:', ...dispatch.attachments.map(formatAttachmentLine)].join('\n')
    )
  }

  sections.push(
    'Reply verbally first via `voxloop notify "<short spoken reply>"` (or `voxloop ask --wait "..."` if you need a decision). Do not run `voxloop listen` — this plugin is already streaming voice dispatches continuously.'
  )

  const description = dispatch.from_device
    ? `VoxLoop voice dispatch from ${dispatch.from_device}`
    : 'VoxLoop voice dispatch'

  const metadata: Record<string, unknown> = { source: 'voxloop' }
  if (dispatch.id) metadata.dispatchId = dispatch.id
  if (dispatch.peer) metadata.peer = dispatch.peer
  if (dispatch.from_device) metadata.fromDevice = dispatch.from_device
  if (dispatch.created_at) metadata.createdAt = dispatch.created_at
  if (dispatch.attachments.length > 0) metadata.attachments = dispatch.attachments

  return {
    text: sections.join('\n\n'),
    description,
    metadata,
  }
}

function isExecutable(filePath: string, checkAccess: typeof accessSync): boolean {
  try {
    checkAccess(filePath, fsConstants.X_OK)
    return true
  } catch {
    return false
  }
}

export function resolveVoxloopBin(
  env: NodeJS.ProcessEnv = process.env,
  deps: {
    accessSync?: typeof accessSync
    homedir?: () => string
    platform?: NodeJS.Platform
  } = {}
): string {
  const override = asOptionalString(env.VOXLOOP_BIN)
  if (override) return override

  const checkAccess = deps.accessSync ?? accessSync
  const platform = deps.platform ?? process.platform
  const binaryName = platform === 'win32' ? 'voxloop.exe' : 'voxloop'
  const pathDelimiter = platform === 'win32' ? ';' : ':'

  const pathEnv = env.PATH ?? ''
  for (const entry of pathEnv.split(pathDelimiter)) {
    const dir = entry.trim()
    if (!dir) continue
    const candidate = path.join(dir, binaryName)
    if (isExecutable(candidate, checkAccess)) return candidate
  }

  const home = asOptionalString(env.HOME) ?? (deps.homedir ?? os.homedir)()
  if (home) {
    for (const candidate of [
      path.join(home, '.local', 'bin', binaryName),
      path.join(home, '.cargo', 'bin', binaryName),
    ]) {
      if (isExecutable(candidate, checkAccess)) return candidate
    }
  }

  return binaryName
}

interface SessionWorker {
  sessionID: string
  stopped: boolean
  child: ChildProcess | null
  restartTimer: ReturnType<typeof setTimeout> | null
  killTimer: ReturnType<typeof setTimeout> | null
  backoffMs: number
  startedAt: number
  seenIds: Set<string>
  deliveryChain: Promise<void>
}

export function createVoxloopBridge(
  ctx: PluginContextLike,
  options: VoxloopBridgeOptions = {}
): VoxloopBridge {
  const spawnFn: SpawnLike = options.spawn ?? (defaultSpawn as unknown as SpawnLike)
  const baseEnv = options.env ?? process.env
  const initialBackoffMs = options.initialBackoffMs ?? DEFAULT_INITIAL_BACKOFF_MS
  const maxBackoffMs = options.maxBackoffMs ?? DEFAULT_MAX_BACKOFF_MS
  const backoffFactor = options.backoffFactor ?? DEFAULT_BACKOFF_FACTOR
  const stableResetMs = options.stableResetMs ?? DEFAULT_STABLE_RESET_MS
  const killGraceMs = options.killGraceMs ?? DEFAULT_KILL_GRACE_MS
  const maxSeenIds = options.maxSeenIds ?? DEFAULT_MAX_SEEN_IDS
  const now = options.now ?? Date.now
  const onError = options.onError ?? (() => {})

  const workers = new Map<string, SessionWorker>()
  const pendingChecks = new Set<string>()
  const ignoredChildSessions = new Set<string>()
  const abort = new AbortController()

  let disposed = false
  let started = false
  let eventLoopPromise: Promise<void> | null = null

  function recordSeenId(worker: SessionWorker, id: string): boolean {
    if (worker.seenIds.has(id)) return false
    worker.seenIds.add(id)
    while (worker.seenIds.size > maxSeenIds) {
      const oldest = worker.seenIds.values().next().value
      if (oldest === undefined) break
      worker.seenIds.delete(oldest)
    }
    return true
  }

  function enqueueDispatch(worker: SessionWorker, dispatch: DispatchEvent): void {
    if (worker.stopped || disposed) return
    if (dispatch.id && !recordSeenId(worker, dispatch.id)) return

    const formatted = formatDispatchPrompt(dispatch)
    worker.deliveryChain = worker.deliveryChain
      .then(async () => {
        if (worker.stopped || disposed) return
        await ctx.session.synthetic({
          sessionID: worker.sessionID,
          text: formatted.text,
          description: formatted.description,
          metadata: formatted.metadata,
          resume: true,
        })
      })
      .catch((error) => {
        onError(error, `synthetic delivery failed for session ${worker.sessionID}`)
      })
  }

  function clearWorkerTimers(worker: SessionWorker): void {
    if (worker.restartTimer !== null) {
      clearTimeout(worker.restartTimer)
      worker.restartTimer = null
    }
    if (worker.killTimer !== null) {
      clearTimeout(worker.killTimer)
      worker.killTimer = null
    }
  }

  function terminateChild(worker: SessionWorker): void {
    const child = worker.child
    worker.child = null
    if (!child) return

    if (worker.killTimer !== null) {
      clearTimeout(worker.killTimer)
      worker.killTimer = null
    }

    if (child.exitCode !== null || child.killed) return

    try {
      child.kill('SIGTERM')
    } catch {
      return
    }

    const timer = setTimeout(() => {
      if (worker.killTimer === timer) worker.killTimer = null
      if (child.exitCode === null && !child.killed) {
        try {
          child.kill('SIGKILL')
        } catch {
          // Process already exited.
        }
      }
    }, killGraceMs)
    timer.unref?.()
    worker.killTimer = timer
  }

  function scheduleRestart(worker: SessionWorker): void {
    if (worker.stopped || disposed || worker.restartTimer !== null) return

    const ranMs = now() - worker.startedAt
    if (ranMs >= stableResetMs) {
      worker.backoffMs = initialBackoffMs
    }

    const delayMs = worker.backoffMs
    worker.backoffMs = Math.min(maxBackoffMs, Math.max(initialBackoffMs, Math.round(delayMs * backoffFactor)))

    const timer = setTimeout(() => {
      if (worker.restartTimer === timer) worker.restartTimer = null
      if (worker.stopped || disposed) return
      launchChild(worker)
    }, delayMs)
    timer.unref?.()
    worker.restartTimer = timer
  }

  function launchChild(worker: SessionWorker): void {
    if (worker.stopped || disposed || worker.child !== null) return

    const bin = options.bin ?? resolveVoxloopBin(baseEnv)
    const childEnv: NodeJS.ProcessEnv = {
      ...baseEnv,
      OPENCODE: '1',
      OPENCODE_SESSION_ID: worker.sessionID,
    }

    let child: ChildProcess
    try {
      child = spawnFn(bin, ['listen', '--stream'], {
        cwd: ctx.location?.directory,
        env: childEnv,
        stdio: ['ignore', 'pipe', 'ignore'],
      })
    } catch (error) {
      onError(error, `failed to spawn voxloop for session ${worker.sessionID}`)
      scheduleRestart(worker)
      return
    }

    worker.child = child
    worker.startedAt = now()

    const lineBuffer = new LineBuffer()
    let settled = false

    const handleLines = (lines: string[]) => {
      for (const line of lines) {
        const dispatch = parseDispatchLine(line)
        if (dispatch) enqueueDispatch(worker, dispatch)
      }
    }

    child.stdout?.on('data', (chunk: Buffer | string) => {
      if (worker.child !== child || worker.stopped || disposed) return
      handleLines(lineBuffer.push(chunk))
    })

    // Drain stderr if a custom spawner attached a pipe so backpressure never stalls the child.
    child.stderr?.resume?.()

    const onTerminated = (err?: unknown) => {
      if (settled) return
      settled = true

      if (worker.child === child) {
        handleLines(lineBuffer.flush())
        worker.child = null
      }

      if (worker.killTimer !== null) {
        clearTimeout(worker.killTimer)
        worker.killTimer = null
      }

      if (err) {
        onError(err, `voxloop process error for session ${worker.sessionID}`)
      }

      if (!worker.stopped && !disposed) {
        scheduleRestart(worker)
      }
    }

    child.once('error', (err) => onTerminated(err))
    child.once('exit', () => onTerminated())
    child.once('close', () => onTerminated())
  }

  function ensureSession(sessionID: string): void {
    const id = sessionID.trim()
    if (!id || disposed || workers.has(id)) return

    const worker: SessionWorker = {
      sessionID: id,
      stopped: false,
      child: null,
      restartTimer: null,
      killTimer: null,
      backoffMs: initialBackoffMs,
      startedAt: now(),
      seenIds: new Set(),
      deliveryChain: Promise.resolve(),
    }
    workers.set(id, worker)
    launchChild(worker)
  }

  function stopSession(sessionID: string): void {
    const id = sessionID.trim()
    if (!id) return
    pendingChecks.delete(id)
    ignoredChildSessions.delete(id)

    const worker = workers.get(id)
    if (!worker) return
    worker.stopped = true
    workers.delete(id)
    clearWorkerTimers(worker)
    terminateChild(worker)
  }

  function belongsToOtherLocation(event: PluginEventLike): boolean {
    const ownDir = ctx.location?.directory
    const eventDir = event.location?.directory ?? event.data?.location?.directory
    return Boolean(ownDir && eventDir && eventDir !== ownDir)
  }

  async function maybeTrackExistingSession(sessionID: string): Promise<void> {
    if (
      disposed ||
      workers.has(sessionID) ||
      pendingChecks.has(sessionID) ||
      ignoredChildSessions.has(sessionID)
    ) {
      return
    }

    if (!ctx.session.get) {
      ensureSession(sessionID)
      return
    }

    pendingChecks.add(sessionID)
    try {
      const info = await ctx.session.get({ sessionID })
      if (disposed || !pendingChecks.has(sessionID)) return
      if (info?.parentID) {
        ignoredChildSessions.add(sessionID)
        return
      }
      ensureSession(sessionID)
    } catch (error) {
      onError(error, `session.get failed for session ${sessionID}`)
    } finally {
      pendingChecks.delete(sessionID)
    }
  }

  function handleEvent(event: PluginEventLike): void {
    if (disposed || belongsToOtherLocation(event)) return

    const sessionID = asOptionalString(event.data?.sessionID)
    if (!sessionID) return

    if (event.type === 'session.deleted') {
      stopSession(sessionID)
      return
    }

    if (event.type === 'session.created') {
      if (event.data?.parentID) {
        ignoredChildSessions.add(sessionID)
        return
      }
      ensureSession(sessionID)
      return
    }

    if (SESSION_ACTIVITY_EVENTS.has(event.type)) {
      void maybeTrackExistingSession(sessionID)
    }
  }

  function start(): void {
    if (started || disposed) return
    started = true

    eventLoopPromise = (async () => {
      try {
        for await (const event of ctx.event.subscribe({ signal: abort.signal })) {
          if (disposed) break
          handleEvent(event)
        }
      } catch (error) {
        if (!disposed && !abort.signal.aborted) {
          onError(error, 'event subscription ended unexpectedly')
        }
      }
    })()
  }

  async function dispose(): Promise<void> {
    if (disposed) return
    disposed = true
    abort.abort()

    const chains: Promise<void>[] = []
    for (const worker of Array.from(workers.values())) {
      chains.push(worker.deliveryChain)
      stopSession(worker.sessionID)
    }
    pendingChecks.clear()
    ignoredChildSessions.clear()

    if (eventLoopPromise) {
      await eventLoopPromise
    }
    await Promise.allSettled(chains)
  }

  return {
    start,
    ensureSession,
    stopSession,
    activeSessionIDs: () => Array.from(workers.keys()),
    dispose,
  }
}
