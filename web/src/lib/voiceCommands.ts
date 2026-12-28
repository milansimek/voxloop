import type { DispatchMatchResponse, RoutableSession } from './types';

declare global {
  interface Window {
    __voxloopSwitchChat?: (peer: string, label?: string) => void;
  }
}

const MAX_SWITCH_TARGET_WORDS = 8;
const MAX_EXPLICIT_DISPATCH_WORDS = 6;
const MAX_BARE_ADDRESS_WORDS = 6;

const MATCH_QUERY_DELIMITERS_RE = /[:,!\n]+|\s+[—–-]\s+/g;

const LEADING_FILLER_RE =
  /^(?:(?:(?:ok|okay|alright|hey)[\s,:;—–-]+)?vox\s*loop[\s,:;—–-]+|(?:ok|okay|alright|hey|please)[\s,:;—–-]+)/i;

const BARE_LEADING_FILLER_RE =
  /^(?:(?:(?:ok|okay|alright|all\s+right|hey|hi|hello|yo)[\s,:;!—–-]+)?vox\s*loop[\s,:;!—–-]+|(?:oh\s+yeah|oh\s+well|all\s+right|alright|please|hello|okay|well|umm|hey|ok|oh|yo|hi|uh|um|so)[\s,:;!—–-]+)/i;

const CANCEL_LEADING_FILLER_RE =
  /^(?:(?:(?:ok|okay|alright|all\s+right|hey)[\s,:;!—–-]+)?vox\s*loop[\s,:;!—–-]+|(?:all\s+right|actually|alright|please|sorry|okay|wait|well|nope|umm|hey|ok|oh|uh|um|no)[\s,:;.!?—–-]+)/i;

const UNPIN_LEADING_FILLER_RE =
  /^(?:(?:(?:ok|okay|alright|all\s+right|hey)[\s,:;!—–-]+)?vox\s*loop[\s,:;!—–-]+|(?:all\s+right|actually|alright|please|okay|well|umm|hey|ok|oh|uh|um)[\s,:;.!?—–-]+)/i;

const STANDALONE_UNPIN_RE =
  /^(?:unpin(?:\s+(?:(?:the|this|my)\s+)?(?:session|chat|target))?|unlock\s+(?:(?:the|this|my)\s+)?(?:session|chat|target)|(?:clear|remove)\s+(?:(?:the|my)\s+)?pin|stop\s+pinning)$/i;

const STANDALONE_CANCEL_RE =
  /^(?:cancel(?:\s+(?:that|this|it|(?:the\s+)?message))?|scratch\s+that|never[\s-]?mind|forget\s+(?:it|that)|discard(?:\s+(?:that|message))?|abort(?:\s+(?:that|message))?|disregard(?:\s+that)?|ignore\s+that)$/i;

const TRAILING_CANCEL_SUFFIX_RE =
  /(?:^|[\s,:;.!?—–-])((?:cancel\s+(?:that|this|(?:the\s+)?message)|scratch\s+that|never[\s-]?mind|forget\s+(?:it|that)|discard\s+(?:that|message)|abort\s+message|disregard\s+that))$/i;

