<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { AudioQueue } from '../lib/audio.svelte';
  import {
    buildSessionHistoryOptions,
    orderSessionOptions,
    reorderSessionList,
    type SessionHistoryOption,
  } from '../lib/conversation';
  import type { VoxLoopStore } from '../lib/store.svelte';
  import SessionThread from './SessionThread.svelte';

  let {
    store,
    audio,
    composer,
  }: {
    store: VoxLoopStore;
    audio: AudioQueue;
    composer?: Snippet;
  } = $props();

  const SPLIT_MEDIA_QUERY = '(min-width: 580px)';

  let isSplitLayout = $state(
    typeof window !== 'undefined' && typeof window.matchMedia === 'function'
      ? window.matchMedia(SPLIT_MEDIA_QUERY).matches
      : true,
  );
  let nowMs = $state(Date.now());
  let listEl = $state<HTMLDivElement | null>(null);

  interface DragState {
    peer: string;
    pointerId: number;
    fromIndex: number;
    targetIndex: number;
    slotMidpoints: number[];
  }

  let dragState = $state<DragState | null>(null);

  $effect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const mq = window.matchMedia(SPLIT_MEDIA_QUERY);
    isSplitLayout = mq.matches;
    const onChange = (ev: MediaQueryListEvent) => {
      isSplitLayout = ev.matches;
    };
    mq.addEventListener('change', onChange);
    return () => {
      mq.removeEventListener('change', onChange);
    };
  });

  $effect(() => {
    if (typeof window === 'undefined') return;
    const id = window.setInterval(() => {
      nowMs = Date.now();
    }, 30_000);
    return () => {
      window.clearInterval(id);
    };
  });

  const baseOptions = $derived(
    buildSessionHistoryOptions(
      store.sessions,
      store.messages,
      store.dispatches,
      store.sessionNicknames,
    ),
  );

  const orderedOptions = $derived(orderSessionOptions(baseOptions, store.sessionOrder));

  const displayOptions = $derived.by((): SessionHistoryOption[] => {
    if (!dragState) return orderedOptions;
    const { fromIndex, targetIndex } = dragState;
    if (
      fromIndex < 0 ||
      fromIndex >= orderedOptions.length ||
      targetIndex < 0 ||
      targetIndex >= orderedOptions.length ||
      fromIndex === targetIndex
    ) {
      return orderedOptions;
    }
    const next = [...orderedOptions];
    const [moved] = next.splice(fromIndex, 1);
    next.splice(targetIndex, 0, moved);
    return next;
  });

  // In split-pane mode (>= 580px), keep a session selected whenever sessions exist
  $effect(() => {
    if (!isSplitLayout) return;
    if (store.activeThreadPeer) return;
    if (orderedOptions.length === 0) return;

    const activeMsgPeer = store.activeMessage?.agent_peer;
    const preferred =
      activeMsgPeer && orderedOptions.some((o) => o.peer === activeMsgPeer)
        ? activeMsgPeer
        : orderedOptions[0].peer;
    store.selectChatSession(preferred);
  });

  function formatRelativeTime(iso: string | null, currentNowMs: number): string {
    if (!iso) return '';
    const ts = Date.parse(iso);
    if (Number.isNaN(ts)) return '';
    const diffSec = Math.max(0, Math.floor((currentNowMs - ts) / 1000));
    if (diffSec < 45) return 'now';
    if (diffSec < 3600) return `${Math.floor(diffSec / 60)}m`;
    if (diffSec < 86_400) return `${Math.floor(diffSec / 3600)}h`;
    if (diffSec < 604_800) return `${Math.floor(diffSec / 86_400)}d`;
    return new Date(ts).toLocaleDateString(undefined, {
      month: 'short',
      day: 'numeric',
    });
  }

  function commitReorder(fromIndex: number, toIndex: number): void {
    if (
      fromIndex === toIndex ||
      fromIndex < 0 ||
      fromIndex >= orderedOptions.length ||
      toIndex < 0 ||
      toIndex >= orderedOptions.length
    ) {
      return;
    }
    const visiblePeers = orderedOptions.map((o) => o.peer);
    const reorderedVisible = reorderSessionList(visiblePeers, fromIndex, toIndex);
    const visibleSet = new Set(reorderedVisible);
    const preservedOffscreen = store.sessionOrder.filter((p) => !visibleSet.has(p));
    void store.setSessionOrder([...reorderedVisible, ...preservedOffscreen]);
  }

  function handleGripPointerDown(ev: PointerEvent, peer: string): void {
    if (ev.pointerType === 'mouse' && ev.button !== 0) return;
    if (orderedOptions.length <= 1 || !listEl) return;

    const fromIndex = orderedOptions.findIndex((o) => o.peer === peer);
    if (fromIndex < 0) return;

    ev.preventDefault();
    ev.stopPropagation();

    const listRect = listEl.getBoundingClientRect();
    const scrollTop = listEl.scrollTop;
    const rowNodes = Array.from(listEl.querySelectorAll<HTMLElement>('[data-conv-row]'));
    const slotMidpoints = rowNodes.map((node) => {
      const rect = node.getBoundingClientRect();
      return rect.top - listRect.top + scrollTop + rect.height / 2;
    });

    if (slotMidpoints.length !== orderedOptions.length) return;

    const handle = ev.currentTarget as HTMLElement | null;
    try {
      handle?.setPointerCapture(ev.pointerId);
    } catch {
      // Ignore if pointer capture is unsupported
    }

    dragState = {
      peer,
      pointerId: ev.pointerId,
      fromIndex,
      targetIndex: fromIndex,
      slotMidpoints,
    };
  }

  function handleGripPointerMove(ev: PointerEvent): void {
    if (!dragState || ev.pointerId !== dragState.pointerId || !listEl) return;
    ev.preventDefault();

    const listRect = listEl.getBoundingClientRect();
    const edgeThreshold = 34;
    if (ev.clientY < listRect.top + edgeThreshold) {
      listEl.scrollTop = Math.max(0, listEl.scrollTop - 10);
    } else if (ev.clientY > listRect.bottom - edgeThreshold) {
      listEl.scrollTop = Math.min(
        listEl.scrollHeight - listEl.clientHeight,
        listEl.scrollTop + 10,
      );
    }

    const pointerContentY = ev.clientY - listRect.top + listEl.scrollTop;
    let bestIndex = dragState.targetIndex;
    let bestDist = Number.POSITIVE_INFINITY;
    for (let i = 0; i < dragState.slotMidpoints.length; i += 1) {
      const dist = Math.abs(pointerContentY - dragState.slotMidpoints[i]);
      if (dist < bestDist) {
        bestDist = dist;
        bestIndex = i;
      }
    }

    if (bestIndex !== dragState.targetIndex) {
      dragState = {
        ...dragState,
        targetIndex: bestIndex,
      };
    }
  }

  function finishDrag(ev: PointerEvent, commit: boolean): void {
    if (!dragState || ev.pointerId !== dragState.pointerId) return;
    const { fromIndex, targetIndex } = dragState;
    const handle = ev.currentTarget as HTMLElement | null;
    try {
      if (handle?.hasPointerCapture(ev.pointerId)) {
        handle.releasePointerCapture(ev.pointerId);
      }
    } catch {
      // Ignore release errors
    }
    dragState = null;
    if (commit && targetIndex !== fromIndex) {
      commitReorder(fromIndex, targetIndex);
    }
  }

  function handleRowKeydown(ev: KeyboardEvent, peer: string): void {
    if (!ev.altKey) return;
    const idx = orderedOptions.findIndex((o) => o.peer === peer);
    if (idx < 0) return;

    if (ev.key === 'ArrowUp' && idx > 0) {
      ev.preventDefault();
      commitReorder(idx, idx - 1);
    } else if (ev.key === 'ArrowDown' && idx < orderedOptions.length - 1) {
      ev.preventDefault();
      commitReorder(idx, idx + 1);
    }
  }

  const showSidebar = $derived(isSplitLayout || !store.activeThreadPeer);
  const showThreadPane = $derived(isSplitLayout || Boolean(store.activeThreadPeer));
