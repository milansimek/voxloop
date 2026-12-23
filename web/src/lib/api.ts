import {
  API_PREFIX,
  type ActiveSpeakerRequest,
  type AttachmentRef,
  type BrowserActionRequest,
  type BrowserActionResponse,
  type DictionaryResponse,
  type DispatchConfigResponse,
  type DispatchMatchRequest,
  type DispatchMatchResponse,
  type DispatchSendRequest,
  type DispatchSendResponse,
  type DndRequest,
  type MarkAllReadResponse,
  type OpenUrlRequest,
  type OpenUrlResponse,
  type PushSubscriptionRequest,
  type RegisterDeviceRequest,
  type ReplyRequest,
  type ReplyResponse,
  type RoutableSession,
  type ServerConfigInfo,
  type SpeakerEnrollResponse,
  type SpeakerProfileStatus,
  type SpeakerVerifyResponse,
  type TranscribeResponse,
  type UpdateDictionaryRequest,
  type UpdateDispatchConfigRequest,
  type UpdateSpeakerSettingsRequest,
  type UpdateVoiceConfigRequest,
  type VoiceMessage,
  type VoicePreviewRequest,
  type VoicePreviewResponse,
  type VoicesCatalogResponse,
  type WindowActionResult,
} from './types';

const TRANSCRIBE_TIMEOUT_MS = 25_000;
const TRANSCRIBE_RETRY_DELAY_MS = 800;
const RETRYABLE_TRANSCRIBE_STATUSES = new Set([502, 503, 504]);

class TranscribeAttemptError extends Error {
  constructor(
    message: string,
    readonly retryable: boolean,
  ) {
    super(message);
  }
}

function createAbortError(message = 'The operation was aborted.'): DOMException {
  return new DOMException(message, 'AbortError');
}

function sleep(ms: number, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) {
    return Promise.reject(createAbortError('Request cancelled.'));
  }
  return new Promise((resolve, reject) => {
    const onAbort = () => {
      window.clearTimeout(timer);
      reject(createAbortError('Request cancelled.'));
    };
    const timer = window.setTimeout(() => {
      signal?.removeEventListener('abort', onAbort);
      resolve();
    }, ms);
    signal?.addEventListener('abort', onAbort, { once: true });
  });
}

