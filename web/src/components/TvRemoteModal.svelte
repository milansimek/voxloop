<script lang="ts">
  import { onDestroy } from 'svelte';
  import { openUrlOnDevice, sendBrowserAction } from '../lib/api';
  import type { VoxLoopStore } from '../lib/store.svelte';
  import {
    COALESCE_INTERVAL_MS,
    CoalescedActionDispatcher,
    DEFAULT_TV_PICTURE_SETTINGS,
    HIGH_FREQ_ACTION_TIMEOUT_MS,
    PICTURE_DISPATCH_INTERVAL_MS,
    SCROLL_RAIL_SENSITIVITY,
    SCROLL_STEP_AMOUNT,
    TOUCHPAD_SCROLL_SENSITIVITY,
    TV_DISPLAY_PRESETS,
    ThrottledPictureDispatcher,
    TouchpadGestureTracker,
    clampTvPictureSettings,
    createDefaultTvPictureState,
    detectTvPicturePreset,
    getTvDisplayModeLabel,
    loadTvPictureState,
    normalizeScrollDelta,
    normalizeTvUrl,
    saveTvPictureState,
    type TvDisplayPreset,
    type TvPictureState,
  } from '../lib/tvTouchpad';
  import type {
    BrowserActionKind,
    BrowserActionRequest,
    TvPictureSettings,
  } from '../lib/types';

  let { store }: { store: VoxLoopStore } = $props();

  let urlInput = $state('');
  let urlError = $state<string | null>(null);
  let openingUrl = $state(false);
  let textInput = $state('');
  let sendingText = $state(false);
  let statusText = $state<string | null>(null);
  let statusTone = $state<'neutral' | 'ok' | 'error'>('neutral');

  let padEl = $state<HTMLDivElement | null>(null);
  let railEl = $state<HTMLDivElement | null>(null);
  let padActive = $state(false);
  let padTouchCount = $state(0);
  let padHalo = $state<{ x: number; y: number; visible: boolean }>({ x: 0, y: 0, visible: false });
  let tapRipple = $state<{ x: number; y: number; seq: number } | null>(null);
  let railDragging = $state(false);
  let railOffsetY = $state(0);

  let statusTimer: ReturnType<typeof setTimeout> | null = null;
  let rippleTimer: ReturnType<typeof setTimeout> | null = null;
  let tapSeq = 0;

  let railPointerId: number | null = null;
  let railLastY = 0;

  const targetDeviceId = $derived(store.selectedTvDeviceId ?? 'tv');
  const activeTv = $derived(store.selectedTvDevice);
  const activeTvName = $derived(activeTv?.label?.trim() || activeTv?.device_id || 'TV');
  const tvDevices = $derived(store.tvDevices);

  let picturePanelOpen = $state(false);
  let pictureState = $state<TvPictureState>(createDefaultTvPictureState());
  const activePictureLabel = $derived(getTvDisplayModeLabel(pictureState.mode));

  interface PictureSliderSpec {
    key: keyof TvPictureSettings;
    label: string;
    min: number;
    max: number;
    step: number;
    format: (value: number) => string;
  }

  const PICTURE_SLIDERS: readonly PictureSliderSpec[] = [
    {
      key: 'contrast',
      label: 'Contrast',
      min: 0.5,
      max: 1.5,
      step: 0.02,
      format: (v) => `${Math.round(v * 100)}%`,
    },
    {
      key: 'brightness',
      label: 'Brightness',
      min: -60,
      max: 60,
      step: 2,
      format: (v) => (v > 0 ? `+${v}` : `${v}`),
    },
    {
      key: 'saturation',
      label: 'Saturation',
      min: 0,
      max: 1.6,
      step: 0.05,
      format: (v) => `${Math.round(v * 100)}%`,
    },
    {
      key: 'warmth',
      label: 'Warmth',
      min: -50,
      max: 50,
      step: 2,
      format: (v) => (v === 0 ? 'Neutral' : v > 0 ? `Warm +${v}` : `Cool ${v}`),
    },
    {
      key: 'black_level',
      label: 'Black floor',
      min: 0,
      max: 40,
      step: 1,
      format: (v) => `${v}`,
    },
    {
      key: 'white_level',
      label: 'White ceiling',
      min: 200,
      max: 255,
      step: 1,
      format: (v) => `${v}`,
    },
  ];

  $effect(() => {
    pictureState = loadTvPictureState(targetDeviceId);
  });

  $effect(() => {
    if (typeof window === 'undefined') return;
    const onKeyDown = (ev: KeyboardEvent): void => {
      if (ev.key === 'Escape' && picturePanelOpen) {
        ev.preventDefault();
        ev.stopPropagation();
        picturePanelOpen = false;
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  });

  const tracker = new TouchpadGestureTracker();

  const pictureDispatcher = new ThrottledPictureDispatcher({
    intervalMs: PICTURE_DISPATCH_INTERVAL_MS,
    send: async (state) => {
      if (!store.canCompose) {
        flashStatus('Server offline', 'error');
        throw new Error('Server offline');
      }
      try {
        await sendBrowserAction(
          store.baseUrl,
          {
            action: 'display_mode',
            device: targetDeviceId,
            text: state.mode,
            picture: state.settings,
          },
          { timeoutMs: HIGH_FREQ_ACTION_TIMEOUT_MS },
        );
      } catch (err) {
        const isAbort = err instanceof Error && err.name === 'AbortError';
        flashStatus(
          isAbort ? 'TV request timed out' : err instanceof Error ? err.message : 'TV picture update failed',
          'error',
        );
        throw err;
      }
    },
  });

  const dispatcher = new CoalescedActionDispatcher({
    intervalMs: COALESCE_INTERVAL_MS,
    send: async (delta) => {
      const payload: BrowserActionRequest =
        delta.kind === 'pointer_move'
          ? {
              action: 'pointer_move',
              device: targetDeviceId,
              dx: delta.dx,
              dy: delta.dy,
            }
          : {
              action: 'scroll_by',
              device: targetDeviceId,
              dx: delta.dx,
              dy: delta.dy,
            };
      try {
        await sendBrowserAction(store.baseUrl, payload, {
          timeoutMs: HIGH_FREQ_ACTION_TIMEOUT_MS,
        });
      } catch (err) {
        const isAbort = err instanceof Error && err.name === 'AbortError';
        flashStatus(
          isAbort ? 'TV request timed out' : err instanceof Error ? err.message : 'TV action failed',
          'error',
        );
      }
    },
  });

  function flashStatus(text: string, tone: 'neutral' | 'ok' | 'error' = 'neutral'): void {
    statusText = text;
    statusTone = tone;
    if (statusTimer !== null) {
      clearTimeout(statusTimer);
    }
    statusTimer = setTimeout(() => {
      statusTimer = null;
      statusText = null;
    }, tone === 'error' ? 3200 : 1800);
  }

  function triggerHaptic(ms = 12): void {
    if (typeof navigator === 'undefined' || typeof navigator.vibrate !== 'function') return;
    try {
      navigator.vibrate(ms);
    } catch {
      // Ignore unsupported haptic environments
    }
  }

  function showTapRipple(x: number, y: number): void {
    tapSeq += 1;
    tapRipple = { x, y, seq: tapSeq };
    if (rippleTimer !== null) {
      clearTimeout(rippleTimer);
    }
    rippleTimer = setTimeout(() => {
      rippleTimer = null;
      tapRipple = null;
    }, 320);
  }

  async function fireAction(
    action: BrowserActionKind,
    extra?: Omit<BrowserActionRequest, 'action' | 'device'>,
    label?: string,
  ): Promise<boolean> {
    if (!store.canCompose) {
      flashStatus('Server offline', 'error');
      return false;
    }
    try {
      await sendBrowserAction(store.baseUrl, {
        action,
        device: targetDeviceId,
        ...extra,
      });
      if (label) {
        flashStatus(label, 'ok');
      }
      return true;
    } catch (err) {
      flashStatus(err instanceof Error ? err.message : 'Action failed', 'error');
      return false;
    }
  }

  function resetPadState(): void {
    tracker.reset();
    padTouchCount = 0;
    padActive = false;
    padHalo = { ...padHalo, visible: false };
  }

  function resetRailState(): void {
    railPointerId = null;
    railDragging = false;
    railOffsetY = 0;
  }

  function handleWindowBlur(): void {
    resetPadState();
    resetRailState();
  }

  function handleSelectTv(deviceId: string): void {
    dispatcher.clear();
    pictureDispatcher.clear();
    resetPadState();
    resetRailState();
    store.selectTvDevice(deviceId);
    const chosen = store.tvDevices.find((d) => d.device_id === deviceId);
    flashStatus(`Controlling ${chosen?.label?.trim() || deviceId}`, 'neutral');
  }

  function togglePicturePanel(): void {
    if (!picturePanelOpen) {
      resetPadState();
      resetRailState();
    }
    picturePanelOpen = !picturePanelOpen;
  }

  async function commitPictureState(nextState: TvPictureState, confirmLabel: string): Promise<void> {
    const deviceId = targetDeviceId;
    saveTvPictureState(deviceId, nextState);
    const ok = await pictureDispatcher.flushNow(nextState);
    if (ok) {
      flashStatus(confirmLabel, 'ok');
    }
  }

  async function handleSelectDisplayPreset(preset: TvDisplayPreset): Promise<void> {
    const nextState: TvPictureState = {
      mode: preset.id,
      settings: { ...preset.settings },
    };
    pictureState = nextState;
    triggerHaptic(8);
    await commitPictureState(nextState, `Picture: ${preset.label}`);
  }

  async function handleResetPicture(): Promise<void> {
    const nextState = createDefaultTvPictureState();
    pictureState = nextState;
    triggerHaptic(8);
    await commitPictureState(nextState, 'Picture: Standard');
  }

  function handleSliderInput(key: keyof TvPictureSettings, rawValue: string): void {
    const num = Number(rawValue);
    if (!Number.isFinite(num)) return;
    const settings = clampTvPictureSettings({
      ...pictureState.settings,
      [key]: num,
    });
    const nextState: TvPictureState = {
      mode: detectTvPicturePreset(settings),
      settings,
    };
    pictureState = nextState;
    saveTvPictureState(targetDeviceId, nextState);
    pictureDispatcher.schedule(nextState);
  }

  function handleSliderChange(key: keyof TvPictureSettings, rawValue: string): void {
    const num = Number(rawValue);
    const settings = Number.isFinite(num)
      ? clampTvPictureSettings({ ...pictureState.settings, [key]: num })
      : clampTvPictureSettings(pictureState.settings);
    const nextState: TvPictureState = {
      mode: detectTvPicturePreset(settings),
      settings,
    };
    pictureState = nextState;
    void commitPictureState(nextState, 'Picture applied');
  }

  function sliderPercent(spec: PictureSliderSpec, value: number): string {
    const pct = ((value - spec.min) / (spec.max - spec.min)) * 100;
    return `${Math.max(0, Math.min(100, pct)).toFixed(2)}%`;
  }

  function isSliderModified(key: keyof TvPictureSettings): boolean {
    return Math.abs(pictureState.settings[key] - DEFAULT_TV_PICTURE_SETTINGS[key]) > 0.005;
  }

  async function handleOpenUrl(ev: SubmitEvent): Promise<void> {
    ev.preventDefault();
    if (openingUrl) return;
    const result = normalizeTvUrl(urlInput);
    if (!result.ok) {
      urlError = result.error;
      return;
    }
    urlError = null;
    if (!store.canCompose) {
      urlError = 'Configure or connect to the server first.';
      return;
    }
    openingUrl = true;
    try {
      await openUrlOnDevice(store.baseUrl, {
        url: result.url,
        device: targetDeviceId,
      });
      urlInput = result.url;
      flashStatus(`Opened ${result.hostname}`, 'ok');
    } catch (err) {
      urlError = err instanceof Error ? err.message : 'Could not open URL on TV.';
    } finally {
      openingUrl = false;
    }
  }

  async function handleSendText(submit: boolean): Promise<void> {
    const value = textInput;
    if (!value.trim() && !submit) return;
    if (sendingText) return;
    sendingText = true;
    try {
      const ok = await fireAction(
        'input_text',
        { text: value, submit },
        submit ? 'Sent & submitted' : 'Text sent',
      );
      if (ok) {
        textInput = '';
      }
    } finally {
      sendingText = false;
    }
  }

  function handleTextFormSubmit(ev: SubmitEvent): void {
    ev.preventDefault();
    void handleSendText(true);
  }

  function padLocalCoords(ev: PointerEvent): { x: number; y: number; width: number; height: number } {
    const rect = padEl?.getBoundingClientRect();
    if (!rect || rect.width <= 0 || rect.height <= 0) {
      return { x: ev.clientX, y: ev.clientY, width: 300, height: 240 };
    }
    return {
      x: ev.clientX - rect.left,
      y: ev.clientY - rect.top,
      width: rect.width,
      height: rect.height,
    };
  }

  function handlePadPointerDown(ev: PointerEvent): void {
    if (ev.pointerType === 'mouse' && ev.button !== 0) return;
    ev.preventDefault();
    if (railPointerId !== null) {
      resetRailState();
    }
    try {
      padEl?.setPointerCapture(ev.pointerId);
    } catch {
      // Ignore if pointer capture is unsupported
    }
    const { x, y } = padLocalCoords(ev);
    tracker.pointerDown(ev.pointerId, ev.clientX, ev.clientY, performance.now());
    padActive = true;
    padTouchCount = tracker.activeCount;
    padHalo = { x, y, visible: true };
  }

  function handlePadPointerMove(ev: PointerEvent): void {
    if (tracker.activeCount === 0) return;
    ev.preventDefault();
    const { x, y, width, height } = padLocalCoords(ev);
    padHalo = { x, y, visible: true };
    const output = tracker.pointerMove(ev.pointerId, ev.clientX, ev.clientY, width, height);
    if (!output) return;
    if (output.kind === 'pointer_move') {
      dispatcher.enqueue('pointer_move', output.dx, output.dy);
    } else if (output.kind === 'scroll_by') {
      dispatcher.enqueue('scroll_by', output.dx, output.dy);
    }
  }

  function handlePadPointerUp(ev: PointerEvent): void {
    if (tracker.activeCount === 0) return;
    ev.preventDefault();
    try {
      if (padEl?.hasPointerCapture(ev.pointerId)) {
        padEl.releasePointerCapture(ev.pointerId);
      }
    } catch {
      // Ignore release errors
    }
    const { x, y } = padLocalCoords(ev);
    const output = tracker.pointerUp(ev.pointerId, ev.clientX, ev.clientY, performance.now());
    padTouchCount = tracker.activeCount;
    if (padTouchCount === 0) {
      padActive = false;
      padHalo = { ...padHalo, visible: false };
    }
    if (output?.kind === 'pointer_click') {
      triggerHaptic(12);
      showTapRipple(x, y);
      dispatcher.flushNow();
      void fireAction('pointer_click', undefined, 'Click');
    } else if (padTouchCount === 0) {
      dispatcher.flushNow();
    }
  }

  function handlePadPointerCancel(ev: PointerEvent): void {
    tracker.pointerCancel(ev.pointerId);
    padTouchCount = tracker.activeCount;
    if (padTouchCount === 0) {
      padActive = false;
      padHalo = { ...padHalo, visible: false };
    }
  }

  function handlePadWheel(ev: WheelEvent): void {
    ev.preventDefault();
    const rect = padEl?.getBoundingClientRect();
    const width = rect && rect.width > 0 ? rect.width : 300;
    const height = rect && rect.height > 0 ? rect.height : 240;
    // Direct scroll: wheel deltaY > 0 scrolls down (positive dy).
    const { dx, dy } = normalizeScrollDelta(ev.deltaX, ev.deltaY, width, height, TOUCHPAD_SCROLL_SENSITIVITY);
    dispatcher.enqueue('scroll_by', dx, dy);
  }

  function handlePadKeydown(ev: KeyboardEvent): void {
    if (ev.key === 'Enter' || ev.key === ' ') {
      ev.preventDefault();
      void fireAction('pointer_click', undefined, 'Click');
    }
  }

  function handleRailPointerDown(ev: PointerEvent): void {
    if (ev.pointerType === 'mouse' && ev.button !== 0) return;
    ev.preventDefault();
    if (tracker.activeCount > 0) {
      resetPadState();
    }
    try {
      railEl?.setPointerCapture(ev.pointerId);
    } catch {
      // Ignore capture errors
    }
    railPointerId = ev.pointerId;
    railLastY = ev.clientY;
    railDragging = true;
    railOffsetY = 0;
  }

  function handleRailPointerMove(ev: PointerEvent): void {
    if (railPointerId !== ev.pointerId) return;
    ev.preventDefault();
    const deltaY = ev.clientY - railLastY;
    railLastY = ev.clientY;
    const rect = railEl?.getBoundingClientRect();
    const height = rect && rect.height > 0 ? rect.height : 260;
    railOffsetY = Math.max(-32, Math.min(32, railOffsetY + deltaY * 0.45));
    const { dy } = normalizeScrollDelta(0, deltaY, 1, height, SCROLL_RAIL_SENSITIVITY);
    dispatcher.enqueue('scroll_by', 0, dy);
  }

  function endRailDrag(ev: PointerEvent): void {
    if (railPointerId !== ev.pointerId) return;
    try {
      if (railEl?.hasPointerCapture(ev.pointerId)) {
        railEl.releasePointerCapture(ev.pointerId);
      }
    } catch {
      // Ignore release errors
    }
    resetRailState();
    dispatcher.flushNow();
  }

  function handleRailWheel(ev: WheelEvent): void {
    ev.preventDefault();
    const rect = railEl?.getBoundingClientRect();
    const height = rect && rect.height > 0 ? rect.height : 260;
    const { dy } = normalizeScrollDelta(0, ev.deltaY, 1, height, SCROLL_RAIL_SENSITIVITY);
    dispatcher.enqueue('scroll_by', 0, dy);
  }

  onDestroy(() => {
    dispatcher.dispose();
    pictureDispatcher.dispose();
    tracker.reset();
    if (statusTimer !== null) clearTimeout(statusTimer);
    if (rippleTimer !== null) clearTimeout(rippleTimer);
  });
</script>

<svelte:window onblur={handleWindowBlur} />

<div
  class="vi-tv-backdrop"
  role="dialog"
  aria-modal="true"
  aria-label="TV Remote"
  tabindex="-1"
  onclick={(ev) => {
    if (ev.target === ev.currentTarget) {
      store.closeTvRemote();
    }
  }}
  onkeydown={(ev) => {
    if (ev.key === 'Escape') {
      if (picturePanelOpen) {
        ev.stopPropagation();
        picturePanelOpen = false;
      } else {
        store.closeTvRemote();
      }
    }
  }}
>
  <div class="vi-tv-modal">
    <header class="vi-tv-head">
      <div class="vi-tv-head-left">
        <div class="vi-tv-head-icon" aria-hidden="true">
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <rect x="2" y="4" width="20" height="13" rx="2" />
            <line x1="8" y1="21" x2="16" y2="21" />
            <line x1="12" y1="17" x2="12" y2="21" />
          </svg>
        </div>
        <div class="vi-tv-head-copy">
          <div class="vi-tv-title-row">
            <h2 class="vi-tv-title">TV Remote</h2>
            {#if tvDevices.length === 1 && activeTv}
              <span class="vi-tv-single-pill" title={activeTv.device_id}>
                <span class="vi-tv-dot" data-online={activeTv.online === true} aria-hidden="true"></span>
                <span>{activeTvName}</span>
              </span>
            {/if}
          </div>
          {#if statusText}
            <span class="vi-tv-status" data-tone={statusTone} role="status" aria-live="polite">
              {statusText}
            </span>
          {:else if activeTv && activeTv.online !== true}
            <span class="vi-tv-status" data-tone="error">
              {activeTvName} appears offline
            </span>
          {/if}
        </div>
      </div>

      <div class="vi-tv-head-actions">
        <button
          type="button"
          class="vi-tv-picture-toggle"
          data-open={picturePanelOpen}
          data-modified={pictureState.mode !== 'standard'}
          aria-expanded={picturePanelOpen}
          aria-controls="vi-tv-picture-panel"
          title="Adjust TV picture contrast, brightness, color, and RGB range"
          onclick={togglePicturePanel}
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <line x1="4" y1="6" x2="20" y2="6" />
            <circle cx="9" cy="6" r="2.2" fill="var(--vi-surface)" />
            <line x1="4" y1="12" x2="20" y2="12" />
            <circle cx="15" cy="12" r="2.2" fill="var(--vi-surface)" />
            <line x1="4" y1="18" x2="20" y2="18" />
            <circle cx="11" cy="18" r="2.2" fill="var(--vi-surface)" />
          </svg>
          <span>Picture</span>
          {#if pictureState.mode !== 'standard'}
            <span class="vi-tv-picture-badge">{activePictureLabel}</span>
          {/if}
        </button>

        <button
          type="button"
          class="vi-tv-close-btn"
          aria-label="Close TV Remote"
          title="Close (Esc)"
          onclick={() => store.closeTvRemote()}
        >
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <line x1="18" y1="6" x2="6" y2="18" />
            <line x1="6" y1="6" x2="18" y2="18" />
          </svg>
        </button>
      </div>
    </header>

    {#if tvDevices.length > 1}
      <div class="vi-tv-selector" role="radiogroup" aria-label="Target TV">
        {#each tvDevices as tv (tv.device_id)}
          {@const selected = tv.device_id === targetDeviceId}
          <button
            type="button"
            role="radio"
            aria-checked={selected}
            class="vi-tv-pill"
            data-selected={selected}
            title={tv.device_id}
            onclick={() => handleSelectTv(tv.device_id)}
          >
            <span class="vi-tv-dot" data-online={tv.online === true} aria-hidden="true"></span>
            <span>{tv.label?.trim() || tv.device_id}</span>
          </button>
        {/each}
      </div>
    {/if}

    {#if picturePanelOpen}
      <section
        id="vi-tv-picture-panel"
        class="vi-tv-picture-panel"
        aria-label="TV Picture settings"
      >
        <div class="vi-tv-pic-head">
          <div class="vi-tv-pic-copy">
            <h3 class="vi-tv-pic-title">TV Picture</h3>
            <p class="vi-tv-pic-sub">Live GPU color &amp; contrast filter on TV</p>
          </div>
          <div class="vi-tv-pic-head-actions">
            <button
              type="button"
              class="vi-tv-pic-head-btn"
              title="Reset all sliders to Standard"
              onclick={() => void handleResetPicture()}
            >
              Reset
            </button>
            <button
              type="button"
              class="vi-tv-pic-head-btn vi-tv-pic-done-btn"
              title="Return to touchpad (Esc)"
              onclick={() => {
                picturePanelOpen = false;
              }}
            >
              Done
            </button>
          </div>
        </div>

        <div class="vi-tv-pic-presets" role="radiogroup" aria-label="TV picture presets">
          {#each TV_DISPLAY_PRESETS as preset (preset.id)}
            {@const selected = pictureState.mode === preset.id}
            <button
              type="button"
              role="radio"
              aria-checked={selected}
              class="vi-tv-pic-preset"
              data-selected={selected}
              title={`${preset.label} — ${preset.description}`}
              onclick={() => void handleSelectDisplayPreset(preset)}
            >
              <span>{preset.label}</span>
            </button>
          {/each}
        </div>

        <div class="vi-tv-pic-sliders">
          {#each PICTURE_SLIDERS as spec (spec.key)}
            {@const val = pictureState.settings[spec.key]}
            {@const modified = isSliderModified(spec.key)}
            <div class="vi-tv-pic-slider-card">
              <div class="vi-tv-pic-slider-top">
                <label class="vi-tv-pic-slider-label" for={`vi-tv-pic-${spec.key}`}>
                  {spec.label}
                </label>
                <span class="vi-tv-pic-slider-val" data-modified={modified}>
                  {spec.format(val)}
                </span>
              </div>
              <input
                id={`vi-tv-pic-${spec.key}`}
                type="range"
                class="vi-tv-pic-range"
                min={spec.min}
                max={spec.max}
                step={spec.step}
                value={val}
                style:--pct={sliderPercent(spec, val)}
                oninput={(ev) => handleSliderInput(spec.key, ev.currentTarget.value)}
                onchange={(ev) => handleSliderChange(spec.key, ev.currentTarget.value)}
              />
            </div>
          {/each}
        </div>

        <div class="vi-tv-pic-foot">
          <div class="vi-tv-pic-mode-meta">
            <span class="vi-tv-pic-mode-pill" data-modified={pictureState.mode !== 'standard'}>
              {activePictureLabel}
            </span>
            <span class="vi-tv-pic-hint">Updates live on TV while dragging</span>
          </div>
          <button
            type="button"
            class="vi-tv-primary-btn vi-tv-pic-apply-btn"
            onclick={() => {
              triggerHaptic(8);
              void commitPictureState(pictureState, 'Picture applied');
            }}
          >
            Apply
          </button>
        </div>
      </section>
    {:else}
      <form class="vi-tv-url-form" onsubmit={handleOpenUrl} novalidate>
        <div class="vi-tv-input-row">
          <input
            type="url"
            class="vi-tv-input vi-tv-url-input"
            inputmode="url"
            autocomplete="url"
            autocapitalize="none"
            spellcheck="false"
            placeholder="https://example.com"
            aria-label="URL to open on TV"
            bind:value={urlInput}
            oninput={() => {
              if (urlError) urlError = null;
            }}
          />
          <button
            type="submit"
            class="vi-tv-primary-btn"
            disabled={openingUrl || !urlInput.trim()}
          >
            {openingUrl ? 'Opening…' : 'Open'}
          </button>
        </div>
        {#if urlError}
          <p class="vi-tv-inline-err" role="alert">{urlError}</p>
        {/if}
      </form>

      <div class="vi-tv-deck">
        <div
          bind:this={padEl}
          class="vi-tv-pad"
          data-active={padActive}
          data-multitouch={padTouchCount >= 2}
          role="button"
          tabindex="0"
          aria-label="TV pointer touchpad. Drag to move pointer, tap to click, two-finger drag to scroll."
          onpointerdown={handlePadPointerDown}
          onpointermove={handlePadPointerMove}
          onpointerup={handlePadPointerUp}
          onpointercancel={handlePadPointerCancel}
          onlostpointercapture={handlePadPointerCancel}
          onwheel={handlePadWheel}
          onkeydown={handlePadKeydown}
        >
          <div class="vi-tv-pad-dots" aria-hidden="true"></div>

          {#if padHalo.visible}
            <div
              class="vi-tv-pad-halo"
              style:left="{padHalo.x}px"
              style:top="{padHalo.y}px"
              aria-hidden="true"
            ></div>
          {/if}

          {#if tapRipple}
            {#key tapRipple.seq}
              <div
                class="vi-tv-pad-ripple"
                style:left="{tapRipple.x}px"
                style:top="{tapRipple.y}px"
                aria-hidden="true"
              ></div>
            {/key}
          {/if}

          <span class="vi-tv-pad-caption" aria-hidden="true">
            {#if padTouchCount >= 2}
              Scrolling page…
            {:else}
              Drag to move pointer · Tap to click · 2-finger drag to scroll
            {/if}
          </span>
        </div>

        <div class="vi-tv-rail" aria-label="One-handed scroll rail">
          <button
            type="button"
            class="vi-tv-rail-step"
            aria-label="Scroll up"
            title="Scroll up"
            onclick={() => {
              triggerHaptic(8);
              void fireAction('scroll_up', { amount: SCROLL_STEP_AMOUNT });
            }}
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <polyline points="18 15 12 9 6 15" />
            </svg>
          </button>

          <div
            bind:this={railEl}
            class="vi-tv-rail-track"
            data-dragging={railDragging}
            role="slider"
            aria-label="Drag vertically to scroll TV page"
            aria-orientation="vertical"
            aria-valuemin={-100}
            aria-valuemax={100}
            aria-valuenow={Math.round(railOffsetY)}
            tabindex="0"
            onpointerdown={handleRailPointerDown}
            onpointermove={handleRailPointerMove}
            onpointerup={endRailDrag}
            onpointercancel={endRailDrag}
            onlostpointercapture={endRailDrag}
            onwheel={handleRailWheel}
            onkeydown={(ev) => {
              if (ev.key === 'ArrowUp') {
                ev.preventDefault();
                void fireAction('scroll_up', { amount: SCROLL_STEP_AMOUNT });
              } else if (ev.key === 'ArrowDown') {
                ev.preventDefault();
                void fireAction('scroll_down', { amount: SCROLL_STEP_AMOUNT });
              }
            }}
          >
            <div
              class="vi-tv-rail-thumb"
              style:transform="translateY({railOffsetY}px)"
              aria-hidden="true"
            >
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <polyline points="8 7 12 3 16 7" />
                <line x1="12" y1="3" x2="12" y2="21" />
                <polyline points="8 17 12 21 16 17" />
              </svg>
            </div>
          </div>

          <button
            type="button"
            class="vi-tv-rail-step"
            aria-label="Scroll down"
            title="Scroll down"
            onclick={() => {
              triggerHaptic(8);
              void fireAction('scroll_down', { amount: SCROLL_STEP_AMOUNT });
            }}
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <polyline points="6 9 12 15 18 9" />
            </svg>
          </button>
        </div>
      </div>

      <div class="vi-tv-controls" role="group" aria-label="Quick browser controls">
        <button
          type="button"
          class="vi-tv-ctrl-btn"
          title="Back"
          onclick={() => void fireAction('back', undefined, 'Back')}
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <polyline points="15 18 9 12 15 6" />
          </svg>
          <span>Back</span>
        </button>

        <button
          type="button"
          class="vi-tv-ctrl-btn"
          title="Forward"
          onclick={() => void fireAction('forward', undefined, 'Forward')}
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <polyline points="9 18 15 12 9 6" />
          </svg>
          <span>Forward</span>
        </button>

        <button
          type="button"
          class="vi-tv-ctrl-btn"
          title="Reload page"
          onclick={() => void fireAction('reload', undefined, 'Reloaded')}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <polyline points="23 4 23 10 17 10" />
            <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10" />
          </svg>
          <span>Reload</span>
        </button>

        <button
          type="button"
          class="vi-tv-ctrl-btn"
          title="TV Home screen"
          onclick={() => void fireAction('home', undefined, 'Home')}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M3 10.5 12 3l9 7.5" />
            <path d="M5 9.5V20a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V9.5" />
          </svg>
          <span>Home</span>
        </button>

        <button
          type="button"
          class="vi-tv-ctrl-btn"
          title="Zoom out"
          onclick={() => void fireAction('zoom_out', undefined, 'Zoom −')}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="11" cy="11" r="8" />
            <line x1="21" y1="21" x2="16.65" y2="16.65" />
            <line x1="8" y1="11" x2="14" y2="11" />
          </svg>
          <span>Zoom −</span>
        </button>

        <button
          type="button"
          class="vi-tv-ctrl-btn vi-tv-ctrl-mono"
          title="Reset zoom to 100%"
          onclick={() => void fireAction('zoom_reset', undefined, 'Zoom 100%')}
        >
          <span>100%</span>
        </button>

        <button
          type="button"
          class="vi-tv-ctrl-btn"
          title="Zoom in"
          onclick={() => void fireAction('zoom_in', undefined, 'Zoom +')}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="11" cy="11" r="8" />
            <line x1="21" y1="21" x2="16.65" y2="16.65" />
            <line x1="11" y1="8" x2="11" y2="14" />
            <line x1="8" y1="11" x2="14" y2="11" />
          </svg>
          <span>Zoom +</span>
        </button>

        <button
          type="button"
          class="vi-tv-ctrl-btn"
          title="Scroll to top"
          onclick={() => void fireAction('scroll_top', undefined, 'Top')}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <line x1="5" y1="5" x2="19" y2="5" />
            <polyline points="7 14 12 9 17 14" />
            <line x1="12" y1="9" x2="12" y2="20" />
          </svg>
          <span>Top</span>
        </button>
      </div>

      <form class="vi-tv-text-form" onsubmit={handleTextFormSubmit}>
        <input
          type="text"
          class="vi-tv-input vi-tv-text-input"
          placeholder="Type text to TV…"
          aria-label="Type text to send to focused input on TV"
          bind:value={textInput}
        />
        <button
          type="button"
          class="vi-tv-sec-btn"
          disabled={sendingText || !textInput.trim()}
          onclick={() => void handleSendText(false)}
        >
          Send
        </button>
        <button
          type="submit"
          class="vi-tv-primary-btn"
          disabled={sendingText}
          title="Send text and press Enter"
        >
          ↵ Go
        </button>
      </form>
    {/if}
  </div>
</div>

<style>
  .vi-tv-backdrop {
    position: fixed;
    inset: 0;
    z-index: 190;
    background: rgba(10, 10, 14, 0.72);
    backdrop-filter: blur(4px);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 12px;
    overflow: hidden;
  }

  .vi-tv-modal {
    width: min(960px, 95vw);
    height: min(92vh, 920px);
    height: min(92dvh, 920px);
    max-height: 94vh;
    max-height: 94dvh;
    overflow-x: hidden;
    overflow-y: auto;
    overscroll-behavior: contain;
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 16px;
    border-radius: 16px;
    background: var(--vi-surface);
    color: var(--vi-ink);
    border: 1px solid var(--vi-border-strong);
    box-shadow: var(--vi-shadow-shell);
  }

  .vi-tv-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-shrink: 0;
    min-width: 0;
  }

  .vi-tv-head-left {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .vi-tv-head-icon {
    width: 36px;
    height: 36px;
    border-radius: 10px;
    background: var(--vi-well);
    border: 1px solid var(--vi-border);
    color: var(--vi-ink);
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }

  .vi-tv-head-copy {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .vi-tv-title-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    min-width: 0;
  }

  .vi-tv-title {
    margin: 0;
    font-size: 16px;
    font-weight: 650;
    line-height: 1.2;
    letter-spacing: -0.01em;
    color: var(--vi-ink);
  }

  .vi-tv-single-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 3px 9px;
    border-radius: 999px;
    background: var(--vi-well);
    border: 1px solid var(--vi-border);
    font-size: 12px;
    font-weight: 560;
    color: var(--vi-muted);
    max-width: 220px;
    min-width: 0;
  }

  .vi-tv-single-pill span:last-child {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .vi-tv-status {
    font-size: 12px;
    line-height: 1.3;
    color: var(--vi-muted);
  }

  .vi-tv-status[data-tone='ok'] {
    color: var(--vi-ok);
  }

  .vi-tv-status[data-tone='error'] {
    color: var(--vi-tx);
  }

  .vi-tv-head-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .vi-tv-picture-toggle {
    appearance: none;
    height: 36px;
    padding: 0 11px;
    border-radius: 10px;
    border: 1px solid var(--vi-border);
    background: var(--vi-well);
    color: var(--vi-ink);
    font-size: 13px;
    font-weight: 580;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
    white-space: nowrap;
    flex-shrink: 0;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-tv-picture-toggle svg {
    flex-shrink: 0;
    color: var(--vi-muted);
    transition: color 140ms ease;
  }

  .vi-tv-picture-toggle:hover {
    background: var(--vi-well-hover);
    border-color: var(--vi-border-strong);
  }

  .vi-tv-picture-toggle:hover svg {
    color: var(--vi-ink);
  }

  .vi-tv-picture-toggle[data-open='true'] {
    background: var(--vi-accent-soft);
    color: var(--vi-accent);
    border-color: color-mix(in srgb, var(--vi-accent) 42%, var(--vi-border));
  }

  .vi-tv-picture-toggle[data-open='true'] svg {
    color: var(--vi-accent);
  }

  .vi-tv-picture-badge {
    display: inline-flex;
    align-items: center;
    padding: 2px 6px;
    border-radius: 999px;
    background: var(--vi-accent-soft);
    color: var(--vi-accent);
    font-size: 11px;
    font-weight: 620;
    line-height: 1.2;
    font-variant-numeric: tabular-nums;
  }

  .vi-tv-picture-toggle[data-open='true'] .vi-tv-picture-badge {
    background: color-mix(in srgb, var(--vi-accent) 22%, var(--vi-surface));
  }

  .vi-tv-close-btn {
    appearance: none;
    width: 36px;
    height: 36px;
    border-radius: 10px;
    border: 1px solid var(--vi-border);
    background: var(--vi-well);
    color: var(--vi-muted);
    display: grid;
    place-items: center;
    cursor: pointer;
    flex-shrink: 0;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-tv-close-btn:hover {
    background: var(--vi-well-hover);
    color: var(--vi-ink);
  }

  .vi-tv-selector {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    flex-shrink: 0;
  }

  .vi-tv-pill {
    appearance: none;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 36px;
    padding: 6px 12px;
    border-radius: 999px;
    border: 1px solid var(--vi-border);
    background: var(--vi-well);
    color: var(--vi-muted);
    font-size: 13px;
    font-weight: 580;
    cursor: pointer;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-tv-pill:hover {
    background: var(--vi-well-hover);
    color: var(--vi-ink);
  }

  .vi-tv-pill[data-selected='true'] {
    background: var(--vi-accent-soft);
    color: var(--vi-accent);
    border-color: color-mix(in srgb, var(--vi-accent) 36%, var(--vi-border));
  }

  .vi-tv-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--vi-faint);
    flex-shrink: 0;
  }

  .vi-tv-dot[data-online='true'] {
    background: var(--vi-ok);
  }

  .vi-tv-url-form {
    display: flex;
    flex-direction: column;
    gap: 5px;
    flex-shrink: 0;
    min-width: 0;
  }

  .vi-tv-input-row,
  .vi-tv-text-form {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    flex-shrink: 0;
  }

  .vi-tv-input {
    flex: 1 1 0;
    min-width: 0;
    height: 44px;
    padding: 0 12px;
    border-radius: 10px;
    border: 1px solid var(--vi-border);
    background: var(--vi-well);
    color: var(--vi-ink);
    font-size: 14px;
    transition: border-color 140ms ease, background-color 140ms ease;
  }

  .vi-tv-url-input {
    font-family: var(--vi-mono);
    font-size: 13px;
  }

  .vi-tv-input::placeholder {
    color: var(--vi-faint);
  }

  .vi-tv-input:focus {
    background: var(--vi-surface);
    border-color: var(--vi-border-strong);
  }

  .vi-tv-primary-btn,
  .vi-tv-sec-btn {
    appearance: none;
    height: 44px;
    padding: 0 16px;
    border-radius: 10px;
    font-size: 14px;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
    flex-shrink: 0;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease, opacity 140ms ease;
  }

  .vi-tv-primary-btn {
    border: 1px solid transparent;
    background: var(--vi-accent);
    color: var(--vi-accent-ink);
  }

  .vi-tv-primary-btn:hover:not(:disabled) {
    background: var(--vi-accent-hover);
  }

  .vi-tv-sec-btn {
    border: 1px solid var(--vi-border);
    background: var(--vi-well);
    color: var(--vi-ink);
  }

  .vi-tv-sec-btn:hover:not(:disabled) {
    background: var(--vi-well-hover);
  }

  .vi-tv-primary-btn:disabled,
  .vi-tv-sec-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .vi-tv-inline-err {
    margin: 0;
    font-size: 12px;
    color: var(--vi-tx);
    padding: 0 2px;
  }

  /* Tactile Touchpad + One-Handed Scroll Rail */
  .vi-tv-deck {
    display: flex;
    align-items: stretch;
    gap: 10px;
    flex: 1 1 auto;
    min-height: 260px;
    min-width: 0;
    user-select: none;
    -webkit-user-select: none;
  }

  .vi-tv-pad {
    position: relative;
    flex: 1 1 auto;
    min-width: 0;
    border-radius: 14px;
    border: 1px solid var(--vi-border-strong);
    background: var(--vi-well);
    overflow: hidden;
    touch-action: none;
    cursor: crosshair;
    display: flex;
    align-items: flex-end;
    justify-content: center;
    padding: 12px 14px;
    transition: border-color 140ms ease, background-color 140ms ease;
  }

  .vi-tv-pad[data-active='true'] {
    border-color: color-mix(in srgb, var(--vi-accent) 48%, var(--vi-border-strong));
    background: color-mix(in srgb, var(--vi-accent) 4%, var(--vi-well));
  }

  .vi-tv-pad-dots {
    position: absolute;
    inset: 0;
    pointer-events: none;
    background-image: radial-gradient(
      circle,
      color-mix(in srgb, var(--vi-faint) 28%, transparent) 1px,
      transparent 1px
    );
    background-size: 18px 18px;
    background-position: 9px 9px;
  }

  .vi-tv-pad-halo {
    position: absolute;
    width: 44px;
    height: 44px;
    margin-left: -22px;
    margin-top: -22px;
    border-radius: 50%;
    background: color-mix(in srgb, var(--vi-accent) 22%, transparent);
    border: 1px solid color-mix(in srgb, var(--vi-accent) 45%, transparent);
    pointer-events: none;
  }

  .vi-tv-pad-ripple {
    position: absolute;
    width: 48px;
    height: 48px;
    margin-left: -24px;
    margin-top: -24px;
    border-radius: 50%;
    border: 2px solid var(--vi-accent);
    pointer-events: none;
    animation: vi-tv-tap-ring 300ms ease-out forwards;
  }

  @keyframes vi-tv-tap-ring {
    from {
      opacity: 0.9;
      transform: scale(0.35);
    }
    to {
      opacity: 0;
      transform: scale(1.25);
    }
  }

  .vi-tv-pad-caption {
    position: relative;
    z-index: 1;
    pointer-events: none;
    text-align: center;
    font-size: 12px;
    line-height: 1.3;
    color: var(--vi-faint);
    padding: 4px 10px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--vi-surface) 82%, transparent);
    max-width: 100%;
  }

  .vi-tv-rail {
    flex: 0 0 96px;
    width: 96px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    touch-action: none;
  }

  .vi-tv-rail-step {
    appearance: none;
    height: 46px;
    border-radius: 10px;
    border: 1px solid var(--vi-border);
    background: var(--vi-well);
    color: var(--vi-muted);
    display: grid;
    place-items: center;
    cursor: pointer;
    flex-shrink: 0;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-tv-rail-step:hover {
    background: var(--vi-well-hover);
    color: var(--vi-ink);
  }

  .vi-tv-rail-step:active {
    background: var(--vi-accent-soft);
    color: var(--vi-accent);
    border-color: color-mix(in srgb, var(--vi-accent) 36%, var(--vi-border));
  }

  .vi-tv-rail-track {
    flex: 1 1 0;
    min-height: 110px;
    border-radius: 12px;
    border: 1px solid var(--vi-border-strong);
    background: var(--vi-well);
    touch-action: none;
    cursor: ns-resize;
    display: flex;
    align-items: center;
    justify-content: center;
    overflow: hidden;
    transition: border-color 140ms ease, background-color 140ms ease;
  }

  .vi-tv-rail-track[data-dragging='true'] {
    border-color: color-mix(in srgb, var(--vi-accent) 48%, var(--vi-border-strong));
    background: color-mix(in srgb, var(--vi-accent) 6%, var(--vi-well));
  }

  .vi-tv-rail-thumb {
    width: 48px;
    height: 58px;
    border-radius: 10px;
    border: 1px solid var(--vi-border);
    background: var(--vi-surface);
    color: var(--vi-muted);
    display: grid;
    place-items: center;
    pointer-events: none;
    transition: transform 80ms ease-out, color 140ms ease;
  }

  .vi-tv-rail-track[data-dragging='true'] .vi-tv-rail-thumb {
    color: var(--vi-accent);
    border-color: color-mix(in srgb, var(--vi-accent) 40%, var(--vi-border));
    transition: none;
  }

  /* Quick Controls Row (4×2 uniform grid) */
  .vi-tv-controls {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 8px;
    flex-shrink: 0;
    min-width: 0;
  }

  .vi-tv-ctrl-btn {
    appearance: none;
    min-height: 46px;
    padding: 8px 10px;
    border-radius: 10px;
    border: 1px solid var(--vi-border);
    background: var(--vi-well);
    color: var(--vi-ink);
    font-size: 14px;
    font-weight: 580;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    cursor: pointer;
    white-space: nowrap;
    min-width: 0;
    overflow: hidden;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-tv-ctrl-btn span {
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .vi-tv-ctrl-btn:hover {
    background: var(--vi-well-hover);
    border-color: var(--vi-border-strong);
  }

  .vi-tv-ctrl-btn:active {
    background: var(--vi-accent-soft);
    color: var(--vi-accent);
    border-color: color-mix(in srgb, var(--vi-accent) 36%, var(--vi-border));
  }

  .vi-tv-ctrl-mono {
    font-family: var(--vi-mono);
    font-size: 14px;
    font-variant-numeric: tabular-nums;
  }

  .vi-tv-ctrl-btn svg {
    flex-shrink: 0;
    color: var(--vi-muted);
  }

  .vi-tv-ctrl-btn:active svg {
    color: var(--vi-accent);
  }

  /* Expandable TV Picture settings panel */
  .vi-tv-picture-panel {
    flex: 1 1 auto;
    min-height: 0;
    min-width: 0;
    overflow-y: auto;
    overflow-x: hidden;
    overscroll-behavior: contain;
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 14px;
    border-radius: 14px;
    border: 1px solid var(--vi-border-strong);
    background: var(--vi-well);
  }

  .vi-tv-pic-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    min-width: 0;
  }

  .vi-tv-pic-copy {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .vi-tv-pic-title {
    margin: 0;
    font-size: 15px;
    font-weight: 650;
    line-height: 1.25;
    letter-spacing: -0.01em;
    color: var(--vi-ink);
  }

  .vi-tv-pic-sub {
    margin: 0;
    font-size: 12px;
    line-height: 1.35;
    color: var(--vi-muted);
  }

  .vi-tv-pic-head-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .vi-tv-pic-head-btn {
    appearance: none;
    height: 34px;
    padding: 0 12px;
    border-radius: 9px;
    border: 1px solid var(--vi-border);
    background: var(--vi-surface);
    color: var(--vi-ink);
    font-size: 13px;
    font-weight: 580;
    cursor: pointer;
    white-space: nowrap;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-tv-pic-head-btn:hover {
    background: var(--vi-well-hover);
    border-color: var(--vi-border-strong);
  }

  .vi-tv-pic-done-btn {
    background: var(--vi-accent-soft);
    color: var(--vi-accent);
    border-color: color-mix(in srgb, var(--vi-accent) 36%, var(--vi-border));
  }

  .vi-tv-pic-done-btn:hover {
    background: color-mix(in srgb, var(--vi-accent) 22%, var(--vi-surface));
    border-color: color-mix(in srgb, var(--vi-accent) 48%, var(--vi-border));
  }

  .vi-tv-pic-presets {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 8px;
    flex-shrink: 0;
    min-width: 0;
  }

  .vi-tv-pic-preset {
    appearance: none;
    height: 38px;
    padding: 0 10px;
    border-radius: 999px;
    border: 1px solid var(--vi-border);
    background: var(--vi-surface);
    color: var(--vi-muted);
    font-size: 13px;
    font-weight: 580;
    font-variant-numeric: tabular-nums;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    white-space: nowrap;
    min-width: 0;
    overflow: hidden;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-tv-pic-preset span {
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .vi-tv-pic-preset:hover {
    background: var(--vi-well-hover);
    color: var(--vi-ink);
    border-color: var(--vi-border-strong);
  }

  .vi-tv-pic-preset[data-selected='true'] {
    background: var(--vi-accent-soft);
    color: var(--vi-accent);
    border-color: color-mix(in srgb, var(--vi-accent) 42%, var(--vi-border));
  }

  .vi-tv-pic-sliders {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px;
    min-width: 0;
  }

  .vi-tv-pic-slider-card {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 12px 13px;
    border-radius: 12px;
    border: 1px solid var(--vi-border);
    background: var(--vi-surface);
    min-width: 0;
  }

  .vi-tv-pic-slider-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    min-width: 0;
  }

  .vi-tv-pic-slider-label {
    font-size: 13px;
    font-weight: 590;
    color: var(--vi-ink);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .vi-tv-pic-slider-val {
    font-family: var(--vi-mono);
    font-size: 12px;
    font-weight: 560;
    font-variant-numeric: tabular-nums;
    color: var(--vi-muted);
    padding: 2px 7px;
    border-radius: 999px;
    background: var(--vi-well);
    white-space: nowrap;
    flex-shrink: 0;
  }

  .vi-tv-pic-slider-val[data-modified='true'] {
    background: var(--vi-accent-soft);
    color: var(--vi-accent);
  }

  .vi-tv-pic-range {
    appearance: none;
    -webkit-appearance: none;
    width: 100%;
    height: 6px;
    margin: 4px 0;
    border-radius: 999px;
    background: linear-gradient(
      to right,
      var(--vi-accent) 0%,
      var(--vi-accent) var(--pct, 50%),
      var(--vi-border-strong) var(--pct, 50%),
      var(--vi-border-strong) 100%
    );
    accent-color: var(--vi-accent);
    cursor: pointer;
    touch-action: pan-y;
  }

  .vi-tv-pic-range::-webkit-slider-runnable-track {
    height: 6px;
    border-radius: 999px;
    background: transparent;
  }

  .vi-tv-pic-range::-webkit-slider-thumb {
    appearance: none;
    -webkit-appearance: none;
    width: 18px;
    height: 18px;
    margin-top: -6px;
    border-radius: 50%;
    background: var(--vi-surface);
    border: 2px solid var(--vi-accent);
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.22);
    transition: transform 120ms ease, background-color 120ms ease;
  }

  .vi-tv-pic-range:hover::-webkit-slider-thumb {
    transform: scale(1.08);
  }

  .vi-tv-pic-range:active::-webkit-slider-thumb {
    transform: scale(1.14);
    background: var(--vi-accent);
  }

  .vi-tv-pic-range::-moz-range-track {
    height: 6px;
    border-radius: 999px;
    background: transparent;
  }

  .vi-tv-pic-range::-moz-range-thumb {
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: var(--vi-surface);
    border: 2px solid var(--vi-accent);
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.22);
    transition: transform 120ms ease, background-color 120ms ease;
  }

  .vi-tv-pic-range:hover::-moz-range-thumb {
    transform: scale(1.08);
  }

  .vi-tv-pic-range:active::-moz-range-thumb {
    transform: scale(1.14);
    background: var(--vi-accent);
  }

  .vi-tv-pic-foot {
    margin-top: auto;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    padding-top: 2px;
    min-width: 0;
  }

  .vi-tv-pic-mode-meta {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    min-width: 0;
  }

  .vi-tv-pic-mode-pill {
    display: inline-flex;
    align-items: center;
    padding: 4px 10px;
    border-radius: 999px;
    border: 1px solid var(--vi-border);
    background: var(--vi-surface);
    color: var(--vi-muted);
    font-size: 12px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  .vi-tv-pic-mode-pill[data-modified='true'] {
    background: var(--vi-accent-soft);
    color: var(--vi-accent);
    border-color: color-mix(in srgb, var(--vi-accent) 36%, var(--vi-border));
  }

  .vi-tv-pic-hint {
    font-size: 12px;
    color: var(--vi-faint);
  }

  .vi-tv-pic-apply-btn {
    height: 38px;
    padding: 0 18px;
  }

  @media (max-width: 559px) {
    .vi-tv-pic-sliders {
      grid-template-columns: minmax(0, 1fr);
    }
  }

  @media (max-height: 680px) {
    .vi-tv-backdrop {
      padding: 8px;
    }

    .vi-tv-modal {
      gap: 8px;
      padding: 12px 14px;
    }

    .vi-tv-controls {
      gap: 6px;
    }

    .vi-tv-ctrl-btn {
      min-height: 42px;
    }

    .vi-tv-picture-panel {
      gap: 10px;
      padding: 12px;
    }

    .vi-tv-pic-slider-card {
      padding: 10px 11px;
      gap: 8px;
    }
  }

  @media (max-width: 520px) {
    .vi-tv-backdrop {
      padding: 4px;
    }

    .vi-tv-modal {
      width: 98vw;
      height: 92vh;
      height: 92dvh;
      max-height: 94vh;
      max-height: 94dvh;
      border-radius: 14px;
      padding: 12px 10px max(12px, env(safe-area-inset-bottom, 12px));
      gap: 10px;
    }

    .vi-tv-head-actions {
      gap: 6px;
    }

    .vi-tv-picture-toggle {
      padding: 0 9px;
      gap: 5px;
      font-size: 12.5px;
    }

    .vi-tv-picture-panel {
      padding: 10px;
      gap: 10px;
    }

    .vi-tv-pic-presets {
      gap: 6px;
    }

    .vi-tv-pic-preset {
      height: 36px;
      padding: 0 6px;
      font-size: 12px;
    }

    .vi-tv-deck {
      gap: 8px;
    }

    .vi-tv-rail {
      flex: 0 0 72px;
      width: 72px;
      gap: 6px;
    }

    .vi-tv-rail-thumb {
      width: 42px;
      height: 52px;
    }

    .vi-tv-input-row,
    .vi-tv-text-form {
      gap: 6px;
    }

    .vi-tv-primary-btn,
    .vi-tv-sec-btn {
      padding: 0 12px;
    }

    .vi-tv-controls {
      gap: 6px;
    }

    .vi-tv-ctrl-btn {
      padding: 8px 6px;
      gap: 4px;
    }
  }

  @media (max-width: 400px) {
    .vi-tv-picture-toggle {
      padding: 0 8px;
      gap: 4px;
      font-size: 12px;
    }

    .vi-tv-picture-badge {
      padding: 1px 5px;
      font-size: 10.5px;
    }
  }

  @media (max-width: 460px) {
    .vi-tv-ctrl-btn svg {
      display: none;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .vi-tv-pad-ripple {
      animation: none;
      opacity: 0.6;
    }

    .vi-tv-rail-thumb {
      transition: none;
    }
  }
</style>
