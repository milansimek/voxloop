import type { DictionaryConfig, DictionaryEntry } from './types';

const PHRASE_SEP_RE = /^[ \t\u00a0\-\u2010\u2011\u2013\u2014]$/;
const ALNUM_RE = /^[\p{L}\p{N}]$/u;

function isPhraseSeparator(ch: string): boolean {
  return PHRASE_SEP_RE.test(ch);
}

function isAlnum(ch: string): boolean {
  return ALNUM_RE.test(ch);
}

function tokenizePhrase(phrase: string): string[] {
  const trimmed = phrase.trim();
  if (!trimmed) return [];

  const chars = Array.from(trimmed);
  const firstNonSep = chars.findIndex((c) => !isPhraseSeparator(c));
  let lastNonSep = -1;
  for (let i = chars.length - 1; i >= 0; i -= 1) {
    if (!isPhraseSeparator(chars[i])) {
      lastNonSep = i;
      break;
    }
  }
  if (firstNonSep === -1 || lastNonSep === -1) {
    return [trimmed.toLowerCase()];
  }

  const tokens: string[] = [];
  let tokStart = 0;
  let i = firstNonSep;
  while (i <= lastNonSep) {
    if (isPhraseSeparator(chars[i])) {
      if (i > tokStart) {
        tokens.push(chars.slice(tokStart, i).join('').toLowerCase());
      }
      while (i <= lastNonSep && isPhraseSeparator(chars[i])) {
        i += 1;
      }
      if (i <= lastNonSep) {
        tokStart = i;
      }
    } else {
      i += 1;
    }
  }
  if (tokStart < chars.length) {
    tokens.push(chars.slice(tokStart).join('').toLowerCase());
  }
  return tokens;
}

export function normalizeDictionaryKey(phrase: string): string {
  return tokenizePhrase(phrase).join(' ');
}

interface CompiledRule {
  tokens: string[];
  firstChar: string;
  normCharLen: number;
  to: string;
  isCustom: boolean;
  order: number;
}

function compileRules(
  config: DictionaryConfig,
  builtinEntries: DictionaryEntry[],
): CompiledRule[] {
  const seenKeys = new Set<string>();
  const rules: CompiledRule[] = [];
  let order = 0;

  const pushRule = (from: string, to: string, isCustom: boolean) => {
    const toTrimmed = to.trim();
    if (!toTrimmed) return;
    const tokens = tokenizePhrase(from);
    if (tokens.length === 0) return;
    const firstChar = Array.from(tokens[0])[0];
    if (!firstChar) return;
    const key = tokens.join('\u0000');
    if (seenKeys.has(key)) return;
    seenKeys.add(key);

    const normCharLen =
      tokens.reduce((sum, tok) => sum + Array.from(tok).length, 0) +
      Math.max(0, tokens.length - 1);
    rules.push({
      tokens,
      firstChar,
      normCharLen,
      to: toTrimmed,
      isCustom,
      order,
    });
    order += 1;
  };

  for (const entry of config.entries) {
    if (entry.enabled) {
      pushRule(entry.from, entry.to, true);
    }
  }

  if (config.use_builtin_dev_terms) {
    for (const entry of builtinEntries) {
      if (entry.enabled) {
        pushRule(entry.from, entry.to, false);
      }
    }
  }

  rules.sort((a, b) => {
    if (b.normCharLen !== a.normCharLen) return b.normCharLen - a.normCharLen;
    if (b.tokens.length !== a.tokens.length) return b.tokens.length - a.tokens.length;
    if (a.isCustom !== b.isCustom) return a.isCustom ? -1 : 1;
    return a.order - b.order;
  });

  return rules;
}

function matchTokenCi(chars: string[], start: number, needleLower: string): number | null {
  const needleChars = Array.from(needleLower);
  let hIdx = start;
  let nIdx = 0;
  while (nIdx < needleChars.length) {
    if (hIdx >= chars.length) return null;
    const lowerChars = Array.from(chars[hIdx].toLowerCase());
    for (const lc of lowerChars) {
      if (nIdx >= needleChars.length || needleChars[nIdx] !== lc) {
        return null;
      }
      nIdx += 1;
    }
    hIdx += 1;
  }
  return hIdx;
}

function matchRuleAt(chars: string[], pos: number, rule: CompiledRule): number | null {
  let cursor = pos;
  for (let i = 0; i < rule.tokens.length; i += 1) {
    if (i > 0) {
      const sepStart = cursor;
      while (cursor < chars.length && isPhraseSeparator(chars[cursor])) {
        cursor += 1;
      }
      if (cursor === sepStart) return null;
    }
    const nextCursor = matchTokenCi(chars, cursor, rule.tokens[i]);
    if (nextCursor === null) return null;
    cursor = nextCursor;
  }

  if (cursor < chars.length && isAlnum(chars[cursor])) {
    return null;
  }
  return cursor;
}

/**
 * Client-side mirror of `crates/server/src/dictionary.rs::apply_dictionary`
 * for instant live preview inside Settings.
 */
export function applyDictionaryClient(
  text: string,
  config: DictionaryConfig,
  builtinEntries: DictionaryEntry[],
): string {
  if (!config.enabled || !text) return text;
  const rules = compileRules(config, builtinEntries);
  if (rules.length === 0) return text;

  const chars = Array.from(text);
  const out: string[] = [];
  let pos = 0;
  let prevAlnum = false;

  while (pos < chars.length) {
    const ch = chars[pos];

    if (!prevAlnum) {
      const firstLower = Array.from(ch.toLowerCase())[0] ?? ch;
      let matchedRule: CompiledRule | null = null;
      let matchedEnd = pos;

      for (const rule of rules) {
        if (rule.firstChar !== firstLower) continue;
        const end = matchRuleAt(chars, pos, rule);
        if (end !== null) {
          matchedRule = rule;
          matchedEnd = end;
          break;
        }
      }

      if (matchedRule) {
        out.push(matchedRule.to);
        prevAlnum = matchedEnd > pos ? isAlnum(chars[matchedEnd - 1]) : false;
        pos = matchedEnd;
        continue;
      }
    }

    out.push(ch);
    prevAlnum = isAlnum(ch);
    pos += 1;
  }

  return out.join('');
}
