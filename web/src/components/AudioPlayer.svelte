<script lang="ts">
  import { onMount } from 'svelte';
  import { formatTime, waveformBarsForId, type AudioQueue } from '../lib/audio.svelte';
  import type { PlaybackRate, VoiceMessage } from '../lib/types';

  let {
    message,
    audio,
    playbackRate,
    onCycleSpeed,
  }: {
    message: VoiceMessage;
    audio: AudioQueue;
    playbackRate: PlaybackRate;
    onCycleSpeed: () => void;
  } = $props();

  const hasAudio = $derived(Boolean(message.audio_url));
  const isCurrent = $derived(audio.currentMessageId === message.id);
  const playingThis = $derived(isCurrent && audio.isPlaying);
  const isAnnouncing = $derived(isCurrent && audio.currentPhase === 'intro');
  const isAwaitingBody = $derived(isCurrent && audio.currentPhase === 'awaiting_body');
  const synthesisError = $derived(audio.getSynthesisError(message.id));
  const displayError = $derived((audio.error && isCurrent ? audio.error : null) ?? synthesisError);
  const isSynthesizing = $derived(
    isAwaitingBody ||
      (message.status === 'waiting' && !hasAudio && !isAnnouncing && !displayError),
  );
  const pendingLabel = $derived(
    isAnnouncing ? 'Announcing…' : isSynthesizing ? 'Synthesizing voice…' : null,
  );
  let isWideWaveform = $state(false);

  onMount(() => {
    if (typeof window === 'undefined' || !window.matchMedia) return;
    const mq = window.matchMedia('(min-width: 768px)');
    isWideWaveform = mq.matches;
    const onChange = (ev: MediaQueryListEvent) => {
      isWideWaveform = ev.matches;
    };
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
  });

  const bars = $derived(waveformBarsForId(message.id, isWideWaveform ? 56 : 24));

  const durationSec = $derived.by(() => {
    if (isCurrent && audio.currentPhase === 'body' && audio.duration > 0) return audio.duration;
    if (message.duration_ms && message.duration_ms > 0) return message.duration_ms / 1000;
    return 0;
  });

  const elapsedSec = $derived(isCurrent && audio.currentPhase === 'body' ? audio.currentTime : 0);

  const progress = $derived.by(() => {
    if (!isCurrent || audio.currentPhase !== 'body' || durationSec <= 0) return 0;
    return Math.max(0, Math.min(1, elapsedSec / durationSec));
  });

  function handleWaveClick(ev: MouseEvent) {
    if (!hasAudio) return;
    const el = ev.currentTarget as HTMLButtonElement;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return;
    const ratio = (ev.clientX - rect.left) / rect.width;
    audio.seek(message, ratio);
  }
</script>

<div class="vi-player" aria-label="Voice message audio player">
  <button
    type="button"
    class="vi-play-btn"
    disabled={!hasAudio && !playingThis}
    aria-label={playingThis ? 'Pause' : pendingLabel ?? 'Play'}
    title={playingThis ? 'Pause' : hasAudio ? 'Play' : (pendingLabel ?? 'No synthesized audio clip')}
    onclick={() => audio.togglePlay(message)}
  >
    {#if playingThis}
      <svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
        <rect x="6" y="5" width="4" height="14" rx="1" />
        <rect x="14" y="5" width="4" height="14" rx="1" />
      </svg>
    {:else if isSynthesizing}
      <span class="vi-voice-loading-dots" aria-hidden="true">•••</span>
    {:else}
      <svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
        <path d="M8 5.14v13.72a1 1 0 0 0 1.53.85l10.9-6.86a1 1 0 0 0 0-1.7L9.53 4.29A1 1 0 0 0 8 5.14z" />
      </svg>
    {/if}
  </button>

  {#if pendingLabel}
    <div
      class="vi-player-status"
      data-phase={isAnnouncing ? 'intro' : 'synthesizing'}
      role="status"
      aria-live="polite"
    >
      <span class="vi-player-status-dot" aria-hidden="true"></span>
      <span>{pendingLabel}</span>
    </div>
  {:else}
    <button
      type="button"
      class="vi-wave"
      disabled={!hasAudio}
      aria-label="Seek audio waveform"
      onclick={handleWaveClick}
    >
      {#each bars as height, idx}
        {@const threshold = (idx + 0.5) / bars.length}
        <span
          class="vi-wave-bar"
          class:played={progress >= threshold}
          style="height: {height}%"
        ></span>
      {/each}
    </button>

    <span class="vi-time">
      {formatTime(elapsedSec)} / {formatTime(durationSec)}
    </span>
  {/if}

  <button
    type="button"
    class="vi-speed-pill"
    data-boosted={playbackRate !== 1}
    aria-label="Playback speed {playbackRate}x, click to change"
    title="Playback speed (click to cycle)"
    onclick={onCycleSpeed}
  >
    {playbackRate}×
  </button>

  <button
    type="button"
    class="vi-icon-sm"
    disabled={!hasAudio}
    aria-label="Replay clip"
    title="Replay"
    onclick={() => audio.replay(message)}
  >
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <polyline points="1 4 1 10 7 10" />
      <path d="M3.51 15a9 9 0 1 0 2.13-9.36L1 10" />
    </svg>
  </button>

  {#if isCurrent && (audio.isOutputActive || isAwaitingBody)}
    <button
      type="button"
      class="vi-icon-sm vi-stop-btn"
      aria-label={audio.queueIds.length > 0
        ? `Stop playback and clear ${audio.queueIds.length} queued`
        : 'Stop playback'}
      title={audio.queueIds.length > 0
        ? `Stop playback and clear ${audio.queueIds.length} queued`
        : 'Stop playback'}
      onclick={() => audio.stop()}
    >
      <svg width="12" height="12" viewBox="0 0 14 14" fill="currentColor" aria-hidden="true">
        <rect x="2.5" y="2.5" width="9" height="9" rx="1.8" />
      </svg>
    </button>
  {/if}

  <button
    type="button"
    class="vi-icon-sm"
    disabled={!hasAudio && !isAnnouncing && !isAwaitingBody && audio.queueIds.length === 0}
    aria-label="Skip to next queued clip"
    title={audio.queueIds.length > 0 ? `Skip (${audio.queueIds.length} queued)` : 'Skip'}
    onclick={() => audio.skip()}
  >
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <polygon points="5 4 15 12 5 20 5 4" />
      <line x1="19" y1="5" x2="19" y2="19" />
    </svg>
  </button>
</div>

{#if audio.autoplayBlocked}
  <button type="button" class="vi-unlock-banner" onclick={() => audio.unlockAndPlay()}>
    Tap to enable automatic audio playback
  </button>
{/if}

{#if displayError}
  <div class="vi-inline-error" role="status">{displayError}</div>
{/if}
