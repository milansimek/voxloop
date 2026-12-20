<script lang="ts">
  import type { VoxLoopStore } from '../lib/store.svelte';
  import {
    isTauriWindowMaximized,
    minimizeTauriWindow,
    startTauriWindowDrag,
    toggleMaximizeTauriWindow,
  } from '../lib/tauri';
  import type { ThemeMode } from '../lib/types';

  let { store }: { store: VoxLoopStore } = $props();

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

  <div class="vi-tools">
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
  }

  @media (max-width: 420px) {
    .vi-head {
      padding: 9px 8px;
      gap: 5px;
    }

    .vi-brand {
      gap: 5px;
    }

    .vi-mark {
      width: 24px;
      height: 24px;
    }

    .vi-title-row {
      gap: 4px;
    }

    .vi-title {
      font-size: 12.5px;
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
      padding: 3.5px 6px;
      font-size: 11px;
    }

    .vi-tools {
      gap: 3px;
    }

    .vi-win-controls {
      gap: 3px;
      margin-left: 1px;
    }

    .vi-speaker-label {
      display: none;
    }

    .vi-speaker-ico {
      display: block;
    }

    .vi-speaker-pill {
      padding: 4px 6px;
      gap: 3px;
    }

    .vi-pill-btn {
      font-size: 11px;
      padding: 3.5px 6px;
      gap: 4px;
    }

    .vi-icon-btn {
      width: 26px;
      height: 26px;
      border-radius: 7px;
    }
  }
</style>
