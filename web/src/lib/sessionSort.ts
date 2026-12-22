import type { RoutableSession, SentDispatchItem, VoiceMessage } from './types';

export const SESSION_SORT_MODES = ['recent', 'status', 'name'] as const;
export type SessionSortMode = (typeof SESSION_SORT_MODES)[number];
export const DEFAULT_SESSION_SORT_MODE: SessionSortMode = 'recent';
export const STORAGE_SESSIONS_SORT = 'voxloop.sessionsSort';

export interface SortSessionsContext {
  messages: readonly VoiceMessage[];
  dispatches: readonly SentDispatchItem[];
  nicknames?: Readonly<Record<string, string>>;
  lastActivityByPeer?: ReadonlyMap<string, string>;
}

function parseTimestampMs(iso: string | null | undefined): number | null {
  if (!iso) return null;
  const trimmed = iso.trim();
  if (!trimmed) return null;
  const ts = Date.parse(trimmed);
  return Number.isNaN(ts) ? null : ts;
}

function compareIsoDesc(aIso: string | null | undefined, bIso: string | null | undefined): number {
  const aTs = parseTimestampMs(aIso);
  const bTs = parseTimestampMs(bIso);
  if (aTs !== null && bTs !== null && aTs !== bTs) {
    return bTs - aTs;
  }
  if (aTs !== null && bTs === null) return -1;
  if (aTs === null && bTs !== null) return 1;
  return (bIso ?? '').localeCompare(aIso ?? '');
}

export function sessionSortLabel(
  session: RoutableSession,
  nicknames?: Readonly<Record<string, string>>,
): string {
  return (
    session.nickname?.trim() ||
    nicknames?.[session.peer]?.trim() ||
    session.title?.trim() ||
    session.project?.trim() ||
    session.peer
  );
}

function compareSessionLabels(
  a: RoutableSession,
  b: RoutableSession,
  nicknames?: Readonly<Record<string, string>>,
): number {
  const labelA = sessionSortLabel(a, nicknames);
  const labelB = sessionSortLabel(b, nicknames);
  const cmp = labelA.localeCompare(labelB, undefined, { sensitivity: 'base' });
  if (cmp !== 0) return cmp;
  return a.peer.localeCompare(b.peer);
}

function compareStatusFallback(
  a: RoutableSession,
  b: RoutableSession,
  nicknames?: Readonly<Record<string, string>>,
): number {
  if (a.listening !== b.listening) return a.listening ? -1 : 1;
  const seenCmp = compareIsoDesc(a.last_seen_at, b.last_seen_at);
  if (seenCmp !== 0) return seenCmp;
  return compareSessionLabels(a, b, nicknames);
}

/**
 * Computes the latest communication timestamp (ISO string) per session `peer`
 * across both incoming agent messages (`msg.agent_peer`, considering `created_at`
 * and `replied_at`) and outgoing user dispatches (`disp.peer`, considering `created_at`).
 */
export function buildSessionLastActivityMap(
  messages: readonly VoiceMessage[],
  dispatches: readonly SentDispatchItem[],
): Map<string, string> {
  const latest = new Map<string, { iso: string; ts: number }>();

  const record = (rawPeer: string | null | undefined, rawIso: string | null | undefined): void => {
    const peer = rawPeer?.trim();
    if (!peer) return;
    const ts = parseTimestampMs(rawIso);
    if (ts === null || !rawIso) return;
    const iso = rawIso.trim();
    const prev = latest.get(peer);
    if (!prev || ts > prev.ts || (ts === prev.ts && iso > prev.iso)) {
      latest.set(peer, { iso, ts });
    }
  };

  for (const msg of messages) {
    record(msg.agent_peer, msg.created_at);
    if (msg.replied_at) {
      record(msg.agent_peer, msg.replied_at);
    }
  }

  for (const disp of dispatches) {
    record(disp.peer, disp.created_at);
  }

  const out = new Map<string, string>();
  for (const [peer, entry] of latest.entries()) {
    out.set(peer, entry.iso);
  }
  return out;
}

/**
 * Resolves the newest communication timestamp (ISO string) for `session` by taking
 * the maximum of `session.last_interaction_at` (full server history) and any
 * live in-memory activity in `activityByPeer`.
 */
