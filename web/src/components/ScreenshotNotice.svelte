<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import { isTauri } from '../lib/tauri';

  interface ScreenshotNoticePayload {
    visible: boolean;
    target: string;
    by?: string | null;
    detail?: string | null;
    generation: number;
  }

  type NoticePhase = 'hidden' | 'entering' | 'exiting';

  let phase = $state<NoticePhase>('hidden');
  let animKey = $state(0);
  let target = $state('');
  let by = $state<string | null>(null);
  let detail = $state<string | null>(null);
  let latestGeneration = 0;
  let shownGeneration = 0;

  const secondaryLine = $derived.by(() => {
    const cleanTarget = target.trim();
    const cleanDetail = detail?.trim() ?? '';
    if (cleanTarget && cleanDetail) return `${cleanTarget} · ${cleanDetail}`;
    return cleanTarget || cleanDetail;
  });

  const byLabel = $derived(by?.trim() || null);

  function applyPayload(payload: ScreenshotNoticePayload | null | undefined): void {
    if (!payload || typeof payload !== 'object') return;
    const gen = typeof payload.generation === 'number' ? payload.generation : latestGeneration;
    if (gen < latestGeneration) return;
    latestGeneration = gen;

    if (payload.visible) {
      target = typeof payload.target === 'string' ? payload.target : '';
      by = typeof payload.by === 'string' ? payload.by : null;
      detail = typeof payload.detail === 'string' ? payload.detail : null;

      // Ignore the 120ms WebKitGTK wake-up re-emit for the already-animating notice,
      // while guaranteeing every new capture remounts the pill and replays fly-in cleanly.
      if (phase !== 'entering' || gen !== shownGeneration) {
        shownGeneration = gen;
        animKey += 1;
        phase = 'entering';
      }
      return;
    }

    // Play the exit glide only when hiding the currently shown notice.
    // A pre-show reset for a newer generation hides immediately so the old pill never flashes
    // while KWin repositions the overlay window.
    if (phase === 'entering' && gen === shownGeneration) {
      phase = 'exiting';
    } else if (gen !== shownGeneration) {
      phase = 'hidden';
    }
  }

  onMount(() => {
    if (typeof document !== 'undefined') {
      document.documentElement.dataset.overlay = 'true';
    }

    let unmounted = false;
    let unlisten: (() => void) | null = null;

    if (isTauri()) {
      void listen<ScreenshotNoticePayload>('voxloop:screenshot-notice', (ev) => {
        if (unmounted) return;
        applyPayload(ev.payload);
      })
        .then((fn) => {
          if (unmounted) {
            fn();
          } else {
            unlisten = fn;
          }
        })
        .catch(() => {
          // Ignore outside desktop shell or if event plugin is unavailable
        });

      void invoke<ScreenshotNoticePayload | null>('get_screenshot_notice_state')
        .then((initial) => {
          if (unmounted || !initial) return;
          applyPayload(initial);
        })
        .catch(() => {
          // Ignore outside desktop shell or if IPC is unavailable
        });
    }

    return () => {
      unmounted = true;
      try {
        unlisten?.();
      } catch {
        // Ignore cleanup errors
      }
    };
  });
</script>