const NEGATED_FORGET_PREFIX_RE = /\b(?:don['’]?t|do\s+not|never)$/i;

const SWITCH_CHAT_RE =
  /^(?:(?:switch(?:[\s,:-]+to)?)|(?:open|show|go[\s,:-]+to))[\s,:-]+(?:the[\s,:-]+)?(?:chat|thread|tab|session)(?:[\s,:-]+(?:to|with|for)(?=[\s,:-]))?[\s,:-]+(.+)$/i;

const BARE_PREPOSITION_RE = /^(?:to|with|for|the|a|an|please)$/i;

const BARE_TARGET_FILLER_WORDS = new Set([
  'the',
  'a',
  'an',
  'my',
  'our',
  'this',
  'that',
  'session',
  'agent',
  'project',
  'tab',
  'chat',
  'thread',
]);

const HARNESS_IDENTIFIER_ALIASES: Record<string, readonly string[]> = {
  antigravity: ['antigravity', 'anti', 'gravity', 'agy'],
  claude: ['claude'],
  codex: ['codex'],
  opencode: ['opencode', 'open', 'code'],
  hermes: ['hermes'],
};

const UNADDRESSED_FALLBACK_ROUTES = new Set(['default', 'sole_session', 'active_notify', 'none']);

function tokenizeBareWords(text: string): string[] {
  return text
    .toLowerCase()
    .match(/[\p{L}\p{N}]+/gu)
    ?.filter(Boolean) ?? [];
}

function stripBareLeadingFillers(text: string): string {
  let working = text.trim();
  for (let i = 0; i < 4; i += 1) {
    const next = working.replace(BARE_LEADING_FILLER_RE, '').trim();
    if (next === working) break;
    working = next;
  }
  return working.replace(/(?:,\s*|\s+)please[\p{P}\p{S}\s]*$/iu, '').trim();
}

function buildSessionIdentifierTokens(session: RoutableSession): Set<string> {
  const tokens = new Set<string>();
  const addField = (value: string | null | undefined) => {
    if (!value) return;
    const words = tokenizeBareWords(value);
    for (let i = 0; i < words.length; i += 1) {
      tokens.add(words[i]);
      if (i + 1 < words.length) {
        tokens.add(words[i] + words[i + 1]);
      }
    }
  };

  addField(session.nickname);
  addField(session.title);
  addField(session.project);
  addField(session.peer);
  addField(session.harness);

  const harnessKey = session.harness?.trim().toLowerCase();
  const aliases = harnessKey ? HARNESS_IDENTIFIER_ALIASES[harnessKey] : undefined;
  if (aliases) {
    for (const alias of aliases) {
      tokens.add(alias);
    }
  }

  return tokens;
}

function areAllWordsCoveredBySession(words: readonly string[], sessionTokens: ReadonlySet<string>): boolean {
  let i = 0;
  while (i < words.length) {
    if (i + 1 < words.length && sessionTokens.has(words[i] + words[i + 1])) {
      i += 2;
      continue;
    }
    if (sessionTokens.has(words[i])) {
      i += 1;
      continue;
    }
    return false;
  }
  return true;
}

/**
 * Quick pre-filter for short single-sentence utterances (`<= 6` words) that could
 * be a bare session name (e.g. "Scotty.", "Growth Dashboard.", "Hey Mobile Designer").
 */
export function isPotentialBareSessionAddress(transcript: string): boolean {
  const trimmed = transcript.trim();
  if (!trimmed) return false;
  if (/[.?!]\s+\S/.test(trimmed)) return false;
  const words = tokenizeBareWords(trimmed);
  return words.length > 0 && words.length <= MAX_BARE_ADDRESS_WORDS;
}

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
 * Formats a parsed switch-chat target query for `/api/v1/voice/dispatch/match` so the server's
 * explicit phonetic/fuzzy matcher handles short names (e.g. "ops") and slightly misheard names
 * (e.g. "Etlas", "box loop") cleanly in `Explicit` fuzzy mode.
 */
export function formatSwitchChatMatchQuery(targetQuery: string): string {
  const cleaned = targetQuery
    .trim()
    .replace(MATCH_QUERY_DELIMITERS_RE, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  if (!cleaned) return '';
  const wordCount = cleaned.split(' ').filter(Boolean).length;
  return wordCount <= MAX_EXPLICIT_DISPATCH_WORDS ? `send to ${cleaned}: switch` : cleaned;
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

/**
 * Return `match.matched.session` ONLY when the user spoke a bare session name with
 * no message body and no pending attachments, so callers switch chat instead of
 * dispatching a blank or name-only message.
 *
 * Supports both empty/punctuation-only `cleaned_body` and `crates/server/src/dispatch.rs`'s
 * implicit bare-address response where `address_phrase` is null and `cleaned_body` still
 * contains only the matched session name (plus optional conversational/target fillers).
 */
export function isBareSessionAddress(
  match: DispatchMatchResponse | null | undefined,
  hasPendingAttachments: boolean,
): RoutableSession | null {
  if (hasPendingAttachments) return null;
  if (!match || !match.explicit_address || !match.matched?.session) return null;

  const routedBy = match.routed_by?.trim().toLowerCase();
  if (routedBy && UNADDRESSED_FALLBACK_ROUTES.has(routedBy)) {
    return null;
  }

  const session = match.matched.session;
  const rawBody = (match.cleaned_body ?? '').trim();

  const strippedPunct = rawBody.replace(/^[\p{P}\p{S}\s]+|[\p{P}\p{S}\s]+$/gu, '').trim();
  if (strippedPunct.length === 0) {
    return session;
  }

  const addrPhrase = match.address_phrase?.trim() ?? '';
  if (addrPhrase) {
    const bodyWords = tokenizeBareWords(stripBareLeadingFillers(rawBody));
    const addrWords = tokenizeBareWords(addrPhrase);
    if (bodyWords.length !== addrWords.length) return null;
    for (let i = 0; i < bodyWords.length; i += 1) {
      if (bodyWords[i] !== addrWords[i]) return null;
    }
    return session;
  }

  if (/[.?!]\s+\S/.test(rawBody)) {
    return null;
  }

  const stripped = stripBareLeadingFillers(rawBody);
  const words = tokenizeBareWords(stripped);
  if (words.length === 0 || words.length > MAX_BARE_ADDRESS_WORDS) {
    return null;
  }

  const remaining = words.filter((w) => !BARE_TARGET_FILLER_WORDS.has(w));
  if (remaining.length === 0) {
    return null;
  }

  const sessionTokens = buildSessionIdentifierTokens(session);
  return areAllWordsCoveredBySession(remaining, sessionTokens) ? session : null;
}

/**
 * Return `true` when the user spoke a hands-free cancel command — either a
 * standalone cancel utterance (with optional leading conversational fillers and
 * optional trailing "please") or a trailing self-cancel suffix at the very end
 * of a longer spoken draft (guarding against "don't forget it" / "do not forget that").
 */
export function isCancelVoiceCommand(transcript: string): boolean {
  const trimmed = transcript.trim();
  if (!trimmed) return false;

  let cleaned = trimmed.replace(/[\p{P}\p{S}\s]+$/gu, '').trim();
  cleaned = cleaned.replace(/(?:,\s*|\s+)please$/iu, '').trim();
  cleaned = cleaned.replace(/[\p{P}\p{S}\s]+$/gu, '').trim();
  if (!cleaned) return false;

  let standalone = cleaned.replace(/^[\p{P}\p{S}\s]+/gu, '').trim();
  for (let i = 0; i < 6; i += 1) {
    const next = standalone.replace(CANCEL_LEADING_FILLER_RE, '').trim();
    if (next === standalone) break;
    standalone = next;
  }
  const normalizedStandalone = standalone.replace(/\s+/g, ' ').trim();
  if (normalizedStandalone && STANDALONE_CANCEL_RE.test(normalizedStandalone)) {
    return true;
  }

  const suffixMatch = TRAILING_CANCEL_SUFFIX_RE.exec(cleaned);
  if (!suffixMatch) return false;

  const matchedPhrase = suffixMatch[1];
  if (/^forget\b/i.test(matchedPhrase)) {
    const prefixEnd = cleaned.length - matchedPhrase.length;
    const prefix = cleaned.slice(0, prefixEnd).replace(/[\p{P}\p{S}\s]+$/gu, '').trim();
    if (NEGATED_FORGET_PREFIX_RE.test(prefix)) {
      return false;
    }
  }

  return true;
}

/**
 * Return `true` when the user spoke a standalone unpin voice command (e.g. "unpin",
 * "unpin session", "unlock chat", "clear pin", "stop pinning", with optional leading
 * fillers like "hey"/"okay"/"please" and optional trailing "please"/punctuation).
 *
 * Returns `false` for normal sentences that mention "unpin" in the middle.
 */
export function isUnpinVoiceCommand(transcript: string): boolean {
  const trimmed = transcript.trim();
  if (!trimmed) return false;

  let cleaned = trimmed.replace(/[\p{P}\p{S}\s]+$/gu, '').trim();
  cleaned = cleaned.replace(/(?:,\s*|\s+)please$/iu, '').trim();
  cleaned = cleaned.replace(/[\p{P}\p{S}\s]+$/gu, '').trim();
  if (!cleaned) return false;

  let standalone = cleaned.replace(/^[\p{P}\p{S}\s]+/gu, '').trim();
  for (let i = 0; i < 6; i += 1) {
    const next = standalone.replace(UNPIN_LEADING_FILLER_RE, '').trim();
    if (next === standalone) break;
    standalone = next;
  }
  const normalizedStandalone = standalone.replace(/\s+/g, ' ').trim();
  return Boolean(normalizedStandalone && STANDALONE_UNPIN_RE.test(normalizedStandalone));
}
