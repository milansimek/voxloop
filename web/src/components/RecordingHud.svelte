<script lang="ts">
  import { onMount } from 'svelte';
  import { sendRecordingHudAction, subscribeRecordingHudState } from '../lib/tauri';
  import type { RecordingHudAction, RecordingHudState, ThemeMode } from '../lib/types';

  const PILL_BAR_WEIGHTS = [0.42, 0.78, 1.0, 0.78, 0.42];
  const COMPACT_BAR_WEIGHTS = [0.28, 0.46, 0.68, 0.86, 0.97, 1.0, 0.97, 0.86, 0.68, 0.46, 0.28];

  let hud = $state<RecordingHudState>({
    mode: 'pill',
    theme: 'system',
    phase: 'idle',
    micLevel: 0,
    elapsedMs: 0,
    transcript: '',
    targetLabel: null,
    countdownSec: null,
    countdownTotalSec: 0,
    errorText: null,
  });

  let draftText = $state('');
  let inputFocused = $state(false);
  let wavePhase = $state(0);
  let captionBodyEl = $state<HTMLDivElement | null>(null);
  let userScrolledCaption = $state(false);
  let lastCaptionMessageId: string | null = null;
  let smoothCaptionScroll = 0;

  function applyHudTheme(theme: ThemeMode): void {
    if (typeof document === 'undefined') return;
    const root = document.documentElement;
    if (theme === 'system') {
      delete root.dataset.theme;
    } else {
      root.dataset.theme = theme;
    }
  }

  function applySavedThemeFallback(): void {
    try {
      const raw = localStorage.getItem('voxloop.settings');
      if (!raw) return;
      const parsed = JSON.parse(raw) as { theme?: unknown };
      if (parsed.theme === 'light' || parsed.theme === 'dark' || parsed.theme === 'system') {
        applyHudTheme(parsed.theme);
      }
    } catch {
      // Ignore storage read errors in overlay window
    }
  }

  function dispatchAction(action: RecordingHudAction): void {
    void sendRecordingHudAction(action);
  }

  function formatElapsed(ms: number): string {
    const totalSecs = Math.max(0, Math.floor(ms / 1000));
    const mins = Math.floor(totalSecs / 60);
    const secs = totalSecs % 60;
    return `${mins}:${secs.toString().padStart(2, '0')}`;
  }

  function computeBarHeight(
    index: number,
    weight: number,
    level: number,
    phase: number,
    minPx: number,
    maxPx: number,
  ): number {
    const clamped = Math.max(0, Math.min(1, level));
    const harmonic = 0.72 + 0.28 * Math.sin(phase * 7.2 + index * 1.15);
    const idleBreath = 0.08 * (0.5 + 0.5 * Math.sin(phase * 3.1 + index * 0.9));
    const energy = Math.min(1, clamped * weight * harmonic + idleBreath);
    return Math.round(minPx + energy * (maxPx - minPx));
  }

  const pillStatusLabel = $derived.by(() => {
    const custom = hud.statusLabel?.trim();
    if (custom) return custom;
    switch (hud.phase) {
      case 'speaking':
        return hud.targetLabel?.trim() || 'Speaking';
      case 'recording':
        return 'Listening';
      case 'transcribing':
        return 'Transcribing…';
      case 'preview':
        if (hud.countdownSec !== null) {
          return `Sending ${Math.ceil(hud.countdownSec)}s`;
        }
        return 'Review';
      case 'sending':
        return 'Sending…';
      case 'sent':
        return 'Sent ✓';
      case 'error':
        return 'Error';
      default:
        return 'Ready';
    }
  });

  const compactPhaseLabel = $derived.by(() => {
    const custom = hud.statusLabel?.trim();
    if (custom) return custom;
    switch (hud.phase) {
      case 'speaking':
        return hud.targetLabel?.trim() || 'Agent';
      case 'recording':
        return 'Listening';
      case 'transcribing':
        return 'Transcribing…';
      case 'preview':
        return 'Preview';
      case 'sending':
        return 'Sending…';
      case 'sent':
        return 'Sent ✓';
      case 'error':
        return 'Error';
      default:
        return 'Ready';
    }
  });

  const countdownPct = $derived.by(() => {
    if (hud.countdownSec === null || hud.countdownTotalSec <= 0) return 0;
    return Math.max(0, Math.min(100, Math.round((hud.countdownSec / hud.countdownTotalSec) * 100)));
  });

  const speechProgressPct = $derived.by(() => {
    const raw = hud.playbackProgress ?? 0;
    if (!Number.isFinite(raw)) return 0;
    return Math.max(0, Math.min(100, Math.round(raw * 1000) / 10));
  });

  const speechLingering = $derived(hud.phase === 'speaking' && hud.statusLabel === 'Done');

  const canSendPreview = $derived(hud.phase === 'preview' && draftText.trim().length > 0);

  function openSpeechMessage(): void {
    dispatchAction({ type: 'expand', messageId: hud.agentMessageId ?? null });
  }

  function dismissSpeechCaption(): void {
    dispatchAction({ type: 'dismiss-caption', messageId: hud.agentMessageId ?? null });
  }

  function handleSpeechBodyKeydown(ev: KeyboardEvent): void {
    if (ev.key === 'Enter' || ev.key === ' ') {
      ev.preventDefault();
      openSpeechMessage();
    } else if (ev.key === 'Escape') {
      ev.preventDefault();
      dismissSpeechCaption();
    }
  }

  function handleTranscriptFocus(): void {
    inputFocused = true;
    if (hud.phase === 'preview' && hud.countdownSec !== null) {
      dispatchAction({ type: 'edit', text: draftText });
    }
  }

  function handleTranscriptBlur(): void {
    inputFocused = false;
  }

  function handleTranscriptInput(ev: Event): void {
    const target = ev.currentTarget as HTMLTextAreaElement;
    draftText = target.value;
    dispatchAction({ type: 'edit', text: draftText });
  }

  function handleTranscriptKeydown(ev: KeyboardEvent): void {
    if (ev.key === 'Enter' && !ev.shiftKey) {
      ev.preventDefault();
      if (canSendPreview) {
        dispatchAction({ type: 'send' });
      }
    } else if (ev.key === 'Escape') {
      ev.preventDefault();
      dispatchAction({ type: 'cancel' });
    }
  }

  function handlePillPrimaryClick(): void {
    if (hud.phase === 'preview' || hud.phase === 'error') {
      dispatchAction({ type: 'expand' });
    }
  }

  $effect(() => {
    const nextId = hud.phase === 'speaking' ? (hud.agentMessageId ?? null) : null;
    if (nextId !== lastCaptionMessageId) {
      lastCaptionMessageId = nextId;
      userScrolledCaption = false;
      smoothCaptionScroll = 0;
      if (captionBodyEl) {
        captionBodyEl.scrollTop = 0;
      }
    }
  });

  $effect(() => {
    if (hud.phase !== 'speaking') {
      return;
    }
    let rafId = 0;
    let lastTs = performance.now();
    const step = (now: number) => {
      const dt = Math.min(0.1, Math.max(0.001, (now - lastTs) / 1000));
      lastTs = now;
      const el = captionBodyEl;
      if (el && !userScrolledCaption) {
        const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
        if (maxScroll > 1) {
          const p = Math.max(0, Math.min(1, hud.playbackProgress ?? 0));
          const ratio = p <= 0.12 ? 0 : p >= 0.88 ? 1 : (p - 0.12) / 0.76;
          const target = maxScroll * ratio;
          const nextPos = smoothCaptionScroll + (target - smoothCaptionScroll) * Math.min(1, dt * 6);
          smoothCaptionScroll = Math.max(smoothCaptionScroll, Math.min(maxScroll, nextPos));
          el.scrollTop = smoothCaptionScroll;
        }
      }
      rafId = window.requestAnimationFrame(step);
    };
    rafId = window.requestAnimationFrame(step);
    return () => {
      window.cancelAnimationFrame(rafId);
    };
  });

  $effect(() => {
    if (hud.phase !== 'recording') return;
    let rafId = 0;
    const started = performance.now();
    const tick = (now: number) => {
      wavePhase = (now - started) / 1000;
      rafId = window.requestAnimationFrame(tick);
    };
    rafId = window.requestAnimationFrame(tick);
    return () => {
      window.cancelAnimationFrame(rafId);
    };
  });

  onMount(() => {
    document.documentElement.dataset.overlay = 'true';
    applySavedThemeFallback();

    let unmounted = false;
    let unlisten: (() => void) | null = null;

    void subscribeRecordingHudState((next) => {
      if (unmounted) return;
      const prevPhase = hud.phase;
      applyHudTheme(next.theme);
      hud = next;
      if (next.phase === 'preview') {
        if (prevPhase !== 'preview' || (!inputFocused && next.transcript !== draftText)) {
          draftText = next.transcript;
        }
      } else {
        draftText = next.transcript;
      }
    }).then((fn) => {
      if (unmounted) {
        fn();
      } else {
        unlisten = fn;
      }
    });

    const onKeydown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape' && hud.phase !== 'idle' && hud.phase !== 'sent') {
        ev.preventDefault();
        if (hud.phase === 'speaking') {
          dismissSpeechCaption();
        } else {
          dispatchAction({ type: 'cancel' });
        }
      }
    };
    window.addEventListener('keydown', onKeydown);

    return () => {
      unmounted = true;
      window.removeEventListener('keydown', onKeydown);
      unlisten?.();
    };
  });