export function resolveSessionLastActivity(
  session: Pick<RoutableSession, 'peer' | 'last_interaction_at'>,
  activityByPeer?: ReadonlyMap<string, string>,
): string | null {
  const fromMap = activityByPeer?.get(session.peer.trim()) ?? null;
  const fromSession = session.last_interaction_at ?? null;
  const mapTs = parseTimestampMs(fromMap);
  const sessionTs = parseTimestampMs(fromSession);

  if (mapTs === null && sessionTs === null) return null;
  if (mapTs !== null && sessionTs === null) return fromMap!.trim();
  if (mapTs === null && sessionTs !== null) return fromSession!.trim();
  if (mapTs! !== sessionTs!) {
    return mapTs! > sessionTs! ? fromMap!.trim() : fromSession!.trim();
  }
  const mapIso = fromMap!.trim();
  const sessionIso = fromSession!.trim();
  return mapIso >= sessionIso ? mapIso : sessionIso;
}

/**
 * Returns a new array of sessions sorted according to `mode`:
 * - `'recent'`: sessions with communication history first (newest activity first),
 *   followed by sessions without history (listening first, then `last_seen_at` desc, then name A-Z).
 * - `'status'`: listening sessions first, then `last_seen_at` desc, then name A-Z.
 * - `'name'`: alphabetical by display label (`nickname || title || project || peer`),
 *   with listening and `last_seen_at` desc tie-breakers.
 */
export function sortSessions(
  sessions: readonly RoutableSession[],
  mode: SessionSortMode,
  context: SortSessionsContext,
): RoutableSession[] {
  const { messages, dispatches, nicknames } = context;

  if (mode === 'status') {
    return [...sessions].sort((a, b) => compareStatusFallback(a, b, nicknames));
  }

  if (mode === 'name') {
    return [...sessions].sort((a, b) => {
      const labelA = sessionSortLabel(a, nicknames);
      const labelB = sessionSortLabel(b, nicknames);
      const labelCmp = labelA.localeCompare(labelB, undefined, { sensitivity: 'base' });
      if (labelCmp !== 0) return labelCmp;
      if (a.listening !== b.listening) return a.listening ? -1 : 1;
      const seenCmp = compareIsoDesc(a.last_seen_at, b.last_seen_at);
      if (seenCmp !== 0) return seenCmp;
      return a.peer.localeCompare(b.peer);
    });
  }

  const activityMap =
    context.lastActivityByPeer ?? buildSessionLastActivityMap(messages, dispatches);

  return [...sessions].sort((a, b) => {
    const aAct = resolveSessionLastActivity(a, activityMap);
    const bAct = resolveSessionLastActivity(b, activityMap);

    if (aAct && bAct) {
      const actCmp = compareIsoDesc(aAct, bAct);
      if (actCmp !== 0) return actCmp;
    } else if (aAct !== bAct) {
      return aAct ? -1 : 1;
    }

    return compareStatusFallback(a, b, nicknames);
  });
}

export function parseSessionSortMode(raw: unknown): SessionSortMode {
  if (typeof raw === 'string' && (SESSION_SORT_MODES as readonly string[]).includes(raw)) {
    return raw as SessionSortMode;
  }
  return DEFAULT_SESSION_SORT_MODE;
}

export function loadSessionsSortMode(): SessionSortMode {
  try {
    return parseSessionSortMode(localStorage.getItem(STORAGE_SESSIONS_SORT));
  } catch {
    return DEFAULT_SESSION_SORT_MODE;
  }
}

export function saveSessionsSortMode(mode: SessionSortMode): void {
  try {
    localStorage.setItem(STORAGE_SESSIONS_SORT, mode);
  } catch {
    // Ignore storage write errors
  }
}

export function formatLastMessageAge(
  iso: string | null | undefined,
  nowMs: number = Date.now(),
): string {
  const ts = parseTimestampMs(iso);
  if (ts === null) return '';
  const diffSec = Math.max(0, Math.floor((nowMs - ts) / 1000));
  if (diffSec < 45) return 'Last msg now';
  if (diffSec < 3600) return `Last msg ${Math.floor(diffSec / 60)}m ago`;
  if (diffSec < 86_400) return `Last msg ${Math.floor(diffSec / 3600)}h ago`;
  if (diffSec < 604_800) return `Last msg ${Math.floor(diffSec / 86_400)}d ago`;
  const dateLabel = new Date(ts).toLocaleDateString(undefined, {
    month: 'short',
    day: 'numeric',
  });
  return `Last msg ${dateLabel}`;
}
