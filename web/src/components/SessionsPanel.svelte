<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { previewVoicePreset, resolveAudioUrl } from '../lib/api';
  import { countSessionConversationTurns } from '../lib/conversation';
  import {
    buildSessionLastActivityMap,
    formatLastMessageAge,
    loadSessionsSortMode,
    resolveSessionLastActivity,
    saveSessionsSortMode,
    sortSessions,
    type SessionSortMode,
  } from '../lib/sessionSort';
  import {
    findVoicePreset,
    formatVoiceSpeed,
    type VoxLoopStore,
  } from '../lib/store.svelte';
  import {
    MAX_TTS_SPEED,
    MIN_TTS_SPEED,
    SESSION_SPEED_PRESETS,
    SESSION_SPEED_STEP,
    type RoutableSession,
    type VoicePreset,
  } from '../lib/types';

  let { store }: { store: VoxLoopStore } = $props();

  type ProviderFilter = 'all' | 'qwen' | 'google';

  const ACCENT_ORDER = [
    'UK',
    'SCT',
    'IE',
    'WLS',
    'AU',
    'NZ',
    'ZA',
    'CA',
    'US',
    'NL',
    'INTL',
  ] as const;
  const ACCENT_RANK = new Map<string, number>(ACCENT_ORDER.map((code, idx) => [code, idx]));

  function isGoogleChirpVoice(voice: Pick<VoicePreset, 'id'>): boolean {
    return voice.id.toLowerCase().includes('-chirp3-hd-');
  }

  let sortMode = $state<SessionSortMode>(loadSessionsSortMode());
  let nowMs = $state(Date.now());
  let expandedPeer = $state<string | null>(null);
  let renamingPeer = $state<string | null>(null);
  let renameDraft = $state('');
  let searchQuery = $state('');
  let providerFilter = $state<ProviderFilter>('all');
  let accentFilter = $state<string>('all');
  let playingVoiceId = $state<string | null>(null);
  let loadingVoiceId = $state<string | null>(null);
  let previewError = $state<string | null>(null);

  const previewCache = new Map<string, string>();
  let playingCacheKey: string | null = null;
  let previewAudio: HTMLAudioElement | null = null;
  let previewSeq = 0;
  let clockTimer: number | null = null;
  let destroyed = false;
  let lastBaseUrl = '';

  const lastActivityByPeer = $derived(
    buildSessionLastActivityMap(store.messages, store.dispatches),
  );

  const sortedSessions = $derived(
    sortSessions(store.sessions, sortMode, {
      messages: store.messages,
      dispatches: store.dispatches,
      nicknames: store.sessionNicknames,
      lastActivityByPeer,
    }),
  );

  function selectSortMode(next: SessionSortMode): void {
    if (sortMode === next) return;
    sortMode = next;
    saveSessionsSortMode(next);
  }

  const mainDefaultLabel = $derived.by((): string => {
    const preset = findVoicePreset(store.voicePresets, store.activeDefaultVoice);
    return preset?.label ?? store.activeDefaultVoice ?? 'Auto';
  });

  const googleVoiceCount = $derived(
    store.voicePresets.reduce((count, preset) => count + (isGoogleChirpVoice(preset) ? 1 : 0), 0),
  );
  const qwenVoiceCount = $derived(store.voicePresets.length - googleVoiceCount);
  const hasBothProviders = $derived(qwenVoiceCount > 0 && googleVoiceCount > 0);

  const providerVoices = $derived.by((): VoicePreset[] => {
    if (!hasBothProviders || providerFilter === 'all') {
      return store.voicePresets;
    }
    return store.voicePresets.filter((preset) =>
      providerFilter === 'google' ? isGoogleChirpVoice(preset) : !isGoogleChirpVoice(preset),
    );
  });

  const accentOptions = $derived.by((): Array<{ code: string; label: string; count: number }> => {
    const counts = new Map<string, number>();
    for (const preset of providerVoices) {
      const code = preset.accent?.trim().toUpperCase();
      if (!code) continue;
      counts.set(code, (counts.get(code) ?? 0) + 1);
    }
    const ordered = Array.from(counts.entries())
      .sort(([a], [b]) => {
        const rankA = ACCENT_RANK.get(a);
        const rankB = ACCENT_RANK.get(b);
        if (rankA !== undefined && rankB !== undefined) return rankA - rankB;
        if (rankA !== undefined) return -1;
        if (rankB !== undefined) return 1;
        return a.localeCompare(b);
      })
      .map(([code, count]) => ({ code, label: code, count }));
    return [{ code: 'all', label: 'All', count: providerVoices.length }, ...ordered];
  });

  const filteredVoices = $derived.by((): VoicePreset[] => {
    const q = searchQuery.trim().toLowerCase();
    return providerVoices.filter((preset) => {
      if (
        accentFilter !== 'all' &&
        (preset.accent?.trim().toUpperCase() ?? '') !== accentFilter
      ) {
        return false;
      }
      if (!q) return true;
      const haystack = [
        preset.label,
        preset.id,
        preset.accent,
        preset.gender,
        preset.description,
      ]
        .filter(Boolean)
        .join(' ')
        .toLowerCase();
      return haystack.includes(q);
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
        return matchesProvider && (preset.accent?.trim().toUpperCase() ?? '') === accentFilter;
      });
      if (!hasAccentInProvider) {
        accentFilter = 'all';
      }
    }
  }

  function sessionKey(session: RoutableSession): string {
    return `${session.source}:${session.peer}`;
  }

  function sessionDisplayTitle(session: RoutableSession): string {
    return session.title?.trim() || session.project?.trim() || session.peer;
  }

  function formatQuickPickLabel(session: RoutableSession): string | null {
    const rawTitle = session.title?.trim() ?? '';
    if (rawTitle) {
      const prefix = rawTitle.split(/\s+(?:[—–|·:]|-)\s+|:\s+/)[0]?.trim() ?? '';
      if (prefix.length >= 2 && prefix.length <= 32) {
        return prefix;
      }
      if (rawTitle.length <= 32) {
        return rawTitle;
      }
    }
    const rawProject = session.project?.trim() ?? '';
    if (rawProject) {
      if (/^[a-z0-9][a-z0-9_-]*$/.test(rawProject)) {
        return rawProject
          .split(/[-_]+/)
          .filter(Boolean)
          .map((word) => word.charAt(0).toUpperCase() + word.slice(1))
          .join(' ');
      }
      return rawProject;
    }
    return session.peer?.trim() || null;
  }

  function isDefaultSession(session: RoutableSession): boolean {
    const def = store.defaultDispatchTarget?.trim().toLowerCase();
    if (!def) return false;
    const candidates = [
      session.nickname,
      session.peer,
      session.project,
      session.title,
      formatQuickPickLabel(session),
    ]
      .filter((v): v is string => Boolean(v && v.trim()))
      .map((v) => v.trim().toLowerCase());
    return candidates.includes(def);
  }

  function isPinnedSession(session: RoutableSession): boolean {
    return (
      store.pinnedDispatchTarget !== null &&
      sessionKey(store.pinnedDispatchTarget) === sessionKey(session)
    );
  }

  function resolveVoiceLabel(voiceId: string | null | undefined): string {
    if (!voiceId) return mainDefaultLabel;
    return findVoicePreset(store.voicePresets, voiceId)?.label ?? voiceId;
  }

  function formatPresetTag(preset: VoicePreset): string {
    return [preset.accent?.trim(), preset.gender?.trim()].filter(Boolean).join(' · ');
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
    playingVoiceId = null;
    playingCacheKey = null;
  }

  function handleAudioError(): void {
    if (!previewAudio || !previewAudio.getAttribute('src')) return;
    if (playingCacheKey) {
      previewCache.delete(playingCacheKey);
    }
    playingVoiceId = null;
    playingCacheKey = null;
    previewError = 'Voice demo clip could not be played.';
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
    loadingVoiceId = null;
    playingVoiceId = null;
    playingCacheKey = null;
    if (previewAudio) {
      previewAudio.pause();
      previewAudio.removeAttribute('src');
      previewAudio.load();
    }
  }

  function resolveBaseSpeed(session: RoutableSession): number {
    const voiceId =
      store.sessionVoices[session.peer] ?? session.last_voice_id ?? store.activeDefaultVoice;
    return voiceId ? store.getVoiceSpeed(voiceId) : 1.0;
  }

  async function toggleDemoPreview(preset: VoicePreset, peer: string): Promise<void> {
    const isChirp = isGoogleChirpVoice(preset);
    if (!isChirp && store.voiceModelSwitching) return;

    const modelId = isChirp ? undefined : (store.activeVoiceModel ?? undefined);
    const sessionSpeed = store.getSessionSpeed(peer);
    const effectiveSpeed = sessionSpeed ?? store.getVoiceSpeed(preset.id);
    const speedTag = effectiveSpeed.toFixed(2);
    const cacheKey = isChirp
      ? `google_chirp::${preset.id}::${speedTag}`
      : `${modelId ?? 'default'}::${preset.id}::${speedTag}`;

    if (playingVoiceId === preset.id && playingCacheKey === cacheKey) {
      stopPreview();
      return;
    }

    stopPreview();
    previewError = null;
    const seq = ++previewSeq;

    let audioUrl = previewCache.get(cacheKey);
    if (!audioUrl) {
      loadingVoiceId = preset.id;
      try {
        const res = await previewVoicePreset(
          store.baseUrl,
          preset.id,
          undefined,
          modelId,
          sessionSpeed ?? undefined,
        );
        if (destroyed || seq !== previewSeq) return;
        const resolved = resolveAudioUrl(store.baseUrl, res.audio_url);
        if (!resolved) {
          throw new Error('Server returned an empty demo audio URL.');
        }
        previewCache.set(cacheKey, resolved);
        audioUrl = resolved;
      } catch (err) {
        if (destroyed || seq !== previewSeq) return;
        loadingVoiceId = null;
        previewError =
          err instanceof Error ? err.message : 'Could not load voice demo.';
        return;
      }
      loadingVoiceId = null;
    }

    if (destroyed || seq !== previewSeq) return;
    const el = ensureAudio();
    el.src = audioUrl;
    el.currentTime = 0;
    el.volume = store.settings.volume;
    applyRate(el, store.settings.playbackRate);
    playingVoiceId = preset.id;
    playingCacheKey = cacheKey;

    try {
      await el.play();
    } catch (err) {
      if (destroyed || seq !== previewSeq) return;
      const name = err instanceof DOMException ? err.name : '';
      if (name !== 'AbortError') {
        playingVoiceId = null;
        playingCacheKey = null;
        previewError = 'Voice demo playback failed.';
      }
    }
  }

  function toggleVoicePicker(peer: string): void {
    if (expandedPeer === peer) {
      expandedPeer = null;
      previewError = null;
      stopPreview();
      return;
    }
    stopPreview();
    previewError = null;
    searchQuery = '';
    providerFilter = 'all';
    accentFilter = 'all';
    expandedPeer = peer;
    if (store.voicePresets.length === 0 && !store.voicesLoading && store.canCompose) {
      void store.loadVoicesCatalog();
    }
  }

  async function pickSessionVoice(peer: string, voiceId: string | null): Promise<void> {
    stopPreview();
    previewError = null;
    await store.setSessionVoice(peer, voiceId);
    if (!store.voicesError) {
      expandedPeer = null;
    }
  }

  async function pickSessionSpeed(peer: string, speed: number | null): Promise<void> {
    stopPreview();
    previewError = null;
    await store.setSessionSpeed(peer, speed);
  }

  function stepSessionSpeed(session: RoutableSession, delta: number): void {
    const existing = store.getSessionSpeed(session.peer);
    const base = existing ?? resolveBaseSpeed(session);
    const next = Math.round(Math.max(MIN_TTS_SPEED, Math.min(MAX_TTS_SPEED, base + delta)) * 100) / 100;
    if (existing !== null && Math.abs(next - existing) < 0.001) return;
    void pickSessionSpeed(session.peer, next);
  }

  function messageSession(session: RoutableSession): void {
    store.setPinnedDispatchTarget(session);
    store.setComposerMode('dispatch');
    window.requestAnimationFrame(() => {
      const input = document.querySelector<HTMLInputElement>('.vi-text-form input');
      input?.focus();
    });
  }

  function toggleDefaultSession(session: RoutableSession): void {
    if (isDefaultSession(session)) {
      void store.setDefaultDispatchTarget(null);
    } else {
      void store.setDefaultDispatchTarget(session.peer);
    }
  }

  function focusOnMount(el: HTMLInputElement): void {
    el.focus();
    el.select();
  }

  function openRename(session: RoutableSession): void {
    if (renamingPeer === session.peer) {
      cancelRename();
      return;
    }
    renamingPeer = session.peer;
    renameDraft = session.nickname?.trim() || store.sessionNicknames[session.peer]?.trim() || '';
  }

  function cancelRename(): void {
    renamingPeer = null;
    renameDraft = '';
  }

  async function submitRename(peer: string): Promise<void> {
    const trimmed = renameDraft.trim();
    if (!trimmed) {
      await resetRename(peer);
      return;
    }
    await store.setSessionNickname(peer, trimmed);
    if (store.toast?.tone !== 'error') {
      renamingPeer = null;
      renameDraft = '';
    }
  }

  async function resetRename(peer: string): Promise<void> {
    await store.setSessionNickname(peer, null);
    if (store.toast?.tone !== 'error') {
      renamingPeer = null;
      renameDraft = '';
    }
  }

  function handleRefresh(): void {
    void store.refreshSessions();
    if (!store.voicesLoading) {
      void store.loadVoicesCatalog();
    }
  }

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
    const currentBase = store.baseUrl;
    if (lastBaseUrl && lastBaseUrl !== currentBase) {
      previewCache.clear();
      stopPreview();
    }
    lastBaseUrl = currentBase;
  });

  onMount(() => {
    lastBaseUrl = store.baseUrl;
    nowMs = Date.now();
    clockTimer = window.setInterval(() => {
      nowMs = Date.now();
    }, 30_000);
    if (store.canCompose) {
      void store.refreshSessions();
      if (store.voicePresets.length === 0 && !store.voicesLoading) {
        void store.loadVoicesCatalog();
      }
    }
  });

  onDestroy(() => {
    destroyed = true;
    previewSeq += 1;
    if (clockTimer !== null) {
      window.clearInterval(clockTimer);
      clockTimer = null;
    }
    if (previewAudio) {
      previewAudio.removeEventListener('ended', handleEnded);
      previewAudio.removeEventListener('error', handleAudioError);
      previewAudio.pause();
      previewAudio.removeAttribute('src');
      previewAudio = null;
    }
  });