export function normalizeBaseUrl(raw: string): string {
  const trimmed = raw.trim().replace(/\/+$/, '');
  if (!trimmed) return '';
  if (/^https?:\/\//i.test(trimmed)) return trimmed;
  return `https://${trimmed}`;
}

export function apiUrl(baseUrl: string, suffix: string): string {
  const base = normalizeBaseUrl(baseUrl);
  const path = suffix.startsWith('/') ? suffix : `/${suffix}`;
  return `${base}${API_PREFIX}${path}`;
}

export function resolveAudioUrl(baseUrl: string, audioUrl?: string): string | null {
  if (!audioUrl) return null;
  if (/^https?:\/\//i.test(audioUrl) || audioUrl.startsWith('blob:')) {
    return audioUrl;
  }
  const base = normalizeBaseUrl(baseUrl);
  const path = audioUrl.startsWith('/') ? audioUrl : `/${audioUrl}`;
  return `${base}${path}`;
}

export function resolveAttachmentUrl(baseUrl: string, attachmentUrl?: string): string | null {
  if (!attachmentUrl) return null;
  if (/^https?:\/\//i.test(attachmentUrl) || attachmentUrl.startsWith('blob:')) {
    return attachmentUrl;
  }
  const base = normalizeBaseUrl(baseUrl);
  const path = attachmentUrl.startsWith('/') ? attachmentUrl : `/${attachmentUrl}`;
  return `${base}${path}`;
}

function defaultAttachmentFilename(mime: string): string {
  const norm = mime.trim().toLowerCase();
  if (norm === 'image/png') return 'screenshot.png';
  if (norm === 'image/jpeg' || norm === 'image/jpg') return 'image.jpg';
  if (norm === 'image/webp') return 'image.webp';
  if (norm === 'image/gif') return 'image.gif';
  if (norm === 'image/svg+xml') return 'image.svg';
  if (norm === 'application/pdf') return 'document.pdf';
  if (norm === 'text/html') return 'page.html';
  if (norm === 'text/markdown') return 'document.md';
  if (norm === 'text/plain') return 'file.txt';
  if (norm === 'application/json') return 'data.json';
  if (norm === 'video/mp4') return 'video.mp4';
  if (norm === 'video/webm') return 'video.webm';
  if (norm === 'audio/mpeg') return 'audio.mp3';
  if (norm === 'audio/wav') return 'audio.wav';
  if (norm === 'application/zip' || norm === 'application/x-zip-compressed') return 'archive.zip';
  if (norm === 'application/vnd.android.package-archive') return 'app.apk';
  if (norm.startsWith('image/')) return 'image.png';
  return 'attachment.bin';
}

export async function uploadAttachment(
  baseUrl: string,
  file: Blob,
  filename?: string,
): Promise<AttachmentRef> {
  const form = new FormData();
  const trimmedName = filename?.trim();
  const resolvedName = trimmedName || defaultAttachmentFilename(file.type);
  form.append('file', file, resolvedName);
  const uploaded = await requestJson<AttachmentRef>(apiUrl(baseUrl, '/attachments'), {
    method: 'POST',
    body: form,
  });
  if (!uploaded.filename && trimmedName) {
    return { ...uploaded, filename: trimmedName };
  }
  return uploaded;
}

async function parseError(res: Response): Promise<string> {
  try {
    const text = await res.text();
    if (!text) return `HTTP ${res.status}`;
    try {
      const json = JSON.parse(text) as { error?: string; message?: string };
      return json.error || json.message || text;
    } catch {
      return text;
    }
  } catch {
    return `HTTP ${res.status}`;
  }
}

export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
    this.name = 'ApiError';
  }
}

async function requestJson<T>(url: string, init?: RequestInit, timeoutMs?: number): Promise<T> {
  if (timeoutMs !== undefined && timeoutMs > 0) {
    const controller = new AbortController();
    const timer = globalThis.setTimeout(() => {
      controller.abort();
    }, timeoutMs);
    try {
      const res = await fetch(url, { ...init, signal: controller.signal });
      if (!res.ok) {
        throw new ApiError(await parseError(res), res.status);
      }
      if (res.status === 204) {
        return undefined as T;
      }
      return (await res.json()) as T;
    } finally {
      globalThis.clearTimeout(timer);
    }
  }
  const res = await fetch(url, init);
  if (!res.ok) {
    throw new ApiError(await parseError(res), res.status);
  }
  if (res.status === 204) {
    return undefined as T;
  }
  return (await res.json()) as T;
}

export async function fetchConfig(baseUrl: string): Promise<ServerConfigInfo> {
  return requestJson<ServerConfigInfo>(apiUrl(baseUrl, '/config'));
}

export async function fetchVoicesCatalog(baseUrl: string): Promise<VoicesCatalogResponse> {
  return requestJson<VoicesCatalogResponse>(apiUrl(baseUrl, '/voices'));
}

