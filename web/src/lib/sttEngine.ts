const TOKEN_CASING: Readonly<Record<string, string>> = {
  ai: 'AI',
  api: 'API',
  asr: 'ASR',
  ct2: 'CT2',
  ggml: 'GGML',
  gguf: 'GGUF',
  gpt: 'GPT',
  hd: 'HD',
  mlx: 'MLX',
  onnx: 'ONNX',
  openai: 'OpenAI',
  stt: 'STT',
  tdt: 'TDT',
  tts: 'TTS',
};

const TRAILING_RUNTIME_TAGS = new Set(['onnx', 'ct2', 'int8', 'fp16', 'fp32', 'ggml', 'gguf']);
const PROVIDER_WRAPPER_RE = /^(?:openai[-_]?compat|openai|remote|local|stt|asr)$/i;

function extractModelId(raw: string): string {
  let model = raw.trim();

  // Handle "openai_compat (model)" or "model (local)" wrappers
  const parenMatch = model.match(/^([a-z0-9_.-]+)\s*\(([^)]+)\)\s*$/i);
  if (parenMatch) {
    const outer = parenMatch[1].trim();
    const inner = parenMatch[2].trim();
    if (PROVIDER_WRAPPER_RE.test(outer) && inner && !inner.includes('://')) {
      model = inner;
    } else if (PROVIDER_WRAPPER_RE.test(inner)) {
      model = outer;
    }
  } else {
    // Handle "provider:model" wrappers (e.g. "openai_compat:whisper-large-v3-turbo")
    const colonMatch = model.match(/^([a-z0-9_-]+):(.+)$/i);
    if (colonMatch && !/^https?$/i.test(colonMatch[1]) && !colonMatch[2].startsWith('//')) {
      model = colonMatch[2].trim();
    }
  }

  // Drop HuggingFace-style org/namespace prefix (e.g. "openai/whisper-large-v3-turbo")
  const slashIdx = model.lastIndexOf('/');
  if (slashIdx !== -1 && slashIdx < model.length - 1) {
    model = model.slice(slashIdx + 1).trim();
  }
  return model;
}

function formatGenericToken(token: string): string {
  const lower = token.toLowerCase();
  const known = TOKEN_CASING[lower];
  if (known) return known;
  // Version tokens like "v3", "v2.1"
  if (/^v\d+(?:\.\d+)?$/.test(lower)) {
    return lower;
  }
  // Parameter counts like "0.6b", "1b", "82m"
  if (/^\d+(?:\.\d+)?[bm]$/.test(lower)) {
    return lower.slice(0, -1) + lower.slice(-1).toUpperCase();
  }
  // Preserve mixed-case identifiers like "SenseVoiceSmall" or "Qwen3"
  if (/[A-Z]/.test(token) && /[a-z]/.test(token)) {
    return token;
  }
  // Keep numeric/alphanumeric codes like "4o" or "3" intact
  if (/^\d/.test(token)) {
    return token;
  }
  return lower[0].toUpperCase() + lower.slice(1);
}

/**
 * Formats a raw server `stt_engine` identifier into a short, human-readable label
 * for the Settings engine health tile.
 */
export function formatSttEngineName(raw: string | null | undefined): string {
  const trimmed = raw?.trim() ?? '';
  if (!trimmed) return 'STT Engine';

  const model = extractModelId(trimmed);
  const lower = model.toLowerCase();

  if (lower.includes('parakeet')) {
    const versionMatch = lower.match(/(?:^|[-_\s.])v(\d+(?:\.\d+)?)(?:$|[-_\s.])/);
    const version = versionMatch?.[1];
    return version ? `Parakeet v${version}` : 'Parakeet v3';
  }

  if (lower.includes('whisper')) {
    const isDistil = lower.includes('distil');
    const isTurbo = lower.includes('turbo');
    const versionMatch = lower.match(/(?:^|[-_\s.])v(\d+(?:\.\d+)?)(?:$|[-_\s.])/);
    const whisperNumMatch = lower.match(/whisper[-_\s]?(\d+(?:\.\d+)?)(?:$|[-_\s.])/);
    const prefix = isDistil ? 'Distil Whisper' : 'Whisper';

    if (versionMatch?.[1]) {
      return isTurbo ? `${prefix} v${versionMatch[1]} Turbo` : `${prefix} v${versionMatch[1]}`;
    }
    if (isTurbo) {
      return `${prefix} v3 Turbo`;
    }
    if (whisperNumMatch?.[1]) {
      return `${prefix} ${whisperNumMatch[1]}`;
    }
    const sizeMatch = lower.match(/(?:^|[-_\s.])(tiny|base|small|medium|large)(?:$|[-_\s.])/);
    if (sizeMatch?.[1]) {
      const sizeLabel = sizeMatch[1][0].toUpperCase() + sizeMatch[1].slice(1);
      return `${prefix} ${sizeLabel}`;
    }
    return `${prefix} v3 Turbo`;
  }

  const tokens = model.split(/[-_\s]+/).filter(Boolean);
  while (tokens.length > 1 && TRAILING_RUNTIME_TAGS.has(tokens[tokens.length - 1].toLowerCase())) {
    tokens.pop();
  }
  if (tokens.length === 0) return 'STT Engine';

  return tokens.map(formatGenericToken).join(' ');
}