</script>

<section class="vi-sessions" aria-label="Live agent sessions">
  <div class="vi-sessions-head">
    <div class="vi-sessions-head-copy">
      <h2>Live sessions</h2>
      <span class="vi-sessions-sub">
        {#if store.sessions.length === 0}
          No connected agents
        {:else}
          {store.listeningSessionsCount} listening{#if store.sessions.length !== store.listeningSessionsCount} · {store.sessions.length} total{/if}
        {/if}
      </span>
    </div>
    <div class="vi-sessions-head-controls">
      <div class="vi-seg vi-sessions-sort-seg" role="group" aria-label="Sort sessions">
        <button
          type="button"
          aria-pressed={sortMode === 'recent'}
          title="Most recently communicated with first"
          onclick={() => selectSortMode('recent')}
        >
          Recent
        </button>
        <button
          type="button"
          aria-pressed={sortMode === 'status'}
          title="Listening sessions first"
          onclick={() => selectSortMode('status')}
        >
          Active
        </button>
        <button
          type="button"
          aria-pressed={sortMode === 'name'}
          title="Alphabetical by name"
          onclick={() => selectSortMode('name')}
        >
          A–Z
        </button>
      </div>
      <button
        type="button"
        class="vi-mini-btn vi-sessions-refresh"
        disabled={store.sessionsLoading || !store.canCompose}
        onclick={handleRefresh}
      >
        {store.sessionsLoading ? 'Checking…' : 'Refresh'}
      </button>
    </div>
  </div>

  {#if sortedSessions.length === 0}
    <div class="vi-empty vi-sessions-empty">
      <div class="vi-empty-icon" aria-hidden="true">
        <svg
          width="18"
          height="18"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.9"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          <rect x="3" y="4" width="18" height="14" rx="2.5" />
          <path d="M8 20h8" />
          <path d="M12 18v2" />
        </svg>
      </div>
      <h2>No active agent sessions</h2>
      <p>
        Listening Claude, Antigravity, and OpenCode sessions appear here automatically.
      </p>
      <button
        type="button"
        class="vi-mini-btn"
        disabled={store.sessionsLoading || !store.canCompose}
        onclick={handleRefresh}
      >
        {store.sessionsLoading ? 'Checking…' : 'Refresh sessions'}
      </button>
    </div>
  {:else}
    <div class="vi-session-list" role="list" aria-label="Connected agent sessions">
      {#each sortedSessions as session (sessionKey(session))}
        {@const title = sessionDisplayTitle(session)}
        {@const nickname =
          session.nickname?.trim() || store.sessionNicknames[session.peer]?.trim() || null}
        {@const hasCustomNickname = Boolean(store.sessionNicknames[session.peer]?.trim())}
        {@const overrideId = store.sessionVoices[session.peer]}
        {@const sessionSpeed = store.getSessionSpeed(session.peer)}
        {@const baseSpeed = resolveBaseSpeed(session)}
        {@const effectiveSpeed = sessionSpeed ?? baseSpeed}
        {@const matchedOverridePreset = overrideId
          ? findVoicePreset(store.voicePresets, overrideId)
          : undefined}
        {@const isExpanded = expandedPeer === session.peer}
        {@const isRenaming = renamingPeer === session.peer}
        {@const isDefault = isDefaultSession(session)}
        {@const isPinned = isPinnedSession(session)}
        {@const isHardPinned = store.hardPinnedSession?.peer === session.peer}
        {@const historyCount = countSessionConversationTurns(
          session.peer,
          store.messages,
          store.dispatches,
        )}
        {@const lastActivityAt = resolveSessionLastActivity(session, lastActivityByPeer)}
        {@const lastActivityLabel = formatLastMessageAge(lastActivityAt, nowMs)}
        {@const hostProject = [session.host, session.project].filter(Boolean).join(' · ')}

        <article class="vi-session-card" role="listitem">
          <div class="vi-session-card-head">
            <div class="vi-session-title-wrap">
              <span
                class="vi-session-dot"
                data-listening={session.listening}
                title={session.listening ? 'Listening' : 'Idle'}
                aria-hidden="true"
              ></span>
              <strong class="vi-session-card-title" title={title}>{title}</strong>
              {#if nickname}
                <span class="vi-callsign-pill" title={`Voice callsign: ${nickname}`}>
                  {nickname}
                </span>
              {/if}
            </div>
            <div class="vi-session-badges">
              {#if isHardPinned}
                <span
                  class="vi-hard-pin-badge"
                  title="Pinned — all voice & messages go here"
                >
                  Pinned
                </span>
              {/if}
              <span class="vi-harness-tag">{session.harness}</span>
              <span class="vi-source-pill" data-source={session.source}>{session.source}</span>
            </div>
          </div>

          <div class="vi-session-meta">
            <code class="vi-session-peer" title={session.peer}>{session.peer}</code>
            {#if hostProject}
              <span class="vi-session-host" title={hostProject}>{hostProject}</span>
            {/if}
            {#if lastActivityLabel}
              <span
                class="vi-session-activity"
                title={`Last communication: ${new Date(lastActivityAt ?? '').toLocaleString()}`}
              >
                {lastActivityLabel}
              </span>
            {/if}
          </div>

          <div class="vi-session-voice-bar">
            <div class="vi-session-voice-status">
              {#if overrideId}
                <span
                  class="vi-session-voice-pill override"
                  title={`Pinned override voice: ${resolveVoiceLabel(overrideId)}`}
                >
                  {resolveVoiceLabel(overrideId)} · Override
                </span>
                <button
                  type="button"
                  class="vi-voice-clear-btn"
                  disabled={store.voicesSaving}
                  title={`Clear voice override for ${title}`}
                  onclick={() => void pickSessionVoice(session.peer, null)}
                >
                  Reset
                </button>
              {:else if session.last_voice_id}
                <span
                  class="vi-session-voice-pill"
                  title={`Agent voice: ${resolveVoiceLabel(session.last_voice_id)}`}
                >
                  Agent: {resolveVoiceLabel(session.last_voice_id)}
                </span>
              {:else}
                <span
                  class="vi-session-voice-pill"
                  title={`Default voice: ${mainDefaultLabel}`}
                >
                  Default ({mainDefaultLabel})
                </span>
              {/if}
              {#if sessionSpeed !== null}
                <span
                  class="vi-session-voice-pill override vi-session-speed-pill"
                  title={`Speaking speed override: ${formatVoiceSpeed(sessionSpeed)}`}
                >
                  {formatVoiceSpeed(sessionSpeed)}
                </span>
              {/if}
            </div>

            <button
              type="button"
              class="vi-session-choose-btn"
              aria-expanded={isExpanded}
              disabled={!store.canCompose}
              onclick={() => toggleVoicePicker(session.peer)}
            >
              <span>{isExpanded ? 'Close' : 'Voice & speed'}</span>
              <svg
                class="vi-chevron"
                data-open={isExpanded}
                width="12"
                height="12"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="2.2"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <polyline points="6 9 12 15 18 9" />
              </svg>
            </button>
          </div>

          {#if isExpanded}
            <div
              class="vi-voice-picker"
              role="region"
              aria-label={`Voice and speaking speed for ${title}`}
            >
              <div class="vi-speed-control" role="group" aria-label={`Speaking speed for ${title}`}>
                <div class="vi-speed-head">
                  <div class="vi-speed-head-left">
                    <span class="vi-speed-label">Speaking speed</span>
                    <span class="vi-speed-current" data-custom={sessionSpeed !== null}>
                      {#if sessionSpeed !== null}
                        {formatVoiceSpeed(sessionSpeed)}
                      {:else if Math.abs(baseSpeed - 1.0) >= 0.005}
                        Default ({formatVoiceSpeed(baseSpeed)})
                      {:else}
                        Default
                      {/if}
                    </span>
                  </div>
                  <div class="vi-speed-tools">
                    <button
                      type="button"
                      class="vi-speed-step-btn"
                      disabled={store.voicesSaving || effectiveSpeed <= MIN_TTS_SPEED + 0.001}
                      aria-label={`Slow down ${title} by 0.05×`}
                      title="Slower (−0.05×)"
                      onclick={() => stepSessionSpeed(session, -SESSION_SPEED_STEP)}
                    >
                      −
                    </button>
                    <button
                      type="button"
                      class="vi-speed-step-btn"
                      disabled={store.voicesSaving || effectiveSpeed >= MAX_TTS_SPEED - 0.001}
                      aria-label={`Speed up ${title} by 0.05×`}
                      title="Faster (+0.05×)"
                      onclick={() => stepSessionSpeed(session, SESSION_SPEED_STEP)}
                    >
                      +
                    </button>
                    {#if sessionSpeed !== null}
                      <button
                        type="button"
                        class="vi-voice-clear-btn"
                        disabled={store.voicesSaving}
                        title={`Reset speaking speed for ${title} to default`}
                        onclick={() => void pickSessionSpeed(session.peer, null)}
                      >
                        Reset
                      </button>
                    {/if}
                  </div>
                </div>

                <div class="vi-speed-pills">
                  {#each SESSION_SPEED_PRESETS as presetSpeed (presetSpeed)}
                    {@const isSpeedActive =
                      sessionSpeed !== null && Math.abs(sessionSpeed - presetSpeed) < 0.005}
                    <button
                      type="button"
                      class="vi-speed-pill"
                      aria-pressed={isSpeedActive}
                      disabled={store.voicesSaving}
                      title={`Set speaking speed to ${formatVoiceSpeed(presetSpeed)}`}
                      onclick={() => {
                        if (!isSpeedActive) {
                          void pickSessionSpeed(session.peer, presetSpeed);
                        }
                      }}
                    >
                      {formatVoiceSpeed(presetSpeed)}
                    </button>
                  {/each}
                </div>
              </div>

              <input
                type="text"
                class="vi-voice-picker-search"
                bind:value={searchQuery}
                placeholder="Search voices…"
                aria-label="Filter voices by name, accent, or style"
              />

              {#if hasBothProviders}
                <div class="vi-accent-filters" role="group" aria-label="Filter voices by provider">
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
                <div class="vi-accent-filters" role="group" aria-label="Filter voices by accent">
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

              {#if previewError}
                <div class="vi-inline-error" role="status">{previewError}</div>
              {/if}

              {#if store.voicesLoading && store.voicePresets.length === 0}
                <span class="vi-sub-row">Loading voices…</span>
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
              {:else}
                <div class="vi-voice-picker-list" role="listbox" aria-label="Available voices">
                  <button
                    type="button"
                    role="option"
                    aria-selected={!overrideId}
                    class="vi-voice-picker-auto"
                    disabled={store.voicesSaving}
                    onclick={() => void pickSessionVoice(session.peer, null)}
                  >
                    <span class="vi-voice-picker-auto-copy">
                      <strong>Auto (Agent / Default)</strong>
                      <span>
                        {#if session.last_voice_id}
                          Uses agent voice ({resolveVoiceLabel(session.last_voice_id)})
                        {:else}
                          Uses server default ({mainDefaultLabel})
                        {/if}
                      </span>
                    </span>
                    {#if !overrideId}
                      <span class="vi-voice-picker-check" aria-hidden="true">✓</span>
                    {/if}
                  </button>

                  {#if filteredVoices.length === 0}
                    <span class="vi-sub-row vi-voice-picker-empty">
                      No voices match this filter.
                    </span>
                  {:else}
                    {#each filteredVoices as preset (preset.id)}
                      {@const isChirp = isGoogleChirpVoice(preset)}
                      {@const isSelected = matchedOverridePreset
                        ? matchedOverridePreset.id === preset.id
                        : overrideId === preset.id}
                      {@const isPlaying = playingVoiceId === preset.id}
                      {@const isLoading = loadingVoiceId === preset.id}
                      {@const tag = formatPresetTag(preset)}

                      <div class="vi-voice-picker-row" data-selected={isSelected}>
                        <button
                          type="button"
                          class="vi-voice-picker-play"
                          data-playing={isPlaying}
                          data-loading={isLoading}
                          disabled={isLoading || (!isChirp && store.voiceModelSwitching)}
                          aria-label={isPlaying
                            ? `Stop ${preset.label} demo`
                            : sessionSpeed !== null
                              ? `Play ${preset.label} demo at ${formatVoiceSpeed(sessionSpeed)}`
                              : `Play ${preset.label} demo`}
                          title={isPlaying
                            ? 'Stop demo'
                            : sessionSpeed !== null
                              ? `Play ${preset.label} demo at ${formatVoiceSpeed(sessionSpeed)}`
                              : `Play ${preset.label} demo`}
                          onclick={() => void toggleDemoPreview(preset, session.peer)}
                        >
                          {#if isLoading}
                            <span class="vi-voice-loading-dots" aria-hidden="true">••</span>
                          {:else if isPlaying}
                            <svg width="9" height="9" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                              <rect x="5" y="5" width="14" height="14" rx="2.5" />
                            </svg>
                          {:else}
                            <svg width="10" height="10" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                              <path d="M8 5.14v13.72a1 1 0 0 0 1.53.85l10.9-6.86a1 1 0 0 0 0-1.7L9.53 4.29A1 1 0 0 0 8 5.14z" />
                            </svg>
                          {/if}
                        </button>

                        <button
                          type="button"
                          role="option"
                          aria-selected={isSelected}
                          class="vi-voice-picker-opt"
                          disabled={store.voicesSaving}
                          onclick={() => void pickSessionVoice(session.peer, preset.id)}
                        >
                          <span class="vi-voice-picker-opt-top">
                            <strong class="vi-voice-picker-name">{preset.label}</strong>
                            {#if tag}
                              <span class="vi-voice-tag">{tag}</span>
                            {/if}
                          </span>
                          {#if preset.description}
                            <span class="vi-voice-picker-desc">{preset.description}</span>
                          {/if}
                        </button>

                        {#if isSelected}
                          <span class="vi-voice-picker-check" aria-hidden="true">✓</span>
                        {/if}
                      </div>
                    {/each}
                  {/if}
                </div>
              {/if}
            </div>
          {/if}

          {#if isRenaming}
            <form
              class="vi-rename-bar"
              onsubmit={(ev) => {
                ev.preventDefault();
                void submitRename(session.peer);
              }}
            >
              <input
                use:focusOnMount
                type="text"
                class="vi-rename-input"
                maxlength="32"
                placeholder="e.g. John, Maya"
                aria-label={`Voice callsign for ${title}`}
                bind:value={renameDraft}
                disabled={store.friendlyNamesSaving}
                onkeydown={(ev) => {
                  if (ev.key === 'Escape') {
                    ev.preventDefault();
                    cancelRename();
                  }
                }}
              />
              <div class="vi-rename-actions">
                <button
                  type="submit"
                  class="vi-mini-btn send"
                  disabled={store.friendlyNamesSaving || !renameDraft.trim()}
                >
                  {store.friendlyNamesSaving ? 'Saving…' : 'Save'}
                </button>
                <button
                  type="button"
                  class="vi-mini-btn"
                  disabled={store.friendlyNamesSaving || (!nickname && !hasCustomNickname)}
                  onclick={() => void resetRename(session.peer)}
                >
                  Reset
                </button>
                <button
                  type="button"
                  class="vi-mini-btn"
                  disabled={store.friendlyNamesSaving}
                  onclick={cancelRename}
                >
                  Cancel
                </button>
              </div>
            </form>
          {/if}

          <div class="vi-session-actions">
            <button
              type="button"
              class="vi-session-action-btn primary"
              aria-pressed={isPinned}
              disabled={!store.canCompose}
              onclick={() => messageSession(session)}
            >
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
                <line x1="22" y1="2" x2="11" y2="13" />
                <polygon points="22 2 15 22 11 13 2 9 22 2" />
              </svg>
              <span>{isPinned ? 'Pinned in composer' : 'Message'}</span>
            </button>

            <button
              type="button"
              class="vi-session-action-btn vi-session-pin-btn"
              aria-pressed={isHardPinned}
              disabled={!store.canCompose}
              title={isHardPinned
                ? 'Pinned — all voice & messages go here. Click to unpin.'
                : `Pin ${title} so all voice & messages go here`}
              onclick={() => store.togglePinSession(session)}
            >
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
                <path d="M12 17v5" />
                <path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" />
              </svg>
              <span>{isHardPinned ? 'Pinned' : 'Pin'}</span>
            </button>

            <button
              type="button"
              class="vi-session-action-btn"
              aria-pressed={store.activeThreadPeer === session.peer}
              title={`View conversation history with ${title}`}
              onclick={() => store.openSessionThread(session.peer)}
            >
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
                <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
              </svg>
              <span>History{#if historyCount > 0}{' '}({historyCount}){/if}</span>
            </button>

            <button
              type="button"
              class="vi-session-action-btn"
              aria-pressed={isRenaming}
              disabled={!store.canCompose || store.friendlyNamesSaving}
              title={nickname
                ? `Rename voice callsign (${nickname})`
                : 'Assign a short voice callsign to this session'}
              onclick={() => openRename(session)}
            >
              <span>{nickname ? 'Rename' : 'Name'}</span>
            </button>

            <button
              type="button"
              class="vi-session-action-btn"
              aria-pressed={isDefault}
              disabled={!store.canCompose || store.defaultDispatchSaving}
              title={isDefault
                ? 'Clear as default catch-all session'
                : 'Use as default catch-all session when no agent is named'}
              onclick={() => toggleDefaultSession(session)}
            >
              <span>{isDefault ? 'Default ★' : 'Default'}</span>
            </button>
          </div>
        </article>
      {/each}
    </div>
  {/if}
</section>

<style>
  .vi-pill-count {
    opacity: 0.78;
    font-variant-numeric: tabular-nums;
  }

  .vi-session-speed-pill {
    font-family: var(--vi-mono);
    font-variant-numeric: tabular-nums;
    flex-shrink: 0;
  }

  .vi-speed-control {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 7px 8px;
    border-radius: 8px;
    background: var(--vi-well);
    border: 1px solid var(--vi-border);
    min-width: 0;
  }

  .vi-speed-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    min-width: 0;
  }

  .vi-speed-head-left {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    flex: 1;
  }

  .vi-speed-label {
    font-size: 11px;
    font-weight: 600;
    color: var(--vi-ink);
    white-space: nowrap;
  }

  .vi-speed-current {
    font-family: var(--vi-mono);
    font-size: 10.5px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    color: var(--vi-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .vi-speed-current[data-custom='true'] {
    color: var(--vi-accent);
  }

  .vi-speed-tools {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }

  .vi-speed-step-btn {
    appearance: none;
    width: 22px;
    height: 22px;
    padding: 0;
    border-radius: 6px;
    border: 1px solid var(--vi-border-strong);
    background: var(--vi-surface);
    color: var(--vi-ink);
    font-family: var(--vi-mono);
    font-size: 13px;
    font-weight: 600;
    line-height: 1;
    display: grid;
    place-items: center;
    cursor: pointer;
    flex-shrink: 0;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-speed-step-btn:hover:not(:disabled) {
    background: var(--vi-well-hover);
    border-color: var(--vi-accent);
    color: var(--vi-accent);
  }

  .vi-speed-step-btn:disabled {
    opacity: 0.42;
    cursor: default;
  }

  .vi-speed-pills {
    display: grid;
    grid-template-columns: repeat(6, minmax(0, 1fr));
    gap: 4px;
    width: 100%;
  }

  .vi-speed-pill {
    appearance: none;
    min-width: 0;
    padding: 4px 2px;
    border-radius: 7px;
    border: 1px solid var(--vi-border);
    background: var(--vi-surface);
    color: var(--vi-muted);
    font-family: var(--vi-mono);
    font-size: 10.5px;
    font-weight: 580;
    font-variant-numeric: tabular-nums;
    text-align: center;
    white-space: nowrap;
    cursor: pointer;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-speed-pill:hover:not(:disabled):not([aria-pressed='true']) {
    background: var(--vi-well-hover);
    color: var(--vi-ink);
    border-color: var(--vi-border-strong);
  }

  .vi-speed-pill[aria-pressed='true'] {
    background: var(--vi-accent-soft);
    color: var(--vi-accent);
    border-color: var(--vi-accent);
    font-weight: 640;
  }

  .vi-speed-pill:disabled {
    opacity: 0.55;
    cursor: default;
  }
</style>