export async function previewVoicePreset(
  baseUrl: string,
  voiceId: string,
  text?: string,
  modelId?: string,
  speed?: number,
): Promise<VoicePreviewResponse> {
  const payload: VoicePreviewRequest = {
    voice_id: voiceId,
    ...(text !== undefined ? { text } : {}),
    ...(modelId ? { model_id: modelId } : {}),
    ...(speed !== undefined && Number.isFinite(speed) ? { speed } : {}),
  };
  return requestJson<VoicePreviewResponse>(apiUrl(baseUrl, '/voices/preview'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
}

export async function updateVoiceConfig(
  baseUrl: string,
  patch: UpdateVoiceConfigRequest,
): Promise<VoicesCatalogResponse> {
  return requestJson<VoicesCatalogResponse>(apiUrl(baseUrl, '/voices/config'), {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(patch),
  });
}

export async function fetchMessages(baseUrl: string): Promise<VoiceMessage[]> {
  const data = await requestJson<VoiceMessage[] | { messages: VoiceMessage[] }>(
    apiUrl(baseUrl, '/messages'),
  );
  return Array.isArray(data) ? data : data.messages ?? [];
}

export async function registerDevice(
  baseUrl: string,
  req: RegisterDeviceRequest,
): Promise<void> {
  const cleanedVersion = req.app_version?.trim();
  const payload: RegisterDeviceRequest = {
    device_id: req.device_id,
    label: req.label,
    platform: req.platform,
    ...(cleanedVersion ? { app_version: cleanedVersion } : {}),
    ...(req.version_code !== undefined && req.version_code !== null
      ? { version_code: req.version_code }
      : {}),
  };
  await requestJson<unknown>(apiUrl(baseUrl, '/devices/register'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
}

export async function claimActiveSpeaker(
  baseUrl: string,
  req: ActiveSpeakerRequest,
): Promise<void> {
  await requestJson<unknown>(apiUrl(baseUrl, '/devices/active-speaker'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(req),
  });
}

export async function setDeviceDnd(baseUrl: string, req: DndRequest): Promise<void> {
  await requestJson<unknown>(apiUrl(baseUrl, '/devices/dnd'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(req),
  });
}

export async function sendReply(
  baseUrl: string,
  messageId: string,
  req: ReplyRequest,
  attachmentIds?: string[],
): Promise<ReplyResponse> {
  const ids = attachmentIds?.length ? attachmentIds : req.attachment_ids;
  const payload: ReplyRequest = {
    text: req.text,
    via: req.via,
    ...(req.device_id ? { device_id: req.device_id } : {}),
    ...(ids && ids.length > 0 ? { attachment_ids: ids } : {}),
  };
  return requestJson<ReplyResponse>(
    apiUrl(baseUrl, `/messages/${encodeURIComponent(messageId)}/reply`),
    {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
    },
  );
}

export async function dismissMessage(baseUrl: string, messageId: string): Promise<void> {
  await requestJson<unknown>(
    apiUrl(baseUrl, `/messages/${encodeURIComponent(messageId)}/dismiss`),
    {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({}),
    },
  );
}

export async function markAllMessagesRead(baseUrl: string): Promise<MarkAllReadResponse> {
  return requestJson<MarkAllReadResponse>(apiUrl(baseUrl, '/messages/mark-all-read'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({}),
  });
}

export async function transcribeAudio(
  baseUrl: string,
  blob: Blob,
  filename: string,
  stripFillers = false,
  verifySpeaker = false,
  isPtt = false,
  signal?: AbortSignal,
): Promise<TranscribeResponse> {
  if (signal?.aborted) {
    throw createAbortError('Transcription cancelled.');
  }

  const params = new URLSearchParams();
  if (stripFillers) params.set('strip_fillers', 'true');
  if (verifySpeaker) params.set('verify_speaker', 'true');
  if (isPtt) params.set('is_ptt', 'true');
  const query = params.toString();
  const url = apiUrl(baseUrl, query ? `/transcribe?${query}` : '/transcribe');

  for (let attempt = 0; attempt < 2; attempt += 1) {
    if (signal?.aborted) {
      throw createAbortError('Transcription cancelled.');
    }

    const controller = new AbortController();
    let timedOut = false;
    const onCallerAbort = () => {
      controller.abort();
    };
    signal?.addEventListener('abort', onCallerAbort, { once: true });
    const timeoutId = window.setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, TRANSCRIBE_TIMEOUT_MS);

    try {
      const form = new FormData();
      form.append('audio', blob, filename);

      const res = await fetch(url, {
        method: 'POST',
        body: form,
        signal: controller.signal,
      });

      if (signal?.aborted) {
        throw createAbortError('Transcription cancelled.');
      }

      if (!res.ok) {
        if (RETRYABLE_TRANSCRIBE_STATUSES.has(res.status)) {
          throw new TranscribeAttemptError(
            `Transcription service unavailable (HTTP ${res.status}). Try again in a moment.`,
            true,
          );
        }
        throw new TranscribeAttemptError(await parseError(res), false);
      }

      return (await res.json()) as TranscribeResponse;
    } catch (err) {
      if (signal?.aborted) {
        throw createAbortError('Transcription cancelled.');
      }

      let attemptErr: TranscribeAttemptError;
      if (err instanceof TranscribeAttemptError) {
        attemptErr = err;
      } else if (timedOut) {
        attemptErr = new TranscribeAttemptError(
          'Transcription timed out after 25s. Check the STT server and try again.',
          true,
        );
      } else {
        attemptErr = new TranscribeAttemptError(
          'Network error reaching transcription service. Check your connection and try again.',
          true,
        );
      }

      if (attemptErr.retryable && attempt === 0) {
        await sleep(TRANSCRIBE_RETRY_DELAY_MS, signal);
        continue;
      }
      throw new Error(attemptErr.message);
    } finally {
      window.clearTimeout(timeoutId);
      signal?.removeEventListener('abort', onCallerAbort);
    }
  }

  throw new Error('Transcription failed.');
}

export async function fetchSpeakerStatus(baseUrl: string): Promise<SpeakerProfileStatus> {
  return requestJson<SpeakerProfileStatus>(apiUrl(baseUrl, '/speaker'));
}

export async function updateSpeakerSettings(
  baseUrl: string,
  patch: UpdateSpeakerSettingsRequest,
): Promise<SpeakerProfileStatus> {
  return requestJson<SpeakerProfileStatus>(apiUrl(baseUrl, '/speaker/settings'), {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(patch),
  });
}

export async function enrollSpeakerSample(
  baseUrl: string,
  blob: Blob,
  filename = 'sample.wav',
): Promise<SpeakerEnrollResponse> {
  const form = new FormData();
  form.append('audio', blob, filename);
  return requestJson<SpeakerEnrollResponse>(apiUrl(baseUrl, '/speaker/enroll'), {
    method: 'POST',
    body: form,
  });
}

export async function verifySpeakerSample(
  baseUrl: string,
  blob: Blob,
  filename = 'verify.wav',
): Promise<SpeakerVerifyResponse> {
  const form = new FormData();
  form.append('audio', blob, filename);
  return requestJson<SpeakerVerifyResponse>(apiUrl(baseUrl, '/speaker/verify'), {
    method: 'POST',
    body: form,
  });
}

export async function clearSpeakerProfile(baseUrl: string): Promise<SpeakerProfileStatus> {
  return requestJson<SpeakerProfileStatus>(apiUrl(baseUrl, '/speaker'), {
    method: 'DELETE',
  });
}

export async function fetchDictionary(baseUrl: string): Promise<DictionaryResponse> {
  return requestJson<DictionaryResponse>(apiUrl(baseUrl, '/dictionary'));
}

export async function updateDictionary(
  baseUrl: string,
  patch: UpdateDictionaryRequest,
): Promise<DictionaryResponse> {
  return requestJson<DictionaryResponse>(apiUrl(baseUrl, '/dictionary'), {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(patch),
  });
}

export async function fetchSessions(baseUrl: string): Promise<RoutableSession[]> {
  return requestJson<RoutableSession[]>(apiUrl(baseUrl, '/sessions'));
}

export async function matchDispatchTarget(
  baseUrl: string,
  transcript: string,
  opts?: {
    activeNotifyPeer?: string | null;
    activeNotifyAgeSecs?: number | null;
    signal?: AbortSignal;
  },
): Promise<DispatchMatchResponse> {
  if (opts?.signal?.aborted) {
    throw createAbortError('Dispatch match cancelled.');
  }
  const payload: DispatchMatchRequest = {
    transcript,
    ...(opts?.activeNotifyPeer ? { active_notify_peer: opts.activeNotifyPeer } : {}),
    ...(opts?.activeNotifyAgeSecs !== undefined && opts?.activeNotifyAgeSecs !== null
      ? { active_notify_age_secs: opts.activeNotifyAgeSecs }
      : {}),
  };
  return requestJson<DispatchMatchResponse>(apiUrl(baseUrl, '/dispatch/match'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
    ...(opts?.signal ? { signal: opts.signal } : {}),
  });
}

export async function sendDispatch(
  baseUrl: string,
  req: DispatchSendRequest,
  attachmentIds?: string[],
): Promise<DispatchSendResponse> {
  const ids = attachmentIds?.length ? attachmentIds : req.attachment_ids;
  const payload: DispatchSendRequest = {
    peer: req.peer,
    source: req.source,
    text: req.text,
    ...(req.device_id ? { device_id: req.device_id } : {}),
    ...(ids && ids.length > 0 ? { attachment_ids: ids } : {}),
  };
  return requestJson<DispatchSendResponse>(apiUrl(baseUrl, '/dispatch/send'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
}

export async function fetchDispatchConfig(baseUrl: string): Promise<DispatchConfigResponse> {
  return requestJson<DispatchConfigResponse>(apiUrl(baseUrl, '/dispatch/config'));
}

export async function updateDispatchConfig(
  baseUrl: string,
  req: UpdateDispatchConfigRequest,
): Promise<DispatchConfigResponse> {
  return requestJson<DispatchConfigResponse>(apiUrl(baseUrl, '/dispatch/config'), {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(req),
  });
}

export async function subscribeWebPush(
  baseUrl: string,
  req: PushSubscriptionRequest,
): Promise<void> {
  await requestJson<unknown>(apiUrl(baseUrl, '/push/subscribe'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(req),
  });
}

export async function openUrlOnDevice(
  baseUrl: string,
  payload: OpenUrlRequest,
): Promise<OpenUrlResponse> {
  const cleanedLabel = payload.label?.trim();
  const body: OpenUrlRequest = {
    url: payload.url,
    device: payload.device,
    ...(cleanedLabel ? { label: cleanedLabel } : {}),
  };
  return requestJson<OpenUrlResponse>(apiUrl(baseUrl, '/open'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
}

export async function sendBrowserAction(
  baseUrl: string,
  payload: BrowserActionRequest,
  opts?: { timeoutMs?: number },
): Promise<BrowserActionResponse> {
  return requestJson<BrowserActionResponse>(
    apiUrl(baseUrl, '/browser/action'),
    {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
    },
    opts?.timeoutMs,
  );
}

export async function postWindowActionResult(
  baseUrl: string,
  result: WindowActionResult,
): Promise<void> {
  const payload: WindowActionResult = {
    id: result.id,
    ok: result.ok,
    message: result.message,
    ...(result.windows !== undefined ? { windows: result.windows } : {}),
    ...(result.monitors !== undefined ? { monitors: result.monitors } : {}),
    ...(result.attachment_id !== undefined && result.attachment_id !== null
      ? { attachment_id: result.attachment_id }
      : {}),
  };
  await requestJson<unknown>(apiUrl(baseUrl, '/desktop/window/result'), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
}

export function urlBase64ToUint8Array(base64String: string): Uint8Array<ArrayBuffer> {
  const padding = '='.repeat((4 - (base64String.length % 4)) % 4);
  const base64 = (base64String + padding).replace(/-/g, '+').replace(/_/g, '/');
  const rawData = window.atob(base64);
  const buffer = new ArrayBuffer(rawData.length);
  const output = new Uint8Array(buffer);
  for (let i = 0; i < rawData.length; i += 1) {
    output[i] = rawData.charCodeAt(i);
  }
  return output;
}

export function arrayBufferToBase64Url(buf: ArrayBuffer | null): string {
  if (!buf) return '';
  const bytes = new Uint8Array(buf);
  let binary = '';
  for (let i = 0; i < bytes.byteLength; i += 1) {
    binary += String.fromCharCode(bytes[i]);
  }
  return window.btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}
