import type { ScreenshotMode } from './types';

const REGION_PATTERNS: readonly RegExp[] = [
  /\b(?:attach|select|capture|grab|take)\s+(?:a\s+|an\s+|the\s+)?(?:screen\s+)?region\b/i,
  /\b(?:snip|capture|select)\s+(?:a\s+|an\s+|the\s+|this\s+)?(?:screen|area|region)\b/i,
  /\b(?:attach|send|include)\s+(?:a\s+|an\s+|the\s+)?(?:screen\s+)?snip\b/i,
];

const CLIPBOARD_PATTERNS: readonly RegExp[] = [
  /\b(?:attach|send|include|paste|grab)\s+(?:the\s+|a\s+|my\s+)?clipboard(?:\s+(?:image|screenshot))?\b/i,
  /\b(?:attach|send|include|paste|grab|take)\s+(?:a\s+|an\s+|the\s+|my\s+)?(?:screenshot|image)\s+from\s+(?:the\s+|my\s+)?clipboard\b/i,
  /\bpaste\s+(?:a\s+|the\s+|my\s+)?(?:screenshot|image)\b/i,
];

const MONITOR_PATTERNS: readonly RegExp[] = [
  /\b(?:attach|capture|screenshot|send|include|grab)\s+(?:of\s+)?(?:(?:the|this|my)\s+)?(?:(?:current|entire|full|whole)\s+)?(?:monitor|display)\b/i,
  /\b(?:attach|capture|send|include|grab)\s+(?:(?:the|this|my)\s+)?(?:(?:entire|full|whole)\s+)?screen\b/i,
  /\bscreenshot\s+(?:of\s+)?(?:(?:the|this|my)\s+)?(?:entire|full|whole)\s+(?:monitor|screen|display)\b/i,
  /\b(?:entire|full|whole)\s+(?:monitor|screen|display)\s+screenshot\b/i,
];

const WINDOW_PATTERNS: readonly RegExp[] = [
  /\b(?:attach|take|send|include|grab|capture|share)\s+(?:a\s+|an\s+|the\s+|this\s+|my\s+)?screenshot\b/i,
  /\b(?:attach|capture|screenshot|send|include|grab)\s+(?:of\s+)?(?:the\s+|this\s+|my\s+|active\s+)?window\b/i,
  /\blook\s+at\s+(?:my|this|the)\s+screen\b/i,
];

export function detectDesktopScreenshotCommand(transcript: string): ScreenshotMode | null {
  const normalized = transcript
    .replace(/['’]/g, "'")
    .replace(/[^\p{L}\p{N}'\s]+/gu, ' ')
    .replace(/\s+/g, ' ')
    .trim();

  if (!normalized) return null;

  for (const pattern of REGION_PATTERNS) {
    if (pattern.test(normalized)) return 'region';
  }
  for (const pattern of CLIPBOARD_PATTERNS) {
    if (pattern.test(normalized)) return 'clipboard';
  }
  for (const pattern of MONITOR_PATTERNS) {
    if (pattern.test(normalized)) return 'current_monitor';
  }
  for (const pattern of WINDOW_PATTERNS) {
    if (pattern.test(normalized)) return 'active_window';
  }
  return null;
}

export function screenshotModeLabel(mode: ScreenshotMode): string {
  switch (mode) {
    case 'active_window':
      return 'Active window';
    case 'current_monitor':
      return 'Current monitor';
    case 'region':
      return 'Selected region';
    case 'clipboard':
      return 'Clipboard';
  }
}
