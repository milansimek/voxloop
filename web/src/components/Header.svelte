<script lang="ts">
  import type { VoxLoopStore } from '../lib/store.svelte';
  import {
    isTauriWindowMaximized,
    minimizeTauriWindow,
    startTauriWindowDrag,
    toggleMaximizeTauriWindow,
  } from '../lib/tauri';
  import type { ThemeMode } from '../lib/types';

  let {
    store,
    isAgentSpeaking = false,
    speakingAgentLabel = null,
    queuedAudioCount = 0,
    onStopPlayback,
  }: {
    store: VoxLoopStore;
    isAgentSpeaking?: boolean;
    speakingAgentLabel?: string | null;
    queuedAudioCount?: number;
    onStopPlayback?: () => void;
  } = $props();

  const isFloating = $derived(store.settings.windowMode === 'floating');
  let isMaximized = $state(false);

  $effect(() => {
    if (!store.desktopRuntime || !isFloating) {
      isMaximized = false;
      return;
    }

    let cancelled = false;
    const syncMaximized = async () => {
      const next = await isTauriWindowMaximized();
      if (!cancelled) {
        isMaximized = next;
      }
    };

    void syncMaximized();

    const onResize = () => {
      void syncMaximized();
    };
    window.addEventListener('resize', onResize);

    return () => {
      cancelled = true;
      window.removeEventListener('resize', onResize);
    };
  });

  const themeMeta = $derived.by((): { next: ThemeMode; label: string } => {
    switch (store.settings.theme) {
      case 'light':
        return { next: 'dark', label: 'Theme: Light (click for Dark)' };
      case 'dark':
        return { next: 'system', label: 'Theme: Dark (click for Auto)' };
      case 'system':
      default:
        return { next: 'light', label: 'Theme: Auto (click for Light)' };
    }
  });

  const keepScreenOnLabel = $derived(
    store.keepScreenOn
      ? 'Keep screen on: On (click to turn off)'
      : 'Keep screen on: Off (click to keep display awake)',
  );

  const cleanSpeakingAgentLabel = $derived(speakingAgentLabel?.trim() || null);

  const stopTtsAriaLabel = $derived.by(() => {
    const base = cleanSpeakingAgentLabel
      ? `Stop ${cleanSpeakingAgentLabel} speaking`
      : 'Stop speaking';
    return queuedAudioCount > 0 ? `${base} and clear ${queuedAudioCount} queued` : base;
  });

  const stopTtsTitle = $derived(`${stopTtsAriaLabel} (Esc)`);

  function cycleTheme() {
    store.updateSettings({ theme: themeMeta.next });
  }

  async function handleToggleMaximize() {
    if (!store.desktopRuntime || !isFloating) return;
    isMaximized = await toggleMaximizeTauriWindow();
  }

  function handleHeaderPointerDown(ev: PointerEvent) {
    if (!store.desktopRuntime || !isFloating || ev.button !== 0) return;
    const target = ev.target as HTMLElement | null;
    if (target?.closest('button, a, input, select, textarea, [data-no-drag]')) return;
    ev.preventDefault();
    void startTauriWindowDrag();
  }

  function handleHeaderDblClick(ev: MouseEvent) {
    if (!store.desktopRuntime || !isFloating || ev.button !== 0) return;
    const target = ev.target as HTMLElement | null;
    if (target?.closest('button, a, input, select, textarea, [data-no-drag]')) return;
    ev.preventDefault();
    void handleToggleMaximize();
  }

  const connLabel = $derived.by(() => {
    switch (store.connectionState) {
      case 'connected':
        return store.unreadCount === 0
          ? 'All caught up'
          : `${store.unreadCount} waiting`;
      case 'connecting':
        return 'Connecting…';
      case 'reconnecting':
        return 'Reconnecting…';
      case 'offline':
        return 'Offline';
    }
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<header
  class="vi-head"
  class:vi-head-draggable={store.desktopRuntime && isFloating}
  onpointerdown={handleHeaderPointerDown}
  ondblclick={handleHeaderDblClick}
>
  <div class="vi-brand">
    <div class="vi-mark" aria-hidden="true">
      <img src="./icon.svg" alt="" width="28" height="28" />
    </div>
    <div class="vi-brand-copy">
      <div class="vi-title-row">
        <span class="vi-title">VoxLoop</span>
        {#if store.unreadCount > 0}
          <span class="vi-count-badge" aria-label="{store.unreadCount} waiting messages">
            {store.unreadCount}
          </span>
        {/if}
      </div>
      <div class="vi-sub-row">
        <span class="vi-conn-dot" data-state={store.connectionState} aria-hidden="true"></span>
        <span>{connLabel}</span>
      </div>
    </div>
  </div>

  <div class="vi-head-center" data-no-drag>
    <div class="vi-view-switch" role="group" aria-label="View mode" data-no-drag>
      <button
        type="button"
        class="vi-view-btn"
        data-no-drag
        aria-pressed={!store.settingsOpen && store.viewMode === 'inbox'}
        title="Queue & Inbox view"
        onclick={() => store.setViewMode('inbox')}
      >
        <svg
          class="vi-view-ico"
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
          <polyline points="22 12 16 12 14 15 10 15 8 12 2 12" />
          <path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" />
        </svg>
        <span>Inbox</span>
      </button>
      <button
        type="button"
        class="vi-view-btn"
        data-no-drag
        aria-pressed={!store.settingsOpen && store.viewMode === 'chat'}
        title="Fixed-order Conversations view"
        onclick={() => store.setViewMode('chat')}
      >
        <svg
          class="vi-view-ico"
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
        <span>Chat</span>
      </button>
    </div>

    {#if store.hardPinnedSession && store.hardPinnedLabel}
      <button
        type="button"
        class="vi-hard-pin-pill"
        data-no-drag
        aria-label={`Unpin ${store.hardPinnedLabel}`}
        title="Pinned — all voice & messages go here. Click to unpin."
        onclick={() => store.unpinSession()}
      >
        <svg
          class="vi-hard-pin-ico"
          width="11"
          height="11"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2.2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M12 17v5" />
          <path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" />
        </svg>
        <span class="vi-hard-pin-text">Pinned: {store.hardPinnedLabel}</span>
        <span class="vi-hard-pin-x" aria-hidden="true">✕</span>
      </button>
    {/if}

    {#if store.viewMode === 'chat' && !store.settingsOpen}
      <div class="vi-follow-group" role="group" aria-label="Auto-follow chat" data-no-drag>
        <span class="vi-follow-caption" aria-hidden="true">Auto-follow</span>
        <div class="vi-follow-pills">
          <button
            type="button"
            class="vi-follow-btn"
            data-no-drag
            aria-pressed={store.settings.chatFollowOutgoing}
            aria-label="Auto-switch chat to sessions you message"
            title="Auto-switch chat to sessions you message (click to toggle)"
            onclick={() =>
              store.updateSettings({ chatFollowOutgoing: !store.settings.chatFollowOutgoing })}
          >
            <svg
              class="vi-follow-ico"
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
              <line x1="7" y1="17" x2="17" y2="7" />
              <polyline points="8 7 17 7 17 16" />
            </svg>
            <span class="vi-follow-label">Sent</span>
          </button>
          <button
            type="button"
            class="vi-follow-btn"
            data-no-drag
            aria-pressed={store.settings.chatFollowIncoming}
            aria-label="Auto-switch chat when an agent replies"
            title="Auto-switch chat when an agent replies (click to toggle)"
            onclick={() =>
              store.updateSettings({ chatFollowIncoming: !store.settings.chatFollowIncoming })}
          >
            <svg
              class="vi-follow-ico"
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
              <line x1="17" y1="7" x2="7" y2="17" />
              <polyline points="16 17 7 17 7 8" />
            </svg>
            <span class="vi-follow-label">Replies</span>
          </button>
        </div>
      </div>
    {/if}
  </div>

  <div class="vi-tools">
    {#if isAgentSpeaking}
      <button
        type="button"
        class="vi-pill-btn vi-stop-tts-pill"
        data-no-drag
        aria-label={stopTtsAriaLabel}
        title={stopTtsTitle}
        onclick={() => onStopPlayback?.()}
      >
        <svg
          class="vi-stop-tts-ico"
          width="10"
          height="10"
          viewBox="0 0 12 12"
          fill="currentColor"
          aria-hidden="true"
        >
          <rect x="2" y="2" width="8" height="8" rx="1.5" />
        </svg>
        {#if cleanSpeakingAgentLabel}
          <span class="vi-stop-tts-agent">{cleanSpeakingAgentLabel}</span>
          <span class="vi-stop-tts-sep" aria-hidden="true">·</span>
        {/if}
        <span class="vi-stop-tts-label">Stop</span>
        {#if queuedAudioCount > 0}
          <span class="vi-stop-tts-queue">+{queuedAudioCount}</span>
        {/if}
      </button>
    {/if}

    <button
      type="button"
      class="vi-pill-btn vi-speaker-pill"
      data-active={store.isActiveSpeaker}
      aria-pressed={store.isActiveSpeaker}
      title={store.isActiveSpeaker
        ? 'This device plays incoming voice messages'
        : 'Switch active audio playback to this device'}
      onclick={() => void store.toggleActiveSpeaker()}
    >
      <span class="vi-dot" aria-hidden="true"></span>
      <svg
        class="vi-speaker-ico"
        width="13"
        height="13"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2.1"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
        {#if store.isActiveSpeaker}
          <path d="M15.54 8.46a5 5 0 0 1 0 7.07" />
        {:else}
          <line x1="22" y1="9" x2="16" y2="15" />
          <line x1="16" y1="9" x2="22" y2="15" />
        {/if}
      </svg>
      <span class="vi-speaker-label">
        {#if store.isActiveSpeaker}
          Speaking<span class="vi-speaker-suffix">{' '}here</span>
        {:else}
          Silent
        {/if}
      </span>
    </button>

    <button
      type="button"
      class="vi-pill-btn"
      data-dnd={store.isDnd}
      aria-pressed={store.isDnd}
      title={store.isDnd ? 'Disable Do Not Disturb' : 'Mute automatic playback on this device'}
      onclick={() => void store.toggleDnd()}
    >
      DND
    </button>

    {#if store.tvDevices.length > 0}
      <button
        type="button"
        class="vi-icon-btn vi-tv-btn"
        data-no-drag
        aria-pressed={store.tvRemoteOpen}
        aria-label="Open TV Remote"
        title={store.selectedTvDevice
          ? `TV Remote (${store.selectedTvDevice.label || store.selectedTvDevice.device_id})`
          : 'TV Remote'}
        onclick={() => store.toggleTvRemote()}
      >
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <rect x="2" y="4" width="20" height="13" rx="2" />
          <line x1="8" y1="21" x2="16" y2="21" />
          <line x1="12" y1="17" x2="12" y2="21" />
        </svg>
      </button>
    {/if}

    <button
      type="button"
      class="vi-icon-btn vi-keep-awake-btn"
      data-no-drag
      aria-pressed={store.keepScreenOn}
      aria-label={keepScreenOnLabel}
      title={keepScreenOnLabel}
      onclick={() => store.toggleKeepScreenOn()}
    >
      <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <rect x="2" y="3" width="20" height="14" rx="2" />
        <line x1="8" y1="21" x2="16" y2="21" />
        <line x1="12" y1="17" x2="12" y2="21" />
        <path d="M12.7 6.2 9.5 10.4h2.5l-.7 3.4 3.2-4.2H12l.7-3.4Z" fill="currentColor" stroke="none" />
      </svg>
    </button>

    <button
      type="button"
      class="vi-icon-btn"
      data-theme-mode={store.settings.theme}
      aria-label={themeMeta.label}
      title={themeMeta.label}
      onclick={cycleTheme}
    >
      {#if store.settings.theme === 'light'}
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="4" />
          <line x1="12" y1="2" x2="12" y2="4" />
          <line x1="12" y1="20" x2="12" y2="22" />
          <line x1="4.93" y1="4.93" x2="6.34" y2="6.34" />
          <line x1="17.66" y1="17.66" x2="19.07" y2="19.07" />
          <line x1="2" y1="12" x2="4" y2="12" />
          <line x1="20" y1="12" x2="22" y2="12" />
          <line x1="6.34" y1="17.66" x2="4.93" y2="19.07" />
          <line x1="19.07" y1="4.93" x2="17.66" y2="6.34" />
        </svg>
      {:else if store.settings.theme === 'dark'}
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
        </svg>
      {:else}
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="9" />
          <path d="M12 3a9 9 0 0 1 0 18z" fill="currentColor" stroke="none" />
        </svg>
      {/if}
    </button>

    {#if store.desktopRuntime}
      <button
        type="button"
        class="vi-icon-btn"
        aria-label={isFloating ? 'Dock as tray popover' : 'Switch to floating window'}
        aria-pressed={isFloating}
        title={isFloating ? 'Dock as tray popover' : 'Switch to floating window'}
        onclick={() => void store.setWindowMode(isFloating ? 'popover' : 'floating')}
      >
        {#if isFloating}
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="3" y="4" width="18" height="16" rx="2" />
            <path d="M9 10l5 5" />
            <path d="M14 10v5H9" />
          </svg>
        {:else}
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M15 3h6v6" />
            <path d="M10 14L21 3" />
            <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
          </svg>
        {/if}
      </button>
    {/if}

    <button
      type="button"
      class="vi-icon-btn"
      aria-label="Settings"
      aria-pressed={store.settingsOpen}
      title="Settings"
      onclick={() => {
        const next = !store.settingsOpen;
        store.settingsOpen = next;
        if (next && store.desktopRuntime) {
          void store.refreshPttStatus();
        }
      }}
    >
      <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <circle cx="12" cy="12" r="3" />
        <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
      </svg>
    </button>

    {#if store.desktopRuntime && isFloating}
      <div class="vi-win-controls" data-no-drag>
        <button
          type="button"
          class="vi-icon-btn"
          data-no-drag
          aria-label="Minimize window"
          title="Minimize"
          onpointerdown={(ev) => ev.stopPropagation()}
          ondblclick={(ev) => ev.stopPropagation()}
          onclick={() => void minimizeTauriWindow()}
        >
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <line x1="6" y1="12" x2="18" y2="12" />
          </svg>
        </button>

        <button
          type="button"
          class="vi-icon-btn"
          data-no-drag
          aria-label={isMaximized ? 'Restore window' : 'Maximize window'}
          title={isMaximized ? 'Restore' : 'Maximize'}
          onpointerdown={(ev) => ev.stopPropagation()}
          ondblclick={(ev) => ev.stopPropagation()}
          onclick={() => void handleToggleMaximize()}
        >
          {#if isMaximized}
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <rect x="4" y="8" width="12" height="12" rx="2" />
              <path d="M8 8V6a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-2" />
            </svg>
          {:else}
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <rect x="5" y="5" width="14" height="14" rx="2" />
            </svg>
          {/if}
        </button>
      </div>
    {/if}
  </div>
</header>

<style>
  .vi-title {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .vi-sub-row {
    white-space: nowrap;
    min-width: 0;
  }

  .vi-sub-row > span:last-child {
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .vi-win-controls {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    margin-left: 2px;
    flex-shrink: 0;
  }

  .vi-head-center {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
    min-width: 0;
  }

  .vi-view-switch {
    display: inline-flex;
    align-items: center;
    padding: 2px;
    border-radius: 9px;
    background: var(--vi-well);
    border: 1px solid var(--vi-border);
    gap: 2px;
    flex-shrink: 0;
  }

  .vi-hard-pin-pill {
    appearance: none;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 4px 8px;
    border-radius: 999px;
    border: 1px solid color-mix(in srgb, var(--vi-amber) 42%, var(--vi-border));
    background: var(--vi-amber-soft);
    color: var(--vi-amber);
    font-size: 11px;
    font-weight: 620;
    line-height: 1.2;
    cursor: pointer;
    max-width: 170px;
    min-width: 0;
    white-space: nowrap;
    flex-shrink: 1;
    transition: background-color 140ms ease, border-color 140ms ease, color 140ms ease;
  }

  .vi-hard-pin-pill:hover {
    background: color-mix(in srgb, var(--vi-amber) 20%, var(--vi-surface));
    border-color: color-mix(in srgb, var(--vi-amber) 56%, var(--vi-border));
  }

  .vi-hard-pin-ico,
  .vi-hard-pin-x {
    flex-shrink: 0;
  }

  .vi-hard-pin-x {
    font-size: 10px;
    opacity: 0.85;
  }

  .vi-hard-pin-text {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .vi-follow-group {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .vi-follow-caption {
    display: none;
    font-size: 11px;
    font-weight: 560;
    color: var(--vi-faint);
    white-space: nowrap;
  }

  .vi-follow-pills {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }

  .vi-follow-btn {
    appearance: none;
    border: 1px solid var(--vi-border);
    background: var(--vi-well);
    color: var(--vi-muted);
    font-size: 11px;
    font-weight: 580;
    line-height: 1.2;
    padding: 4px 8px;
    border-radius: 999px;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    white-space: nowrap;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-follow-btn:hover {
    background: var(--vi-well-hover);
    color: var(--vi-ink);
  }

  .vi-follow-btn[aria-pressed='true'] {
    background: var(--vi-accent-soft);
    color: var(--vi-accent);
    border-color: color-mix(in srgb, var(--vi-accent) 34%, var(--vi-border));
  }

  .vi-follow-btn[aria-pressed='true']:hover {
    background: color-mix(in srgb, var(--vi-accent) 18%, var(--vi-surface));
    color: var(--vi-accent);
    border-color: color-mix(in srgb, var(--vi-accent) 46%, var(--vi-border));
  }

  .vi-follow-ico {
    flex-shrink: 0;
    opacity: 0.85;
  }

  .vi-follow-btn[aria-pressed='true'] .vi-follow-ico {
    opacity: 1;
  }

  .vi-view-btn {
    appearance: none;
    border: 1px solid transparent;
    background: transparent;
    color: var(--vi-muted);
    font-size: 11.5px;
    font-weight: 600;
    line-height: 1.2;
    padding: 4px 8px;
    border-radius: 6.5px;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    white-space: nowrap;
    transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
  }

  .vi-view-btn:hover:not([aria-pressed='true']) {
    color: var(--vi-ink);
  }

  .vi-view-btn[aria-pressed='true'] {
    background: var(--vi-surface);
    color: var(--vi-ink);
    border-color: var(--vi-border-strong);
  }

  .vi-view-ico {
    flex-shrink: 0;
    opacity: 0.85;
  }

  .vi-view-btn[aria-pressed='true'] .vi-view-ico {
    color: var(--vi-accent);
    opacity: 1;
  }

  .vi-speaker-ico {
    display: none;
    flex-shrink: 0;
  }

  .vi-stop-tts-pill {
    background: var(--vi-tx-soft);
    color: var(--vi-tx);
    border-color: color-mix(in srgb, var(--vi-tx) 32%, var(--vi-border));
    font-weight: 620;
    gap: 4px;
    flex-shrink: 0;
    min-width: 0;
  }

  .vi-stop-tts-pill:hover {
    background: color-mix(in srgb, var(--vi-tx) 20%, var(--vi-surface));
    color: var(--vi-tx);
    border-color: color-mix(in srgb, var(--vi-tx) 48%, var(--vi-border));
  }

  .vi-stop-tts-ico {
    flex-shrink: 0;
  }

  .vi-stop-tts-agent {
    max-width: 120px;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .vi-stop-tts-sep {
    flex-shrink: 0;
    opacity: 0.65;
  }

  .vi-stop-tts-label {
    flex-shrink: 0;
  }

  .vi-stop-tts-queue {
    font-size: 10px;
    font-weight: 650;
    font-variant-numeric: tabular-nums;
    opacity: 0.9;
    flex-shrink: 0;
  }

  @media (min-width: 521px) and (max-width: 767px) {
    :global(.vi-viewport[data-view-mode='inbox']) .vi-view-ico {
      display: none;
    }

    :global(.vi-viewport[data-view-mode='inbox']) .vi-view-btn {
      padding: 4px 7px;
      font-size: 11px;
    }

    :global(.vi-viewport[data-view-mode='inbox']) .vi-speaker-label {
      display: none;
    }

    :global(.vi-viewport[data-view-mode='inbox']) .vi-speaker-ico {
      display: block;
    }

    :global(.vi-viewport[data-view-mode='inbox']) .vi-speaker-pill {
      padding: 4px 6px;
      gap: 3px;
    }

    :global(.vi-viewport[data-view-mode='inbox']) .vi-pill-btn {
      padding: 4px 7px;
      font-size: 11px;
    }

    :global(.vi-viewport[data-view-mode='inbox']) .vi-tools {
      gap: 4px;
    }

    :global(.vi-viewport[data-view-mode='inbox']) .vi-icon-btn {
      width: 26px;
      height: 26px;
    }
  }

  @media (min-width: 580px) and (max-width: 740px) {
    .vi-follow-label {
      display: none;
    }

    .vi-follow-btn {
      padding: 4px 6px;
      gap: 0;
    }

    .vi-speaker-suffix {
      display: none;
    }

    .vi-stop-tts-agent {
      max-width: 96px;
    }
  }

  @media (max-width: 579px) {
    .vi-head {
      flex-wrap: wrap;
      row-gap: 6px;
    }

    .vi-brand {
      flex: 1 1 0;
      min-width: 0;
    }

    .vi-head-center {
      display: contents;
    }

    .vi-follow-group {
      order: 4;
      flex: 1 0 100%;
      justify-content: space-between;
      padding-top: 2px;
    }

    .vi-hard-pin-pill {
      order: 3;
      max-width: 100%;
    }

    .vi-follow-caption {
      display: inline;
    }

    .vi-follow-btn {
      padding: 3.5px 8px;
      font-size: 11px;
    }
  }

  @media (max-width: 560px) {
    .vi-view-ico {
      display: none;
    }

    .vi-view-btn {
      padding: 4px 7px;
      font-size: 11.5px;
    }
  }

  @media (max-width: 480px) {
    .vi-head {
      padding: 10px 10px;
      gap: 6px;
    }

    .vi-tools {
      gap: 4px;
    }

    .vi-win-controls {
      gap: 4px;
    }

    .vi-speaker-suffix {
      display: none;
    }

    .vi-stop-tts-agent {
      max-width: 72px;
    }
  }

  @media (max-width: 420px) {
    .vi-head {
      padding: 8px 7px;
      gap: 4px;
    }

    .vi-brand {
      gap: 4px;
    }

    .vi-mark {
      width: 22px;
      height: 22px;
    }

    .vi-title-row {
      gap: 4px;
    }

    .vi-title {
      font-size: 12px;
    }

    .vi-count-badge {
      min-width: 16px;
      height: 16px;
      padding: 0 4px;
      font-size: 10px;
    }

    .vi-sub-row {
      font-size: 10px;
      gap: 4px;
    }

    .vi-view-btn {
      padding: 3.5px 5.5px;
      font-size: 10.5px;
    }

    .vi-tools {
      gap: 2.5px;
    }

    .vi-win-controls {
      gap: 2.5px;
      margin-left: 1px;
    }

    .vi-speaker-label {
      display: none;
    }

    .vi-speaker-ico {
      display: block;
    }

    .vi-speaker-pill {
      padding: 3.5px 5px;
      gap: 2.5px;
    }

    .vi-stop-tts-pill {
      padding: 3.5px 6px;
      gap: 3px;
    }

    .vi-pill-btn {
      font-size: 10.5px;
      padding: 3.5px 5px;
      gap: 3px;
    }

    .vi-icon-btn {
      width: 24px;
      height: 24px;
      border-radius: 6.5px;
    }
  }

  @media (max-width: 390px) {
    .vi-head {
      padding: 8px 6px;
      gap: 3px;
    }

    .vi-mark {
      width: 20px;
      height: 20px;
    }

    .vi-view-btn {
      padding: 3px 5px;
      font-size: 10px;
    }

    .vi-tools {
      gap: 2px;
    }

    .vi-speaker-pill {
      padding: 3px 4.5px;
      gap: 2px;
    }

    .vi-stop-tts-pill {
      padding: 3px 5.5px;
      gap: 2.5px;
    }

    .vi-pill-btn {
      font-size: 10px;
      padding: 3px 4.5px;
      gap: 2.5px;
    }

    .vi-icon-btn {
      width: 22px;
      height: 22px;
      border-radius: 6px;
    }

    .vi-icon-btn :global(svg) {
      width: 13px;
      height: 13px;
    }
  }

  @media (max-width: 380px) {
    .vi-stop-tts-agent,
    .vi-stop-tts-sep {
      display: none;
    }
  }
</style>