</script>

<section
  class="vi-conv"
  data-split={isSplitLayout ? 'true' : 'false'}
  data-dragging={dragState ? 'true' : 'false'}
  aria-label="Conversations"
>
  {#if showSidebar}
    <aside class="vi-conv-sidebar" aria-label="Sessions list">
      <header class="vi-conv-sidebar-head">
        <div class="vi-conv-sidebar-title">
          <h2>Sessions</h2>
          <span class="vi-conv-count" aria-label={`${orderedOptions.length} sessions`}>
            {orderedOptions.length}
          </span>
        </div>
        <button
          type="button"
          class="vi-conv-refresh-btn"
          disabled={store.sessionsLoading || !store.canCompose}
          title="Refresh sessions"
          aria-label="Refresh sessions"
          onclick={() => void store.refreshSessions()}
        >
          <svg
            class:vi-conv-spin={store.sessionsLoading}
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
            <polyline points="23 4 23 10 17 10" />
            <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10" />
          </svg>
        </button>
      </header>

      <div class="vi-conv-list" bind:this={listEl} role="list" aria-label="Fixed-order agent sessions">
        {#if displayOptions.length === 0}
          <div class="vi-conv-sidebar-empty">
            <p>No active sessions yet.</p>
            <button
              type="button"
              class="vi-mini-btn"
              disabled={store.sessionsLoading || !store.canCompose}
              onclick={() => void store.refreshSessions()}
            >
              {store.sessionsLoading ? 'Checking…' : 'Refresh'}
            </button>
          </div>
        {:else}
          {#each displayOptions as opt, idx (opt.peer)}
            {@const isSelected = store.activeThreadPeer === opt.peer}
            {@const isDragged = dragState?.peer === opt.peer}
            {@const relTime = formatRelativeTime(opt.lastActivityAt, nowMs)}
            {@const previewText =
              opt.lastPreview ?? (opt.listening ? 'Listening' : 'No messages yet')}
            <div
              class="vi-conv-row"
              role="listitem"
              data-conv-row
              data-selected={isSelected ? 'true' : 'false'}
              data-dragging={isDragged ? 'true' : 'false'}
            >
              <button
                type="button"
                class="vi-conv-grip"
                disabled={orderedOptions.length <= 1}
                aria-label={`Drag to reorder ${opt.label}`}
                title="Drag to reorder (or Alt+↑/↓)"
                onpointerdown={(ev) => handleGripPointerDown(ev, opt.peer)}
                onpointermove={handleGripPointerMove}
                onpointerup={(ev) => finishDrag(ev, true)}
                onpointercancel={(ev) => finishDrag(ev, false)}
                onkeydown={(ev) => handleRowKeydown(ev, opt.peer)}
              >
                <svg width="10" height="14" viewBox="0 0 10 14" fill="currentColor" aria-hidden="true">
                  <circle cx="3" cy="2.5" r="1.2" />
                  <circle cx="7" cy="2.5" r="1.2" />
                  <circle cx="3" cy="7" r="1.2" />
                  <circle cx="7" cy="7" r="1.2" />
                  <circle cx="3" cy="11.5" r="1.2" />
                  <circle cx="7" cy="11.5" r="1.2" />
                </svg>
              </button>

              <button
                type="button"
                class="vi-conv-row-btn"
                aria-current={isSelected ? 'true' : undefined}
                onclick={() => store.selectChatSession(opt.peer)}
                onkeydown={(ev) => handleRowKeydown(ev, opt.peer)}
              >
                <span class="vi-conv-row-top">
                  <span
                    class="vi-session-dot"
                    data-listening={opt.listening}
                    title={opt.listening ? 'Listening' : 'Idle'}
                    aria-hidden="true"
                  ></span>
                  <span class="vi-conv-row-label" title={opt.label}>{opt.label}</span>
                  {#if relTime}
                    <span class="vi-conv-row-time">{relTime}</span>
                  {/if}
                </span>

                <span class="vi-conv-row-bottom">
                  <span
                    class="vi-conv-row-preview"
                    class:is-placeholder={!opt.lastPreview}
                    title={previewText}
                  >
                    {previewText}
                  </span>
                  {#if opt.waitingCount > 0}
                    <span
                      class="vi-conv-unread"
                      aria-label={`${opt.waitingCount} waiting`}
                    >
                      {opt.waitingCount}
                    </span>
                  {:else if opt.turnCount > 0}
                    <span
                      class="vi-conv-turns"
                      title={`${opt.turnCount} ${opt.turnCount === 1 ? 'message' : 'messages'}`}
                    >
                      {opt.turnCount}
                    </span>
                  {/if}
                </span>
              </button>

              {#if orderedOptions.length > 1 && !dragState}
                <div class="vi-conv-row-move">
                  <button
                    type="button"
                    class="vi-conv-move-btn"
                    disabled={idx === 0}
                    aria-label={`Move ${opt.label} up`}
                    title="Move up (Alt+↑)"
                    onclick={(ev) => {
                      ev.stopPropagation();
                      commitReorder(idx, idx - 1);
                    }}
                  >
                    <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <polyline points="18 15 12 9 6 15" />
                    </svg>
                  </button>
                  <button
                    type="button"
                    class="vi-conv-move-btn"
                    disabled={idx === orderedOptions.length - 1}
                    aria-label={`Move ${opt.label} down`}
                    title="Move down (Alt+↓)"
                    onclick={(ev) => {
                      ev.stopPropagation();
                      commitReorder(idx, idx + 1);
                    }}
                  >
                    <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <polyline points="6 9 12 15 18 9" />
                    </svg>
                  </button>
                </div>
              {/if}
            </div>
          {/each}
        {/if}
      </div>
    </aside>
  {/if}

  {#if showThreadPane}
    <div class="vi-conv-pane">
      {#if store.activeThreadPeer}
        <SessionThread
          {store}
          {audio}
          peer={store.activeThreadPeer}
          embedded={true}
          backLabel="Sessions"
          onBack={isSplitLayout ? undefined : () => store.selectChatSession(null)}
        />
      {:else}
        <div class="vi-conv-empty-pane">
          <div class="vi-empty-icon" aria-hidden="true">
            <svg
              width="20"
              height="20"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="1.9"
              stroke-linecap="round"
              stroke-linejoin="round"
            >
              <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
            </svg>
          </div>
          <h3>{orderedOptions.length === 0 ? 'No conversations yet' : 'Select a session'}</h3>
          <p>
            {#if orderedOptions.length === 0}
              Wait for an agent to check in, or hold to talk below to start a message.
            {:else}
              Choose a session from the list to view its thread and reply directly.
            {/if}
          </p>
        </div>
      {/if}
    </div>
  {/if}

  {#if composer}
    <div class="vi-conv-composer">
      {@render composer()}
    </div>
  {/if}
</section>
