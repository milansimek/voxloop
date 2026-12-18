<script lang="ts">
  import { onDestroy } from 'svelte';
  import { ApiError, previewVoicePreset, resolveAudioUrl } from '../lib/api';
  import { findVoicePreset, formatVoiceSpeed, type VoxLoopStore } from '../lib/store.svelte';
  import type { PausePreset, TtsModelInfo, VoicePreset } from '../lib/types';

  let {
    store,
    onOpenServerTab,
  }: {
    store: VoxLoopStore;
    onOpenServerTab?: () => void;
  } = $props();

  type GenderFilter = 'all' | 'male' | 'female';
  type ProviderFilter = 'all' | 'qwen' | 'google';
  type PreviewPhraseKind = 'standard' | 'long' | 'last';

  const LONG_PREVIEW_PHRASE =
    'Finished deploying the queue sort fix and parallel intro playback across desktop and Android. Should I run the release build now or hold until you compare the voice models?';

  const PAUSE_PRESET_OPTIONS: ReadonlyArray<{
    value: PausePreset;
    label: string;
    subtitle: string;
  }> = [
    { value: 'off', label: 'Off', subtitle: 'Single-pass speech (no added pauses)' },
    { value: 'brisk', label: 'Brisk', subtitle: '220 ms after periods · 140 ms after colons' },
    {
      value: 'balanced',
      label: 'Balanced',
      subtitle: '320 ms after periods · 200 ms after colons',
    },
    { value: 'studio', label: 'Studio', subtitle: '420 ms after periods · 260 ms after colons' },
  ];

  const ACCENT_ORDER: ReadonlyArray<{ code: string; label: string }> = [
    { code: 'UK', label: 'British' },
    { code: 'SCT', label: 'Scottish' },
    { code: 'IE', label: 'Irish' },
    { code: 'WLS', label: 'Welsh' },
    { code: 'AU', label: 'Australian' },
    { code: 'NZ', label: 'New Zealand' },
    { code: 'ZA', label: 'South African' },
    { code: 'CA', label: 'Canadian' },
    { code: 'US', label: 'American' },
    { code: 'NL', label: 'Dutch' },
    { code: 'INTL', label: 'Other' },
  ];
  const ACCENT_LABELS = new Map(ACCENT_ORDER.map((entry) => [entry.code, entry.label]));
  const ACCENT_RANK = new Map(ACCENT_ORDER.map((entry, idx) => [entry.code, idx]));

  function isGoogleChirpVoice(voice: Pick<VoicePreset, 'id'>): boolean {
    return voice.id.toLowerCase().includes('-chirp3-hd-');
  }

  function normalizeAccentCode(raw: string | undefined): string {
    return raw?.trim().toUpperCase() ?? '';
  }

  function shortModelTag(model: TtsModelInfo): string {
    const match = `${model.label} ${model.id}`.match(/(\d+(?:\.\d+)?[bB])/);
    if (match) return match[1].toUpperCase();
    const label = model.label.trim();
    if (label) {
      const compact = label.split(/\s+/)[0] ?? label;
      return compact.length <= 10 ? compact : compact.slice(0, 10);
    }
    return model.id.slice(0, 10);
  }

  let genderFilter = $state<GenderFilter>('all');
  let providerFilter = $state<ProviderFilter>('all');
  let accentFilter = $state<string>('all');
  let previewPhrase = $state<PreviewPhraseKind>('standard');
  let playingKey = $state<string | null>(null);
  let loadingKey = $state<string | null>(null);
  let previewError = $state<string | null>(null);
  let previewNotice = $state<string | null>(null);

  const previewCache = new Map<string, string>();
  let playingCacheKey: string | null = null;
  let previewAudio: HTMLAudioElement | null = null;
  let previewSeq = 0;
  let destroyed = false;
  let loadedForBaseUrl: string | null = null;

  const hasMultipleModels = $derived(store.voiceModels.length > 1);
  const activePauseSubtitle = $derived(
    PAUSE_PRESET_OPTIONS.find((opt) => opt.value === store.activePausePreset)?.subtitle ??
      PAUSE_PRESET_OPTIONS[3].subtitle,
  );

  function previewTargetKey(preset: Pick<VoicePreset, 'id'>, modelId?: string): string {
    if (isGoogleChirpVoice(preset)) {
      return `google_chirp::${preset.id}`;
    }
    return `${modelId ?? store.activeVoiceModel ?? 'default'}::${preset.id}`;
  }

  const lastMessagePreviewText = $derived.by(() => {
    const raw = store.messages[0]?.spoken_text?.replace(/\s+/g, ' ').trim() ?? '';
    if (!raw) return '';
    return raw.length > 260 ? raw.slice(0, 260).trimEnd() : raw;
  });

  const hasLastMessagePreview = $derived(
    store.messages.length > 0 && lastMessagePreviewText.length > 0,
  );

  const activePreviewText = $derived.by((): string | undefined => {
    if (previewPhrase === 'long') return LONG_PREVIEW_PHRASE;
    if (previewPhrase === 'last' && hasLastMessagePreview) return lastMessagePreviewText;
    return undefined;
  });

  const activePreviewKey = $derived.by((): string => {
    if (previewPhrase === 'long') return 'long';
    if (previewPhrase === 'last' && hasLastMessagePreview) {
      return `last:${store.messages[0]?.id ?? ''}:${lastMessagePreviewText}`;
    }
    return 'standard';
  });

  const matchedMainPreset = $derived(
    findVoicePreset(store.voicePresets, store.activeDefaultVoice),
  );
  const introMuted = $derived(store.isIntroMuted);
  const displayedIntroVoiceId = $derived(store.rememberedIntroVoice);
  const matchedIntroPreset = $derived(
    findVoicePreset(store.voicePresets, displayedIntroVoiceId),
  );

  const activeMainLabel = $derived(
    matchedMainPreset?.label ?? store.activeDefaultVoice ?? 'Per-agent',
  );
  const displayedIntroLabel = $derived(
    matchedIntroPreset?.label ?? displayedIntroVoiceId,
  );

  const googleVoiceCount = $derived(
    store.voicePresets.reduce((count, preset) => count + (isGoogleChirpVoice(preset) ? 1 : 0), 0),
  );
  const qwenVoiceCount = $derived(store.voicePresets.length - googleVoiceCount);
  const hasBothProviders = $derived(qwenVoiceCount > 0 && googleVoiceCount > 0);

  const providerVoices = $derived.by(() => {
    if (!hasBothProviders || providerFilter === 'all') {
      return store.voicePresets;
    }
    return store.voicePresets.filter((preset) =>
      providerFilter === 'google' ? isGoogleChirpVoice(preset) : !isGoogleChirpVoice(preset),
    );
  });

  const accentOptions = $derived.by(() => {
    const seen = new Map<string, { label: string; count: number }>();
    for (const preset of providerVoices) {
      const raw = preset.accent?.trim();
      if (!raw) continue;
      const code = raw.toUpperCase();
      const existing = seen.get(code);
      if (existing) {
        existing.count += 1;
      } else {
        seen.set(code, { label: ACCENT_LABELS.get(code) ?? raw, count: 1 });
      }
    }
    const sorted = Array.from(seen.entries())
      .sort(([codeA, infoA], [codeB, infoB]) => {
        const rankA = ACCENT_RANK.get(codeA);
        const rankB = ACCENT_RANK.get(codeB);
        if (rankA !== undefined && rankB !== undefined) return rankA - rankB;
        if (rankA !== undefined) return -1;
        if (rankB !== undefined) return 1;
        return infoA.label.localeCompare(infoB.label);
      })
      .map(([code, info]) => ({ code, label: info.label, count: info.count }));

    return [{ code: 'all', label: 'All', count: providerVoices.length }, ...sorted];
  });

  const filteredVoices = $derived.by(() => {
    return providerVoices.filter((preset) => {
      if (genderFilter !== 'all' && preset.gender.trim().toLowerCase() !== genderFilter) {
        return false;
      }
      if (accentFilter !== 'all' && normalizeAccentCode(preset.accent) !== accentFilter) {
        return false;
      }
      return true;
    });
  });

  function selectProvider(next: ProviderFilter): void {
    if (providerFilter === next) return;
    providerFilter = next;
    if (accentFilter !== 'all') {
      const hasAccentInProvider = store.voicePresets.some((preset) => {
        const matchesProvider =
          next === 'all' ||
          (next === 'google' ? isGoogleChirpVoice(preset) : !isGoogleChirpVoice(preset));
        return matchesProvider && normalizeAccentCode(preset.accent) === accentFilter;
      });
      if (!hasAccentInProvider) {
        accentFilter = 'all';
      }
    }
  }

  function applyRate(el: HTMLAudioElement, rate: number): void {
    el.defaultPlaybackRate = rate;
    el.playbackRate = rate;
    el.preservesPitch = true;
    const webkitEl = el as HTMLAudioElement & { webkitPreservesPitch?: boolean };
    if ('webkitPreservesPitch' in webkitEl) {
      webkitEl.webkitPreservesPitch = true;
    }
  }

  function handleEnded(): void {
    playingKey = null;
    playingCacheKey = null;
  }

  function handleAudioError(): void {
    if (!previewAudio || !previewAudio.getAttribute('src')) return;
    if (playingCacheKey) {
      previewCache.delete(playingCacheKey);
    }
    playingKey = null;
    playingCacheKey = null;
    previewError = 'Voice preview clip could not be played.';
  }

  function ensureAudio(): HTMLAudioElement {
    if (!previewAudio) {
      const el = new Audio();
      el.preload = 'auto';
      el.volume = store.settings.volume;
      applyRate(el, store.settings.playbackRate);
      el.addEventListener('ended', handleEnded);
      el.addEventListener('error', handleAudioError);
      previewAudio = el;
    }
    return previewAudio;
  }

  function stopPreview(): void {
    previewSeq += 1;
    loadingKey = null;
    playingKey = null;
    playingCacheKey = null;
    if (previewAudio) {
      previewAudio.pause();
      previewAudio.removeAttribute('src');
      previewAudio.load();
    }
  }

  function selectVoiceModel(modelId: string): void {
    if (store.voiceModelSwitching || modelId === store.activeVoiceModel) return;
    stopPreview();
    previewError = null;
    previewNotice = null;
    void store.setActiveVoiceModel(modelId);
  }

  function selectPausePreset(preset: PausePreset): void {
    if (store.voicesSaving || store.voiceModelSwitching || preset === store.activePausePreset) {
      return;
    }
    stopPreview();
    previewError = null;
    previewNotice = null;
    void store.setPausePreset(preset);
  }

  function selectPreviewPhrase(kind: PreviewPhraseKind): void {
    if (previewPhrase === kind) return;
    previewPhrase = kind;
    previewError = null;
    previewNotice = null;
    stopPreview();
  }

  async function togglePreview(preset: VoicePreset, model?: TtsModelInfo): Promise<void> {
    const isChirp = isGoogleChirpVoice(preset);
    if (!isChirp && store.voiceModelSwitching) return;
    const targetModelId = isChirp ? undefined : model?.id;
    const key = previewTargetKey(preset, targetModelId);
    if (playingKey === key) {
      stopPreview();
      return;
    }

    stopPreview();
    previewError = null;
    previewNotice = null;
    const seq = ++previewSeq;
    const speed = store.getVoiceSpeed(preset.id);
    const previewText = activePreviewText;
    const previewKey = activePreviewKey;
    const cacheKey = isChirp
      ? `google_chirp::${preset.id}::${speed}::${previewKey}`
      : `${targetModelId ?? store.activeVoiceModel ?? 'default'}::${preset.id}::${speed}::${store.activePausePreset}::${previewKey}`;

    let audioUrl = previewCache.get(cacheKey);
    if (!audioUrl) {
      loadingKey = key;
      try {
        const res = await previewVoicePreset(
          store.baseUrl,
          preset.id,
          previewText,
          targetModelId,
        );
        if (destroyed || seq !== previewSeq) return;
        const resolved = resolveAudioUrl(store.baseUrl, res.audio_url);
        if (!resolved) {
          throw new Error('Server returned an empty preview audio URL.');
        }
        previewCache.set(cacheKey, resolved);
        audioUrl = resolved;
      } catch (err) {
        if (destroyed || seq !== previewSeq) return;
        loadingKey = null;
        if (err instanceof ApiError && err.status === 409) {
          const tag = model ? shortModelTag(model) : 'that model';
          const scope = store.voiceModels.length === 2 ? 'both' : 'all models';
          if (previewPhrase !== 'standard') {
            previewNotice = `Switch to ${tag} above to preview custom phrases — Standard demo is pre-cached for ${scope}.`;
          } else if (Math.abs(speed - 1) >= 0.005) {
            previewNotice = `Switch to ${tag} above to preview at ${formatVoiceSpeed(speed)} — Standard 1.0× demo is pre-cached for ${scope}.`;
          } else {
            previewNotice = `Switch to ${tag} above to preview this voice — Standard demo is pre-cached for ${scope}.`;
          }
          return;
        }
        previewError =
          err instanceof Error ? err.message : 'Could not synthesize voice preview.';
        return;
      }
      loadingKey = null;
    }

    if (destroyed || seq !== previewSeq) return;
    const el = ensureAudio();
    el.src = audioUrl;
    el.currentTime = 0;
    el.volume = store.settings.volume;
    applyRate(el, store.settings.playbackRate);
    playingKey = key;
    playingCacheKey = cacheKey;

    try {
      await el.play();
    } catch (err) {
      if (destroyed || seq !== previewSeq) return;
      const name = err instanceof DOMException ? err.name : '';
      if (name !== 'AbortError') {
        playingKey = null;
        playingCacheKey = null;
        previewError = 'Voice preview playback failed.';
      }
    }
  }

  function formatPresetTag(preset: VoicePreset): string {
    return [preset.accent?.trim(), preset.gender?.trim()].filter(Boolean).join(' · ');
  }

  function handleCycleVoiceSpeed(preset: VoicePreset): void {
    const suffix = `::${preset.id}`;
    if (playingKey?.endsWith(suffix) || loadingKey?.endsWith(suffix)) {
      stopPreview();
    }
    void store.cycleVoiceSpeed(preset.id);
  }

  $effect(() => {
    if (previewPhrase === 'last' && !hasLastMessagePreview) {
      previewPhrase = 'standard';
    }
  });

  $effect(() => {
    if (!hasBothProviders && providerFilter !== 'all') {
      providerFilter = 'all';
    }
  });

  $effect(() => {
    if (accentFilter !== 'all' && !accentOptions.some((opt) => opt.code === accentFilter)) {
      accentFilter = 'all';
    }
  });

  $effect(() => {
    const rate = store.settings.playbackRate;
    if (previewAudio) {
      applyRate(previewAudio, rate);
    }
  });

  $effect(() => {
    const vol = store.settings.volume;
    if (previewAudio) {
      previewAudio.volume = vol;
    }
  });

  $effect(() => {
    const currentBase = store.baseUrl;
    if (store.desktopRuntime && !currentBase) {
      loadedForBaseUrl = null;
      previewCache.clear();
      stopPreview();
      return;
    }
    if (loadedForBaseUrl !== currentBase) {
      const baseChanged = loadedForBaseUrl !== null;
      loadedForBaseUrl = currentBase;
      if (baseChanged) {
        previewCache.clear();
        stopPreview();
      }
      void store.loadVoicesCatalog();
    }
  });

  onDestroy(() => {
    destroyed = true;
    previewSeq += 1;
    if (previewAudio) {
      previewAudio.removeEventListener('ended', handleEnded);
      previewAudio.removeEventListener('error', handleAudioError);
      previewAudio.pause();
      previewAudio.removeAttribute('src');
      previewAudio = null;
    }
  });
