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

  let visible = $state(false);
  let target = $state('');
  let by = $state<string | null>(null);
  let detail = $state<string | null>(null);
  let latestGeneration = 0;

  const secondaryLine = $derived.by(() => {
    const cleanTarget = target.trim();
    const cleanDetail = detail?.trim() ?? '';
    if (cleanTarget && cleanDetail) return `${cleanTarget} · ${cleanDetail}`;
    return cleanTarget || cleanDetail;
  });

  const byLabel = $derived(by?.trim() || null);

  function applyPayload(payload: ScreenshotNoticePayload | null | undefined): void {
    if (!payload || typeof payload !== 'object') return;
    if (typeof payload.generation === 'number') {
      if (payload.generation < latestGeneration) return;
      latestGeneration = payload.generation;
    }
    if (payload.visible) {
      target = typeof payload.target === 'string' ? payload.target : '';
      by = typeof payload.by === 'string' ? payload.by : null;
      detail = typeof payload.detail === 'string' ? payload.detail : null;
      visible = true;
    } else {
      visible = false;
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
  <div class="vi-shot-pill" class:visible role="status">
    <div class="vi-shot-badge" aria-hidden="true">
      <svg
        width="18"
        height="18"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2.1"
        stroke-linecap="round"
        stroke-linejoin="round"
      >
        <path d="M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3l-2.5-3z" />
        <circle cx="12" cy="13" r="3" />
      </svg>
      <span class="vi-shot-dot" class:pulsing={visible}></span>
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
</div>

<style>
  .vi-shot-root {
    width: 100vw;
    height: 100vh;
    padding: 4px;
    box-sizing: border-box;
    overflow: hidden;
    display: flex;
    align-items: center;
    justify-content: center;
    pointer-events: none;
    user-select: none;
    -webkit-user-select: none;
    background: transparent;
  }

  .vi-shot-pill {
    width: 100%;
    height: 100%;
    box-sizing: border-box;
    padding: 10px 16px;
    border-radius: 16px;
    border: 1px solid rgba(255, 255, 255, 0.18);
    background: rgba(18, 20, 26, 0.94);
    box-shadow:
      0 8px 24px rgba(0, 0, 0, 0.38),
      0 2px 6px rgba(0, 0, 0, 0.26);
    backdrop-filter: blur(18px) saturate(1.2);
    -webkit-backdrop-filter: blur(18px) saturate(1.2);
    display: flex;
    align-items: center;
    gap: 12px;
    overflow: hidden;
    pointer-events: none;
    opacity: 0;
    transform: translateY(-4px) scale(0.97);
    transition:
      opacity 220ms ease-in,
      transform 220ms ease-in;
    will-change: opacity, transform;
  }

  .vi-shot-pill.visible {
    opacity: 1;
    transform: translateY(0) scale(1);
    transition:
      opacity 180ms ease-out,
      transform 180ms ease-out;
  }

  .vi-shot-badge {
    position: relative;
    width: 36px;
    height: 36px;
    border-radius: 9999px;
    background: rgba(249, 115, 22, 0.22);
    color: #fb923c;
    display: flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .vi-shot-dot {
    position: absolute;
    top: 0;
    right: 0;
    width: 8px;
    height: 8px;
    border-radius: 9999px;
    background: #f97316;
    box-shadow: 0 0 0 2px rgba(18, 20, 26, 0.94);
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
    font-size: 13.5px;
    font-weight: 650;
    line-height: 1.25;
    letter-spacing: -0.01em;
    color: rgba(248, 250, 252, 0.98);
    white-space: nowrap;
    flex-shrink: 0;
  }

  .vi-shot-by {
    font-size: 11px;
    font-weight: 550;
    line-height: 1.2;
    padding: 2px 7px;
    border-radius: 9999px;
    background: rgba(255, 255, 255, 0.11);
    border: 1px solid rgba(255, 255, 255, 0.16);
    color: rgba(241, 245, 249, 0.94);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }

  .vi-shot-line2 {
    font-size: 12px;
    font-weight: 450;
    line-height: 1.25;
    color: rgba(203, 213, 225, 0.86);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  @keyframes vi-shot-pulse {
    0%,
    100% {
      opacity: 1;
      transform: scale(1);
    }
    50% {
      opacity: 0.45;
      transform: scale(0.82);
    }
  }
</style>