</script>

<div
  class="vi-hud-root"
  data-mode={hud.mode}
  data-phase={hud.phase}
  role="status"
  aria-live="polite"
>
  {#if hud.mode === 'pill'}
    <div class="vi-hud-pill" data-phase={hud.phase}>
      <button
        type="button"
        class="vi-hud-pill-main"
        data-interactive={hud.phase === 'preview' || hud.phase === 'error'}
        title={hud.phase === 'error'
          ? hud.errorText || 'Recording error — click to open VoxLoop'
          : hud.phase === 'preview'
            ? 'Click to expand in VoxLoop'
            : pillStatusLabel}
        onclick={handlePillPrimaryClick}
      >
        {#if hud.phase === 'recording'}
          <span class="vi-hud-dot recording" aria-hidden="true"></span>
          <span class="vi-hud-wave pill" aria-hidden="true">
            {#each PILL_BAR_WEIGHTS as weight, idx}
              <i
                style="height: {computeBarHeight(idx, weight, hud.micLevel, wavePhase, 3, 14)}px"
              ></i>
            {/each}
          </span>
        {:else if hud.phase === 'transcribing' || hud.phase === 'sending'}
          <span class="vi-hud-spinner" aria-hidden="true"></span>
        {:else if hud.phase === 'sent'}
          <span class="vi-hud-check" aria-hidden="true">
            <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
              <polyline points="20 6 9 17 4 12" />
            </svg>
          </span>
        {:else if hud.phase === 'error'}
          <span class="vi-hud-dot error" aria-hidden="true"></span>
        {:else}
          <span class="vi-hud-dot preview" aria-hidden="true"></span>
        {/if}

        <span class="vi-hud-pill-label">{pillStatusLabel}</span>
      </button>

      {#if hud.phase !== 'sent'}
        <div class="vi-hud-pill-actions">
          {#if hud.phase === 'recording'}
            <button
              type="button"
              class="vi-hud-stop-btn pill"
              aria-label="Stop recording and transcribe"
              title="Stop recording and transcribe"
              onclick={() => dispatchAction({ type: 'stop' })}
            >
              <span class="vi-hud-stop-sq" aria-hidden="true"></span>
              <span>Stop</span>
            </button>
          {/if}
          <button
            type="button"
            class="vi-hud-icon-btn"
            aria-label="Cancel"
            title="Cancel (Esc)"
            onclick={() => dispatchAction({ type: 'cancel' })}
          >
            <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round">
              <line x1="18" y1="6" x2="6" y2="18" />
              <line x1="6" y1="6" x2="18" y2="18" />
            </svg>
          </button>
        </div>
      {/if}
    </div>
  {:else if hud.phase === 'speaking'}
    <div class="vi-hud-card vi-hud-speaking-card" data-phase="speaking">
      <div class="vi-hud-top vi-hud-speaking-top">
        <div class="vi-hud-status vi-hud-speaking-ident">
          <span
            class="vi-hud-speaker-badge"
            data-live={!speechLingering}
            aria-hidden="true"
          >
            <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round">
              <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
              <path d="M15.54 8.46a5 5 0 0 1 0 7.07" />
              <path d="M19.07 4.93a10 10 0 0 1 0 14.14" />
            </svg>
          </span>
          <span class="vi-hud-speaker-name" title={hud.targetLabel || 'Agent'}>
            {hud.targetLabel || 'Agent'}
          </span>
        </div>

        <div class="vi-hud-top-actions">
          {#if !speechLingering}
            <button
              type="button"
              class="vi-hud-stop-playback-btn"
              aria-label="Stop agent speaking"
              title="Stop speaking"
              onclick={() => dispatchAction({ type: 'stop-playback' })}
            >
              <span class="vi-hud-stop-sq" aria-hidden="true"></span>
              <span>Stop</span>
            </button>
          {/if}
          <button
            type="button"
            class="vi-hud-open-btn"
            aria-label="Open message in VoxLoop"
            title="Open in VoxLoop"
            onclick={openSpeechMessage}
          >
            Open
          </button>
          <button
            type="button"
            class="vi-hud-icon-btn"
            aria-label="Dismiss caption"
            title="Dismiss caption (Esc)"
            onclick={dismissSpeechCaption}
          >
            <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round">
              <line x1="18" y1="6" x2="6" y2="18" />
              <line x1="6" y1="6" x2="18" y2="18" />
            </svg>
          </button>
        </div>
      </div>

      <div
        bind:this={captionBodyEl}
        class="vi-hud-caption-body"
        role="button"
        tabindex="0"
        title="Click to open in VoxLoop"
        onclick={openSpeechMessage}
        onkeydown={handleSpeechBodyKeydown}
        onwheel={() => {
          userScrolledCaption = true;
        }}
        ontouchmove={() => {
          userScrolledCaption = true;
        }}
      >
        <p class="vi-hud-caption-text">{hud.transcript}</p>
      </div>

      <div class="vi-hud-caption-progress" aria-hidden="true">
        <div
          class="vi-hud-caption-progress-fill"
          style="width: {speechProgressPct}%"
        ></div>
      </div>
    </div>
  {:else}
    <div class="vi-hud-card" data-phase={hud.phase}>
      <div class="vi-hud-top">
        <div class="vi-hud-status">
          {#if hud.phase === 'recording'}
            <span class="vi-hud-dot recording" aria-hidden="true"></span>
          {:else if hud.phase === 'transcribing' || hud.phase === 'sending'}
            <span class="vi-hud-spinner" aria-hidden="true"></span>
          {:else if hud.phase === 'sent'}
            <span class="vi-hud-check" aria-hidden="true">
              <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
                <polyline points="20 6 9 17 4 12" />
              </svg>
            </span>
          {:else if hud.phase === 'error'}
            <span class="vi-hud-dot error" aria-hidden="true"></span>
          {:else}
            <span class="vi-hud-dot preview" aria-hidden="true"></span>
          {/if}

          <span class="vi-hud-phase-label">{compactPhaseLabel}</span>

          {#if hud.phase === 'recording'}
            <span class="vi-hud-timer">{formatElapsed(hud.elapsedMs)}</span>
          {/if}
        </div>

        <div class="vi-hud-top-actions">
          {#if hud.targetLabel}
            <span class="vi-hud-target" title={`Target: ${hud.targetLabel}`}>
              → {hud.targetLabel}
            </span>
          {/if}

          {#if hud.phase !== 'sent'}
            <button
              type="button"
              class="vi-hud-icon-btn"
              aria-label="Expand to full window"
              title="Open full VoxLoop window"
              onclick={() => dispatchAction({ type: 'expand' })}
            >
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round">
                <polyline points="15 3 21 3 21 9" />
                <line x1="10" y1="14" x2="21" y2="3" />
                <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
              </svg>
            </button>
            <button
              type="button"
              class="vi-hud-icon-btn"
              aria-label="Cancel"
              title="Cancel (Esc)"
              onclick={() => dispatchAction({ type: 'cancel' })}
            >
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round">
                <line x1="18" y1="6" x2="6" y2="18" />
                <line x1="6" y1="6" x2="18" y2="18" />
              </svg>
            </button>
          {/if}
        </div>
      </div>

      <div class="vi-hud-body">
        {#if hud.phase === 'recording'}
          <div class="vi-hud-meter-well">
            <span class="vi-hud-wave compact" aria-hidden="true">
              {#each COMPACT_BAR_WEIGHTS as weight, idx}
                <i
                  style="height: {computeBarHeight(idx, weight, hud.micLevel, wavePhase, 4, 28)}px"
                ></i>
              {/each}
            </span>
            <button
              type="button"
              class="vi-hud-stop-btn"
              aria-label="Stop recording and transcribe"
              title="Stop recording and transcribe"
              onclick={() => dispatchAction({ type: 'stop' })}
            >
              <span class="vi-hud-stop-sq" aria-hidden="true"></span>
              <span>Stop</span>
            </button>
          </div>
        {:else if hud.phase === 'transcribing'}
          <div class="vi-hud-meter-well transcribing">
            <span class="vi-hud-shimmer" aria-hidden="true">
              <i></i><i></i><i></i><i></i><i></i>
            </span>
            <span class="vi-hud-well-note">Transcribing speech…</span>
          </div>
        {:else if hud.phase === 'preview'}
          <textarea
            class="vi-hud-textarea"
            rows="2"
            aria-label="Edit transcript before sending"
            placeholder="Edit transcript…"
            value={draftText}
            onfocus={handleTranscriptFocus}
            onblur={handleTranscriptBlur}
            oninput={handleTranscriptInput}
            onkeydown={handleTranscriptKeydown}
          ></textarea>
        {:else if hud.phase === 'sending' || hud.phase === 'sent'}
          <div class="vi-hud-summary-well" data-sent={hud.phase === 'sent'}>
            <span class="vi-hud-summary-text">
              {hud.transcript || (hud.phase === 'sent' ? 'Message delivered.' : 'Delivering message…')}
            </span>
          </div>
        {:else if hud.phase === 'error'}
          <div class="vi-hud-error-well" role="alert">
            <span>{hud.errorText || 'Recording failed.'}</span>
          </div>
        {:else}
          <div class="vi-hud-meter-well">
            <span class="vi-hud-well-note">Press Push-to-Talk to speak</span>
          </div>
        {/if}
      </div>

      {#if hud.phase === 'preview'}
        <div class="vi-hud-footer">
          <div class="vi-hud-countdown">
            {#if hud.countdownSec !== null && hud.countdownTotalSec > 0}
              <div class="vi-hud-track" aria-hidden="true">
                <div class="vi-hud-fill" style="width: {countdownPct}%"></div>
              </div>
              <span class="vi-hud-countdown-text">{hud.countdownSec.toFixed(1)}s</span>
            {:else if hud.countdownTotalSec > 0}
              <span class="vi-hud-countdown-text muted">Paused</span>
            {:else}
              <span class="vi-hud-countdown-text muted">Manual</span>
            {/if}
          </div>

          <div class="vi-hud-footer-actions">
            <button
              type="button"
              class="vi-hud-btn"
              onclick={() => dispatchAction({ type: 'cancel' })}
            >
              Cancel
            </button>
            <button
              type="button"
              class="vi-hud-btn primary"
              disabled={!canSendPreview}
              onclick={() => dispatchAction({ type: 'send' })}
            >
              Send now
            </button>
          </div>
        </div>
      {/if}
    </div>
  {/if}
</div>