</script>

<div class="vi-setting-card vi-setting-card-wide">
  <div class="vi-speaker-head">
    <div class="vi-setting-label">
      <strong>Voice presets</strong>
      <span>
        {#if hasMultipleModels}
          Compare models instantly on each row, or switch the live server model for incoming messages.
        {:else}
          Preview voices and choose your main speaker and optional intro announcer.
        {/if}
      </span>
    </div>
    {#if store.voicePresets.length > 0}
      <div class="vi-speaker-pills">
        <span class="vi-status-pill notify">{store.voicePresets.length} voices</span>
      </div>
    {/if}
  </div>

  {#if hasMultipleModels}
    <div class="vi-model-section" aria-label="Live speech model selection">
      <div class="vi-model-head">
        <span class="vi-model-label">Live speech model</span>
        {#if store.voiceModelSwitching}
          <span class="vi-model-switching-pill" role="status">
            <span class="vi-model-switching-dot" aria-hidden="true"></span>
            Switching model (~15s)…
          </span>
        {:else}
          <span class="vi-model-hint">Used for incoming messages (~15s switch)</span>
        {/if}
      </div>

      <div class="vi-model-grid" role="group" aria-label="Available speech models">
        {#each store.voiceModels as model (model.id)}
          {@const isActive = store.activeVoiceModel === model.id}
          <button
            type="button"
            class="vi-model-btn"
            aria-pressed={isActive}
            disabled={store.voiceModelSwitching}
            onclick={() => selectVoiceModel(model.id)}
          >
            <span class="vi-model-btn-top">
              <strong class="vi-model-btn-label">{model.label}</strong>
              {#if isActive}
                <span class="vi-model-active-pill">Active</span>
              {/if}
            </span>
            {#if model.description}
              <span class="vi-model-btn-desc">{model.description}</span>
            {/if}
          </button>
        {/each}
      </div>
    </div>
  {/if}

  {#if store.showPausePresetControl}
    <div class="vi-pause-section" aria-label="Sentence pauses">
      <div class="vi-pause-head">
        <span class="vi-pause-label">Sentence pauses</span>
        <span class="vi-pause-hint">{activePauseSubtitle}</span>
      </div>
      <div class="vi-seg vi-pause-seg" role="group" aria-label="Sentence pause preset">
        {#each PAUSE_PRESET_OPTIONS as opt (opt.value)}
          <button
            type="button"
            aria-pressed={store.activePausePreset === opt.value}
            disabled={store.voicesSaving || store.voiceModelSwitching}
            title={opt.subtitle}
            onclick={() => selectPausePreset(opt.value)}
          >
            {opt.label}
          </button>
        {/each}
      </div>
    </div>
  {/if}

  <div class="vi-voice-summary" aria-label="Active voice selection">
    <div class="vi-voice-summary-item">
      <div class="vi-voice-summary-copy">
        <span class="vi-voice-summary-k">Main</span>
        <span
          class="vi-voice-summary-v"
          data-active={Boolean(store.activeDefaultVoice)}
          title={activeMainLabel}
        >
          {activeMainLabel}
        </span>
      </div>
      {#if store.activeDefaultVoice}
        <button
          type="button"
          class="vi-voice-clear-btn"
          disabled={store.voicesSaving}
          title="Reset main voice to per-agent default"
          onclick={() => void store.setVoiceConfig({ default_voice: 'auto' })}
        >
          Per-agent
        </button>
      {/if}
    </div>

    <div class="vi-voice-summary-item" data-muted={introMuted}>
      <div class="vi-voice-summary-copy">
        <span class="vi-voice-summary-k">Intro</span>
        <span
          class="vi-voice-summary-v"
          data-active={!introMuted}
          data-muted={introMuted}
          title={introMuted ? `${displayedIntroLabel} (muted)` : displayedIntroLabel}
        >
          {displayedIntroLabel}
        </span>
        {#if introMuted}
          <span class="vi-voice-muted-badge">Muted</span>
        {/if}
      </div>
      <button
        type="button"
        class="vi-voice-intro-toggle"
        data-muted={introMuted}
        aria-pressed={!introMuted}
        disabled={store.voicesSaving}
        aria-label={introMuted
          ? `Unmute spoken intro (${displayedIntroLabel})`
          : `Mute spoken intro (keeps ${displayedIntroLabel})`}
        title={introMuted
          ? `Re-enable spoken intro with ${displayedIntroLabel}`
          : `Mute spoken intro (remembers ${displayedIntroLabel})`}
        onclick={() => void store.toggleIntroMuted()}
      >
        {#if introMuted}
          <svg
            width="12"
            height="12"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2.1"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
            <line x1="23" y1="9" x2="17" y2="15" />
            <line x1="17" y1="9" x2="23" y2="15" />
          </svg>
          <span>Muted</span>
        {:else}
          <svg
            width="12"
            height="12"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2.1"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
            <path d="M15.54 8.46a5 5 0 0 1 0 7.07" />
            <path d="M19.07 4.93a10 10 0 0 1 0 14.14" />
          </svg>
          <span>Intro on</span>
        {/if}
      </button>
    </div>
  </div>

  <div class="vi-seg" role="group" aria-label="Filter voice presets by gender">
    <button
      type="button"
      aria-pressed={genderFilter === 'all'}
      onclick={() => (genderFilter = 'all')}
    >
      All ({providerVoices.length})
    </button>
    <button
      type="button"
      aria-pressed={genderFilter === 'male'}
      onclick={() => (genderFilter = 'male')}
    >
      Male
    </button>
    <button
      type="button"
      aria-pressed={genderFilter === 'female'}
      onclick={() => (genderFilter = 'female')}
    >
      Female
    </button>
  </div>

  {#if hasBothProviders}
    <div class="vi-accent-filters" role="group" aria-label="Filter voice presets by provider">
      <button
        type="button"
        class="vi-accent-pill"
        aria-pressed={providerFilter === 'all'}
        onclick={() => selectProvider('all')}
      >
        All <span class="vi-pill-count">({store.voicePresets.length})</span>
      </button>
      <button
        type="button"
        class="vi-accent-pill"
        aria-pressed={providerFilter === 'qwen'}
        title="Local Qwen voices"
        onclick={() => selectProvider('qwen')}
      >
        Qwen <span class="vi-pill-count">({qwenVoiceCount})</span>
      </button>
      <button
        type="button"
        class="vi-accent-pill"
        aria-pressed={providerFilter === 'google'}
        title="Google Cloud Chirp 3: HD voices"
        onclick={() => selectProvider('google')}
      >
        Google <span class="vi-pill-count">({googleVoiceCount})</span>
      </button>
    </div>
  {/if}

  {#if accentOptions.length > 1}
    <div class="vi-accent-filters" role="group" aria-label="Filter voice presets by accent">
      {#each accentOptions as opt (opt.code)}
        <button
          type="button"
          class="vi-accent-pill"
          aria-pressed={accentFilter === opt.code}
          onclick={() => (accentFilter = opt.code)}
        >
          {opt.label} <span class="vi-pill-count">({opt.count})</span>
        </button>
      {/each}
    </div>
  {/if}

  {#if store.voicePresets.length > 0}
    <div class="vi-phrase-row" role="group" aria-label="Preview phrase">
      <span class="vi-phrase-label">Preview phrase</span>
      <div class="vi-phrase-pills">
        <button
          type="button"
          class="vi-phrase-pill"
          aria-pressed={previewPhrase === 'standard'}
          onclick={() => selectPreviewPhrase('standard')}
        >
          Standard
        </button>
        <button
          type="button"
          class="vi-phrase-pill"
          aria-pressed={previewPhrase === 'long'}
          title={LONG_PREVIEW_PHRASE}
          onclick={() => selectPreviewPhrase('long')}
        >
          Long update
        </button>
        {#if hasLastMessagePreview}
          <button
            type="button"
            class="vi-phrase-pill"
            aria-pressed={previewPhrase === 'last'}
            title={lastMessagePreviewText}
            onclick={() => selectPreviewPhrase('last')}
          >
            Last message
          </button>
        {/if}
      </div>
    </div>
  {/if}

  {#if previewNotice}
    <div class="vi-inline-notice" role="status">{previewNotice}</div>
  {:else if previewError}
    <div class="vi-inline-error" role="status">{previewError}</div>
  {/if}

  {#if store.voicesLoading && store.voicePresets.length === 0}
    <span class="vi-sub-row">Loading voice presets…</span>
  {:else if store.voicesError && store.voicePresets.length === 0}
    <div class="vi-voice-error-row">
      <div class="vi-inline-error" role="alert">{store.voicesError}</div>
      <button
        type="button"
        class="vi-mini-btn"
        disabled={store.voicesLoading}
        onclick={() => void store.loadVoicesCatalog()}
      >
        Retry
      </button>
    </div>
  {:else if store.desktopRuntime && !store.baseUrl}
    <div class="vi-voice-empty-row">
      <span class="vi-sub-row">Configure your Server URL in Server & Devices to browse voice presets.</span>
      {#if onOpenServerTab}
        <button type="button" class="vi-mini-btn" onclick={onOpenServerTab}>
          Open Server & Devices
        </button>
      {/if}
    </div>
  {:else if filteredVoices.length === 0}
    <div class="vi-voice-empty-row">
      <span class="vi-sub-row">
        {store.voicePresets.length === 0
          ? 'No voice presets returned by server.'
          : 'No voice presets match this filter.'}
      </span>
      {#if store.voicePresets.length === 0}
        <button
          type="button"
          class="vi-mini-btn"
          disabled={store.voicesLoading}
          onclick={() => void store.loadVoicesCatalog()}
        >
          Retry
        </button>
      {/if}
    </div>
  {:else}
    {#if store.voicesError}
      <div class="vi-voice-error-row">
        <div class="vi-inline-error" role="alert">{store.voicesError}</div>
        <button
          type="button"
          class="vi-mini-btn"
          disabled={store.voicesLoading}
          onclick={() => void store.loadVoicesCatalog()}
        >
          Retry
        </button>
      </div>
    {/if}

    <div class="vi-voice-list" role="list" aria-label="Available voice presets">
      {#each filteredVoices as preset (preset.id)}
        {@const isChirp = isGoogleChirpVoice(preset)}
        {@const showModelAbButtons = hasMultipleModels && !isChirp}
        {@const showLeftPlayBtn = !hasMultipleModels && !isChirp}
        {@const isMain = matchedMainPreset?.id === preset.id}
        {@const isIntro = matchedIntroPreset?.id === preset.id}
        {@const singleKey = previewTargetKey(preset)}
        {@const isPlaying = playingKey === singleKey}
        {@const isLoading = loadingKey === singleKey}
        {@const tag = formatPresetTag(preset)}
        {@const speed = store.getVoiceSpeed(preset.id)}
        {@const isCustomSpeed = Math.abs(speed - 1) >= 0.005}
        {@const speedLabel = formatVoiceSpeed(speed)}

        <div
          class="vi-voice-row"
          role="listitem"
          data-active={isMain || (isIntro && !introMuted)}
          data-multi-model={showModelAbButtons}
        >
          {#if showLeftPlayBtn}
            <button
              type="button"
              class="vi-voice-play-btn"
              data-playing={isPlaying}
              data-loading={isLoading}
              disabled={isLoading || store.voiceModelSwitching}
              aria-label={isLoading
                ? `Synthesizing preview for ${preset.label}`
                : isPlaying
                  ? `Stop preview for ${preset.label}`
                  : `Play preview for ${preset.label}`}
              title={store.voiceModelSwitching
                ? 'Switching speech model…'
                : isLoading
                  ? 'Synthesizing preview…'
                  : isPlaying
                    ? 'Stop preview'
                    : 'Play preview'}
              onclick={() => void togglePreview(preset)}
            >
              {#if isLoading}
                <span class="vi-voice-loading-dots" aria-hidden="true">•••</span>
              {:else if isPlaying}
                <svg width="11" height="11" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                  <rect x="6" y="6" width="12" height="12" rx="2" />
                </svg>
              {:else}
                <svg width="12" height="12" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                  <path d="M8 5.14v13.72a1 1 0 0 0 1.53.85l10.9-6.86a1 1 0 0 0 0-1.7L9.53 4.29A1 1 0 0 0 8 5.14z" />
                </svg>
              {/if}
            </button>
          {/if}

          <div class="vi-voice-info">
            <div class="vi-voice-head">
              <strong class="vi-voice-name" title={preset.label}>{preset.label}</strong>
              {#if tag}
                <span class="vi-voice-tag">{tag}</span>
              {/if}
            </div>

            {#if preset.description}
              <span class="vi-voice-desc" title={preset.description}>{preset.description}</span>
            {/if}

            <div class="vi-voice-controls">
              {#if showModelAbButtons}
                <div
                  class="vi-voice-ab-group"
                  role="group"
                  aria-label={`Instant model preview for ${preset.label}`}
                >
                  {#each store.voiceModels as model (model.id)}
                    {@const modelKey = previewTargetKey(preset, model.id)}
                    {@const isModelPlaying = playingKey === modelKey}
                    {@const isModelLoading = loadingKey === modelKey}
                    {@const modelTag = shortModelTag(model)}
                    {@const isLiveModel = store.activeVoiceModel === model.id}
                    <button
                      type="button"
                      class="vi-voice-ab-btn"
                      data-playing={isModelPlaying}
                      data-loading={isModelLoading}
                      data-live={isLiveModel}
                      disabled={isModelLoading || store.voiceModelSwitching}
                      aria-pressed={isModelPlaying}
                      aria-label={isModelLoading
                        ? `Loading ${modelTag} preview for ${preset.label}`
                        : isModelPlaying
                          ? `Stop ${modelTag} preview for ${preset.label}`
                          : `Play ${modelTag} preview for ${preset.label}`}
                      title={store.voiceModelSwitching
                        ? 'Switching speech model…'
                        : isModelLoading
                          ? `Loading ${model.label} preview…`
                          : isModelPlaying
                            ? `Stop ${model.label} preview`
                            : isLiveModel
                              ? `Play ${model.label} preview (active live model)`
                              : `Play ${model.label} instant A/B preview`}
                      onclick={() => void togglePreview(preset, model)}
                    >
                      {#if isModelLoading}
                        <span class="vi-voice-loading-dots" aria-hidden="true">•••</span>
                      {:else if isModelPlaying}
                        <svg width="9" height="9" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                          <rect x="5" y="5" width="14" height="14" rx="2.5" />
                        </svg>
                      {:else}
                        <svg width="10" height="10" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                          <path d="M8 5.14v13.72a1 1 0 0 0 1.53.85l10.9-6.86a1 1 0 0 0 0-1.7L9.53 4.29A1 1 0 0 0 8 5.14z" />
                        </svg>
                      {/if}
                      <span class="vi-voice-ab-tag">{modelTag}</span>
                    </button>
                  {/each}
                </div>
              {:else if isChirp}
                <div class="vi-voice-ab-group">
                  <button
                    type="button"
                    class="vi-voice-ab-btn"
                    data-playing={isPlaying}
                    data-loading={isLoading}
                    disabled={isLoading}
                    aria-pressed={isPlaying}
                    aria-label={isLoading
                      ? `Synthesizing preview for ${preset.label}`
                      : isPlaying
                        ? `Stop preview for ${preset.label}`
                        : `Play preview for ${preset.label}`}
                    title={isLoading
                      ? 'Synthesizing preview…'
                      : isPlaying
                        ? 'Stop preview'
                        : 'Play preview'}
                    onclick={() => void togglePreview(preset)}
                  >
                    {#if isLoading}
                      <span class="vi-voice-loading-dots" aria-hidden="true">•••</span>
                    {:else if isPlaying}
                      <svg width="9" height="9" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                        <rect x="5" y="5" width="14" height="14" rx="2.5" />
                      </svg>
                    {:else}
                      <svg width="10" height="10" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                        <path d="M8 5.14v13.72a1 1 0 0 0 1.53.85l10.9-6.86a1 1 0 0 0 0-1.7L9.53 4.29A1 1 0 0 0 8 5.14z" />
                      </svg>
                    {/if}
                    <span class="vi-voice-ab-tag">{isPlaying ? 'Stop' : 'Play'}</span>
                  </button>
                </div>
              {/if}

              <div class="vi-voice-actions">
                <button
                  type="button"
                  class="vi-voice-action-btn"
                  data-role="main"
                  aria-pressed={isMain}
                  disabled={store.voicesSaving}
                  onclick={() => void store.setVoiceConfig({ default_voice: preset.id })}
                >
                  Main
                </button>
                <button
                  type="button"
                  class="vi-voice-action-btn"
                  data-role="intro"
                  data-muted={isIntro && introMuted}
                  aria-pressed={isIntro}
                  disabled={store.voicesSaving}
                  title={isIntro && introMuted
                    ? `Remembered intro voice (muted) — click to unmute ${preset.label}`
                    : `Use ${preset.label} for spoken intro`}
                  onclick={() => void store.setVoiceConfig({ intro_voice: preset.id })}
                >
                  Intro
                </button>
                <button
                  type="button"
                  class="vi-voice-speed-btn"
                  data-custom={isCustomSpeed}
                  disabled={store.voicesSaving}
                  aria-label={`Per-voice speed for ${preset.label}: ${speedLabel}. Click to cycle.`}
                  title={`Per-voice speed (${speedLabel}) — click to cycle`}
                  onclick={() => handleCycleVoiceSpeed(preset)}
                >
                  {speedLabel}
                </button>
              </div>
            </div>
          </div>
        </div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .vi-pill-count {
    opacity: 0.78;
    font-variant-numeric: tabular-nums;
  }
</style>