<div class="vi-shot-root" aria-live="polite" aria-atomic="true">
  {#if phase !== 'hidden'}
    {#key animKey}
      <div
        class="vi-shot-pill"
        class:entering={phase === 'entering'}
        class:exiting={phase === 'exiting'}
        role="status"
      >
        <div class="vi-shot-badge" aria-hidden="true">
          <svg
            width="19"
            height="19"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2.2"
            stroke-linecap="round"
            stroke-linejoin="round"
          >
            <path d="M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3l-2.5-3z" />
            <circle cx="12" cy="13" r="3" />
          </svg>
          <span class="vi-shot-dot" class:pulsing={phase === 'entering'}></span>
        </div>

        <div class="vi-shot-text">
          <div class="vi-shot-line1">
            <span class="vi-shot-title">Screenshot captured</span>
            {#if byLabel}
              <span class="vi-shot-by">by {byLabel}</span>
            {/if}
          </div>
          {#if secondaryLine}
            <div class="vi-shot-line2">{secondaryLine}</div>
          {/if}
        </div>
      </div>
    {/key}
  {/if}
</div>

<style>
  .vi-shot-root {
    width: 100vw;
    height: 100vh;
    padding: 18px 22px 40px 22px;
    box-sizing: border-box;
    overflow: hidden;
    display: flex;
    align-items: flex-start;
    justify-content: center;
    pointer-events: none;
    user-select: none;
    -webkit-user-select: none;
    background: transparent;
  }

  .vi-shot-pill {
    width: 100%;
    height: 66px;
    box-sizing: border-box;
    padding: 11px 16px;
    border-radius: 16px;
    border: 1.5px solid rgba(255, 122, 61, 0.78);
    background: rgba(28, 34, 48, 0.97);
    box-shadow:
      0 12px 32px rgba(0, 0, 0, 0.48),
      0 0 22px rgba(255, 107, 43, 0.22);
    backdrop-filter: blur(18px) saturate(1.25);
    -webkit-backdrop-filter: blur(18px) saturate(1.25);
    display: flex;
    align-items: center;
    gap: 13px;
    overflow: hidden;
    pointer-events: none;
    will-change: opacity, transform;
  }

  .vi-shot-pill.entering {
    animation: vi-shot-fly-in 320ms cubic-bezier(0.16, 1, 0.3, 1) both;
  }

  .vi-shot-pill.exiting {
    animation: vi-shot-fly-out 240ms cubic-bezier(0.4, 0, 1, 1) both;
  }

  .vi-shot-badge {
    position: relative;
    width: 38px;
    height: 38px;
    border-radius: 9999px;
    background: #ff6b2b;
    color: #ffffff;
    box-shadow: 0 2px 10px rgba(255, 107, 43, 0.42);
    display: flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .vi-shot-dot {
    position: absolute;
    top: -1px;
    right: -1px;
    width: 9px;
    height: 9px;
    border-radius: 9999px;
    background: #fff7ed;
    box-shadow: 0 0 0 2px rgba(28, 34, 48, 0.97);
  }

  .vi-shot-dot.pulsing {
    animation: vi-shot-pulse 1.4s ease-in-out infinite;
  }

  .vi-shot-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 3px;
  }

  .vi-shot-line1 {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
  }

  .vi-shot-title {
    font-size: 14px;
    font-weight: 700;
    line-height: 1.22;
    letter-spacing: -0.01em;
    color: #ffffff;
    white-space: nowrap;
    flex-shrink: 0;
  }

  .vi-shot-by {
    font-size: 11px;
    font-weight: 600;
    line-height: 1.2;
    padding: 2px 8px;
    border-radius: 9999px;
    background: rgba(255, 107, 43, 0.18);
    border: 1px solid rgba(255, 122, 61, 0.42);
    color: #ffd4bd;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }

  .vi-shot-line2 {
    font-size: 12.5px;
    font-weight: 500;
    line-height: 1.24;
    color: #d4dce8;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  @keyframes vi-shot-fly-in {
    0% {
      opacity: 0;
      transform: translateY(24px) scale(0.96);
    }
    100% {
      opacity: 1;
      transform: translateY(0) scale(1);
    }
  }

  @keyframes vi-shot-fly-out {
    0% {
      opacity: 1;
      transform: translateY(0) scale(1);
    }
    100% {
      opacity: 0;
      transform: translateY(-8px) scale(0.97);
    }
  }

  @keyframes vi-shot-pulse {
    0%,
    100% {
      opacity: 1;
      transform: scale(1);
    }
    50% {
      opacity: 0.45;
      transform: scale(0.8);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .vi-shot-pill.entering {
      animation: vi-shot-fade-in 180ms ease-out both;
    }

    .vi-shot-pill.exiting {
      animation: vi-shot-fade-out 180ms ease-in both;
    }

    .vi-shot-dot.pulsing {
      animation: none;
    }
  }

  @keyframes vi-shot-fade-in {
    0% {
      opacity: 0;
    }
    100% {
      opacity: 1;
    }
  }

  @keyframes vi-shot-fade-out {
    0% {
      opacity: 1;
    }
    100% {
      opacity: 0;
    }
  }
</style>
