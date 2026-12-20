import type { DispatchMatchResponse, RoutableSession } from './types';

declare global {
  interface Window {
    __voxloopSwitchChat?: (peer: string, label?: string) => void;
  }
}

const MAX_SWITCH_TARGET_WORDS = 8;

const LEADING_FILLER_RE =
  /^(?:(?:(?:ok|okay|alright|hey)[\s,:;—–-]+)?vox\s*loop[\s,:;—–-]+|(?:ok|okay|alright|hey|please)[\s,:;—–-]+)/i;

const SWITCH_CHAT_RE =
  /^(?:(?:switch(?:\s+to)?\s+(?:the\s+)?(?:chat|thread|tab|session))|(?:(?:open|show|go\s+to)\s+(?:the\s+)?chat))(?:\s+(?:to|with|for)(?=[\s:,-]))?[\s:,-]+(.+)$/i;

const BARE_PREPOSITION_RE = /^(?:to|with|for|the|a|an)$/i;

const UNADDRESSED_FALLBACK_ROUTES = new Set(['default', 'sole_session', 'active_notify']);

/**
 * Parse a short spoken voice command that switches the active Chat thread
 * (e.g. "Switch chat Scotty.", "hey voxloop, open chat growth dashboard").
 *
 * Returns the trimmed session query string, or `null` for normal messages
 * and multi-sentence instructions.
 */
export function parseSwitchChatCommand(transcript: string): string | null {
  let text = transcript.trim();
  if (!text) return null;

  for (let i = 0; i < 4; i += 1) {
    const next = text.replace(LEADING_FILLER_RE, '').trim();
    if (next === text) break;
    text = next;
  }
  if (!text) return null;

  const match = SWITCH_CHAT_RE.exec(text);
  if (!match) return null;

  let rawTarget = match[1].trim();
  rawTarget = rawTarget.replace(/[.?!,;:\s"'”’]+$/u, '').trim();
  rawTarget = rawTarget.replace(/(?:,\s*|\s+)please$/i, '').trim();
  rawTarget = rawTarget.replace(/^[\s:,-]+/, '').trim();
  rawTarget = rawTarget.replace(/^["'“‘]+|["'”’]+$/gu, '').trim();

  if (!rawTarget || BARE_PREPOSITION_RE.test(rawTarget)) {
    return null;
  }

  if (/[.?!]\s+\S/.test(rawTarget)) {
    return null;
  }

  const words = rawTarget.split(/\s+/).filter(Boolean);
  if (words.length === 0 || words.length > MAX_SWITCH_TARGET_WORDS) {
    return null;
  }

  return rawTarget;
}

/**
 * Extract a matched session from `/dispatch/match` for a switch-chat voice command,
 * ignoring unaddressed catch-all fallbacks (`default`, `sole_session`, `active_notify`).
 */
export function resolveMatchedSwitchSession(
  res: DispatchMatchResponse | null | undefined,
): RoutableSession | null {
  if (!res?.matched?.session) return null;
  const routedBy = res.routed_by?.trim().toLowerCase();
  if (routedBy && UNADDRESSED_FALLBACK_ROUTES.has(routedBy)) {
    return null;
  }
  return res.matched.session;
}
