import assert from 'node:assert/strict';
import { after, before, describe, it } from 'node:test';
import { createServer } from 'vite';

let viteServer;
let formatSttEngineName;

describe('formatSttEngineName', () => {
  before(async () => {
    viteServer = await createServer({
      root: new URL('..', import.meta.url).pathname,
      server: { middlewareMode: true },
      appType: 'custom',
      logLevel: 'silent',
    });

    const mod = await viteServer.ssrLoadModule('/src/lib/sttEngine.ts');
    formatSttEngineName = mod.formatSttEngineName;
  });

  after(async () => {
    if (viteServer) {
      await viteServer.close();
    }
  });

  it('returns neutral fallback when stt_engine is missing or blank', () => {
    assert.equal(formatSttEngineName(undefined), 'STT Engine');
    assert.equal(formatSttEngineName(null), 'STT Engine');
    assert.equal(formatSttEngineName('   '), 'STT Engine');
  });

  it('formats Whisper variants cleanly', () => {
    assert.equal(formatSttEngineName('whisper-large-v3-turbo'), 'Whisper v3 Turbo');
    assert.equal(formatSttEngineName('openai_compat:whisper-large-v3-turbo'), 'Whisper v3 Turbo');
    assert.equal(formatSttEngineName('openai/whisper-large-v3-turbo'), 'Whisper v3 Turbo');
    assert.equal(formatSttEngineName('openai_compat (whisper-large-v3-turbo)'), 'Whisper v3 Turbo');
    assert.equal(formatSttEngineName('Systran/faster-whisper-large-v3'), 'Whisper v3');
    assert.equal(formatSttEngineName('whisper-1'), 'Whisper 1');
    assert.equal(formatSttEngineName('whisper-medium'), 'Whisper Medium');
    assert.equal(formatSttEngineName('distil-whisper-large-v3'), 'Distil Whisper v3');
    assert.equal(formatSttEngineName('whisper'), 'Whisper v3 Turbo');
  });

  it('formats Parakeet variants cleanly', () => {
    assert.equal(formatSttEngineName('parakeet-tdt-0.6b-v3-onnx'), 'Parakeet v3');
    assert.equal(formatSttEngineName('nvidia/parakeet-tdt-0.6b-v3'), 'Parakeet v3');
    assert.equal(formatSttEngineName('parakeet-tdt-0.6b-v2'), 'Parakeet v2');
    assert.equal(formatSttEngineName('parakeet'), 'Parakeet v3');
  });

  it('formats other OpenAI-compatible STT models cleanly', () => {
    assert.equal(formatSttEngineName('openai_compat:gpt-4o-transcribe'), 'GPT 4o Transcribe');
    assert.equal(formatSttEngineName('deepgram/nova-3'), 'Nova 3');
    assert.equal(formatSttEngineName('nvidia/canary-1b-v2'), 'Canary 1B v2');
    assert.equal(formatSttEngineName('moonshine-base-onnx'), 'Moonshine Base');
    assert.equal(formatSttEngineName('FunAudioLLM/SenseVoiceSmall'), 'SenseVoiceSmall');
    assert.equal(formatSttEngineName('openai_compat'), 'OpenAI Compat');
  });
});
