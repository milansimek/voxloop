<script module lang="ts">
  export interface ReorderRowRect {
    top: number;
    height: number;
    bottom: number;
  }

  export const DRAG_HYSTERESIS_RATIO = 0.15;
  export const LONG_PRESS_DELAY_MS = 280;
  export const LONG_PRESS_MOVE_TOLERANCE_PX = 8;
  export const EDGE_SCROLL_ZONE_PX = 56;
  export const EDGE_SCROLL_MAX_SPEED_PX_S = 520;
  export const SETTLE_DURATION_MS = 150;

  export function clampDragDeltaY(
    rawDeltaY: number,
    rects: readonly ReorderRowRect[],
    fromIndex: number,
  ): number {
    if (rects.length === 0 || fromIndex < 0 || fromIndex >= rects.length) return 0;
    const minDelta = rects[0].top - rects[fromIndex].top;
    const maxDelta = rects[rects.length - 1].bottom - rects[fromIndex].bottom;
    return Math.max(minDelta, Math.min(maxDelta, rawDeltaY));
  }

  export function computeLandingDeltaY(
    rects: readonly ReorderRowRect[],
    fromIndex: number,
    targetIndex: number,
  ): number {
    if (
      rects.length === 0 ||
      fromIndex < 0 ||
      fromIndex >= rects.length ||
      targetIndex < 0 ||
      targetIndex >= rects.length ||
      fromIndex === targetIndex
    ) {
      return 0;
    }
    if (fromIndex < targetIndex) {
      let sum = 0;
      for (let i = fromIndex + 1; i <= targetIndex; i += 1) {
        sum += rects[i].height;
      }
      return sum;
    }
    let sum = 0;
    for (let i = targetIndex; i < fromIndex; i += 1) {
      sum += rects[i].height;
    }
    return -sum;
  }

  export function computeTargetIndexWithHysteresis(
    rects: readonly ReorderRowRect[],
    fromIndex: number,
    currentTargetIndex: number,
    draggedCenterY: number,
    hysteresisRatio: number = DRAG_HYSTERESIS_RATIO,
  ): number {
    const count = rects.length;
    if (count <= 1 || fromIndex < 0 || fromIndex >= count) return fromIndex;

    const draggedRect = rects[fromIndex];
    const baseCenter = draggedRect.top + draggedRect.height / 2;
    let target = Math.max(0, Math.min(count - 1, currentTargetIndex));

    const slotCenter = (slot: number): number =>
      baseCenter + computeLandingDeltaY(rects, fromIndex, slot);

    while (target < count - 1) {
      const cCurr = slotCenter(target);
      const cNext = slotCenter(target + 1);
      const step = cNext - cCurr;
      const boundary = (cCurr + cNext) / 2;
      const deadzone = step * hysteresisRatio;
      if (draggedCenterY > boundary + deadzone) {
        target += 1;
      } else {
        break;
      }
    }

    while (target > 0) {
      const cPrev = slotCenter(target - 1);
      const cCurr = slotCenter(target);
      const step = cCurr - cPrev;
      const boundary = (cPrev + cCurr) / 2;
      const deadzone = step * hysteresisRatio;
      if (draggedCenterY < boundary - deadzone) {
        target -= 1;
      } else {
        break;
      }
    }

    return target;
  }

  export function computeSiblingShiftY(
    index: number,
    fromIndex: number,
    targetIndex: number,
    draggedHeight: number,
  ): number {
    if (index === fromIndex || fromIndex === targetIndex) return 0;
    if (fromIndex < targetIndex) {
      return index > fromIndex && index <= targetIndex ? -draggedHeight : 0;
    }
    return index >= targetIndex && index < fromIndex ? draggedHeight : 0;
  }

  export function computeEdgeScrollVelocity(
    clientY: number,
    listTop: number,
    listBottom: number,
    edgeZonePx: number = EDGE_SCROLL_ZONE_PX,
    maxSpeedPxPerSec: number = EDGE_SCROLL_MAX_SPEED_PX_S,
  ): number {
    const listHeight = listBottom - listTop;
    if (edgeZonePx <= 0 || maxSpeedPxPerSec <= 0 || listHeight <= 0) return 0;
    const effectiveZone = Math.min(edgeZonePx, listHeight / 3);
    if (effectiveZone <= 0) return 0;

    const topDist = clientY - listTop;
    if (topDist < effectiveZone) {
      const ratio = Math.max(0, Math.min(1, (effectiveZone - topDist) / effectiveZone));
      return -maxSpeedPxPerSec * ratio * (0.35 + 0.65 * ratio);
    }

    const bottomDist = listBottom - clientY;
    if (bottomDist < effectiveZone) {
      const ratio = Math.max(0, Math.min(1, (effectiveZone - bottomDist) / effectiveZone));
      return maxSpeedPxPerSec * ratio * (0.35 + 0.65 * ratio);
    }

    return 0;
  }
</script>

<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { AudioQueue } from '../lib/audio.svelte';
  import {
    buildSessionHistoryOptions,
    reorderSessionList,
    sortChatSessionOptions,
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
    phase: 'dragging' | 'settling';
    peer: string;
    pointerId: number;
    fromIndex: number;
    targetIndex: number;
    startClientY: number;
    lastClientY: number;
    startScrollTop: number;
    deltaY: number;
    settleDeltaY: number;
    draggedHeight: number;
    rects: ReorderRowRect[];
    snapshotPeers: string[];
    captureEl: HTMLElement | null;
    commitOnSettle: boolean;
  }

  interface PendingLongPress {
    peer: string;
    pointerId: number;
    startX: number;
    startY: number;
    currentY: number;
    rowEl: HTMLElement;
    timerId: number;
  }

  let dragState = $state<DragState | null>(null);
  let pendingLongPress: PendingLongPress | null = null;
  let settleTimerId: number | null = null;
  let autoScrollRafId: number | null = null;
  let autoScrollLastTs = 0;
  let suppressClick = false;
  let suppressClickTimerId: number | null = null;
  let lastScrolledPeer: string | null = null;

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

  const isCustomSort = $derived(store.chatSessionSortMode === 'custom');

  const orderedOptions = $derived(
    sortChatSessionOptions(baseOptions, store.chatSessionSortMode, store.sessionOrder),
  );

  const canReorder = $derived(isCustomSort && orderedOptions.length > 1);

  // Abort any in-progress drag or long-press if user switches out of Custom sort mode
  $effect(() => {
    if (!isCustomSort) {
      clearPendingLongPress();
      abortDragImmediately();
    }
  });

  // If the underlying list changes mid-drag (e.g. session arrives/leaves via SSE), abort cleanly
  $effect(() => {
    const currentPeers = orderedOptions.map((o) => o.peer);
    if (!dragState) return;
    const snap = dragState.snapshotPeers;
    if (
      currentPeers.length !== snap.length ||
      snap.some((peer, idx) => currentPeers[idx] !== peer)
    ) {
      abortDragImmediately();
    }
  });

  // Cleanup any active listeners/timers on unmount
  $effect(() => {
    return () => {
      clearPendingLongPress();
      abortDragImmediately();
      if (suppressClickTimerId !== null) {
        window.clearTimeout(suppressClickTimerId);
        suppressClickTimerId = null;
      }
    };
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

  // Smoothly scroll the active sidebar row into view when activePeer changes outside the viewport
  $effect(() => {
    const activePeer = store.activeThreadPeer;
    const container = listEl;
    const optionsCount = orderedOptions.length;
    if (!activePeer || !container || optionsCount === 0 || dragState) {
      if (!activePeer) {
        lastScrolledPeer = null;
      }
      return;
    }
    if (activePeer === lastScrolledPeer) return;
    const activeRow = container.querySelector<HTMLElement>(
      '[data-conv-row][data-selected="true"]',
    );
    if (!activeRow) return;
    lastScrolledPeer = activePeer;

    const listRect = container.getBoundingClientRect();
    const rowRect = activeRow.getBoundingClientRect();
    const isOutside = rowRect.top < listRect.top || rowRect.bottom > listRect.bottom;
    if (isOutside && typeof activeRow.scrollIntoView === 'function') {
      activeRow.scrollIntoView({
        block: 'nearest',
        behavior: prefersReducedMotion() ? 'auto' : 'smooth',
      });
    }
  });

  function prefersReducedMotion(): boolean {
    return (
      typeof window !== 'undefined' &&
      typeof window.matchMedia === 'function' &&
      window.matchMedia('(prefers-reduced-motion: reduce)').matches
    );
  }

  function triggerHaptic(durationMs: number): void {
    try {
      if (typeof navigator !== 'undefined' && typeof navigator.vibrate === 'function') {
        navigator.vibrate(durationMs);
      }
    } catch {
      // Ignore unsupported or blocked vibration calls
    }
  }

  function armClickSuppression(): void {
    suppressClick = true;
    if (suppressClickTimerId !== null) {
      window.clearTimeout(suppressClickTimerId);
      suppressClickTimerId = null;
    }
  }

  function releaseClickSuppressionSoon(): void {
    if (!suppressClick) return;
    if (suppressClickTimerId !== null) {
      window.clearTimeout(suppressClickTimerId);
    }
    suppressClickTimerId = window.setTimeout(() => {
      suppressClick = false;
      suppressClickTimerId = null;
    }, 120);
  }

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
      !isCustomSort ||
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

  function releasePointerCaptureSafely(el: HTMLElement | null, pointerId: number): void {
    if (!el) return;
    try {
      if (el.hasPointerCapture(pointerId)) {
        el.releasePointerCapture(pointerId);
      }
    } catch {
      // Ignore release errors
    }
  }

  function stopAutoScroll(): void {
    if (autoScrollRafId !== null) {
      window.cancelAnimationFrame(autoScrollRafId);
      autoScrollRafId = null;
    }
    autoScrollLastTs = 0;
  }

  function detachDragWindowListeners(): void {
    if (typeof window === 'undefined') return;
    window.removeEventListener('pointermove', onWindowDragPointerMove);
    window.removeEventListener('pointerup', onWindowDragPointerUp);
    window.removeEventListener('pointercancel', onWindowDragPointerCancel);
    window.removeEventListener('keydown', onWindowDragKeydown);
    window.removeEventListener('touchmove', onWindowDragTouchMove);
  }

  function detachLongPressListeners(): void {
    if (typeof window === 'undefined') return;
    window.removeEventListener('pointermove', onLongPressPointerMove);
    window.removeEventListener('pointerup', onLongPressPointerEnd);
    window.removeEventListener('pointercancel', onLongPressPointerEnd);
    listEl?.removeEventListener('scroll', onLongPressListScroll);
  }

  function clearPendingLongPress(): void {
    if (!pendingLongPress) return;
    window.clearTimeout(pendingLongPress.timerId);
    pendingLongPress = null;
    detachLongPressListeners();
  }

  function abortDragImmediately(): void {
    if (settleTimerId !== null) {
      window.clearTimeout(settleTimerId);
      settleTimerId = null;
    }
    stopAutoScroll();
    detachDragWindowListeners();
    if (dragState) {
      releasePointerCaptureSafely(dragState.captureEl, dragState.pointerId);
      dragState = null;
    }
    releaseClickSuppressionSoon();
  }

  function updateDragFromClientY(clientY: number): void {
    if (!dragState || dragState.phase !== 'dragging' || !listEl) return;

    const scrollDelta = listEl.scrollTop - dragState.startScrollTop;
    const rawDeltaY = clientY - dragState.startClientY + scrollDelta;
    const deltaY = clampDragDeltaY(rawDeltaY, dragState.rects, dragState.fromIndex);
    const draggedRect = dragState.rects[dragState.fromIndex];
    const draggedCenterY = draggedRect.top + draggedRect.height / 2 + deltaY;
    const nextTarget = computeTargetIndexWithHysteresis(
      dragState.rects,
      dragState.fromIndex,
      dragState.targetIndex,
      draggedCenterY,
    );

    if (nextTarget !== dragState.targetIndex) {
      triggerHaptic(6);
    }

    if (
      deltaY !== dragState.deltaY ||
      nextTarget !== dragState.targetIndex ||
      clientY !== dragState.lastClientY
    ) {
      dragState = {
        ...dragState,
        lastClientY: clientY,
        deltaY,
        targetIndex: nextTarget,
      };
    }
  }

  function stepAutoScroll(timestamp: number): void {
    if (!dragState || dragState.phase !== 'dragging' || !listEl) {
      stopAutoScroll();
      return;
    }

    if (autoScrollLastTs === 0) {
      autoScrollLastTs = timestamp;
    }
    const dtMs = Math.min(48, Math.max(4, timestamp - autoScrollLastTs));
    autoScrollLastTs = timestamp;

    const listRect = listEl.getBoundingClientRect();
    const velocityPxPerSec = computeEdgeScrollVelocity(
      dragState.lastClientY,
      listRect.top,
      listRect.bottom,
    );

    if (velocityPxPerSec !== 0) {
      const maxScroll = Math.max(0, listEl.scrollHeight - listEl.clientHeight);
      if (maxScroll > 0) {
        const nextScrollTop = Math.max(
          0,
          Math.min(maxScroll, listEl.scrollTop + (velocityPxPerSec * dtMs) / 1000),
        );
        if (nextScrollTop !== listEl.scrollTop) {
          listEl.scrollTop = nextScrollTop;
          updateDragFromClientY(dragState.lastClientY);
        }
      }
    }

    autoScrollRafId = window.requestAnimationFrame(stepAutoScroll);
  }

  function startDragSession(
    peer: string,
    pointerId: number,
    clientY: number,
    captureEl: HTMLElement | null,
  ): boolean {
    if (dragState || orderedOptions.length <= 1 || !listEl) return false;
    const fromIndex = orderedOptions.findIndex((o) => o.peer === peer);
    if (fromIndex < 0) return false;

    const listRect = listEl.getBoundingClientRect();
    const startScrollTop = listEl.scrollTop;
    const rowNodes = Array.from(listEl.querySelectorAll<HTMLElement>('[data-conv-row]'));
    if (rowNodes.length !== orderedOptions.length) return false;

    const rects: ReorderRowRect[] = rowNodes.map((node) => {
      const r = node.getBoundingClientRect();
      const top = r.top - listRect.top + startScrollTop;
      return {
        top,
        height: r.height,
        bottom: top + r.height,
      };
    });

    try {
      captureEl?.setPointerCapture(pointerId);
    } catch {
      // Ignore if pointer capture is unsupported or pointer already ended
    }

    armClickSuppression();
    triggerHaptic(12);

    dragState = {
      phase: 'dragging',
      peer,
      pointerId,
      fromIndex,
      targetIndex: fromIndex,
      startClientY: clientY,
      lastClientY: clientY,
      startScrollTop,
      deltaY: 0,
      settleDeltaY: 0,
      draggedHeight: rects[fromIndex].height,
      rects,
      snapshotPeers: orderedOptions.map((o) => o.peer),
      captureEl,
      commitOnSettle: false,
    };

    window.addEventListener('pointermove', onWindowDragPointerMove);
    window.addEventListener('pointerup', onWindowDragPointerUp);
    window.addEventListener('pointercancel', onWindowDragPointerCancel);
    window.addEventListener('keydown', onWindowDragKeydown);
    window.addEventListener('touchmove', onWindowDragTouchMove, { passive: false });

    autoScrollLastTs = 0;
    autoScrollRafId = window.requestAnimationFrame(stepAutoScroll);
    return true;
  }

  function finalizeSettle(): void {
    if (settleTimerId !== null) {
      window.clearTimeout(settleTimerId);
      settleTimerId = null;
    }
    const finished = dragState;
    if (!finished) return;
    const { fromIndex, targetIndex, commitOnSettle } = finished;
    // Clear dragState and commit new order in the same synchronous tick (zero snap/jump)
    dragState = null;
    if (commitOnSettle && targetIndex !== fromIndex) {
      commitReorder(fromIndex, targetIndex);
    }
  }

  function endDrag(commit: boolean): void {
    if (!dragState || dragState.phase !== 'dragging') return;
    stopAutoScroll();
    detachDragWindowListeners();
    releasePointerCaptureSafely(dragState.captureEl, dragState.pointerId);
    releaseClickSuppressionSoon();

    const finalTarget = commit ? dragState.targetIndex : dragState.fromIndex;
    const settleDeltaY = commit
      ? computeLandingDeltaY(dragState.rects, dragState.fromIndex, finalTarget)
      : 0;

    if (prefersReducedMotion()) {
      const fromIndex = dragState.fromIndex;
      dragState = null;
      if (commit && finalTarget !== fromIndex) {
        commitReorder(fromIndex, finalTarget);
      }
      return;
    }

    dragState = {
      ...dragState,
      phase: 'settling',
      targetIndex: finalTarget,
      settleDeltaY,
      captureEl: null,
      commitOnSettle: commit,
    };

    settleTimerId = window.setTimeout(() => {
      finalizeSettle();
    }, SETTLE_DURATION_MS);
  }

  function onWindowDragPointerMove(ev: PointerEvent): void {
    if (!dragState || dragState.phase !== 'dragging' || ev.pointerId !== dragState.pointerId) {
      return;
    }
    ev.preventDefault();
    updateDragFromClientY(ev.clientY);
  }

  function onWindowDragPointerUp(ev: PointerEvent): void {
    if (!dragState || dragState.phase !== 'dragging' || ev.pointerId !== dragState.pointerId) {
      return;
    }
    endDrag(true);
  }

  function onWindowDragPointerCancel(ev: PointerEvent): void {
    if (!dragState || dragState.phase !== 'dragging' || ev.pointerId !== dragState.pointerId) {
      return;
    }
    endDrag(false);
  }

  function onWindowDragKeydown(ev: KeyboardEvent): void {
    if (!dragState || dragState.phase !== 'dragging') return;
    if (ev.key === 'Escape') {
      ev.preventDefault();
      ev.stopPropagation();
      endDrag(false);
    }
  }

  function onWindowDragTouchMove(ev: TouchEvent): void {
    if (dragState?.phase === 'dragging') {
      ev.preventDefault();
    }
  }

  function handleGripPointerDown(ev: PointerEvent, peer: string): void {
    if (ev.pointerType === 'mouse' && ev.button !== 0) return;
    if (!canReorder || !listEl || dragState) return;
    clearPendingLongPress();
    ev.preventDefault();
    ev.stopPropagation();
    const handle = ev.currentTarget as HTMLElement | null;
    startDragSession(peer, ev.pointerId, ev.clientY, handle);
  }

  function onLongPressPointerMove(ev: PointerEvent): void {
    if (!pendingLongPress || ev.pointerId !== pendingLongPress.pointerId) return;
    pendingLongPress.currentY = ev.clientY;
    const dist = Math.hypot(
      ev.clientX - pendingLongPress.startX,
      ev.clientY - pendingLongPress.startY,
    );
    if (dist > LONG_PRESS_MOVE_TOLERANCE_PX) {
      clearPendingLongPress();
    }
  }

  function onLongPressPointerEnd(ev: PointerEvent): void {
    if (!pendingLongPress || ev.pointerId !== pendingLongPress.pointerId) return;
    clearPendingLongPress();
  }

  function onLongPressListScroll(): void {
    clearPendingLongPress();
  }

  function handleRowPointerDown(ev: PointerEvent, peer: string): void {
    if (ev.pointerType === 'mouse' && ev.button !== 0) return;
    if (!canReorder || !listEl || dragState) return;

    const targetEl = ev.target as HTMLElement | null;
    if (targetEl?.closest('.vi-conv-grip, .vi-conv-move-btn')) {
      return;
    }

    clearPendingLongPress();
    const rowEl = ev.currentTarget as HTMLElement;
    const pointerId = ev.pointerId;

    const timerId = window.setTimeout(() => {
      const pending = pendingLongPress;
      if (!pending || pending.pointerId !== pointerId) return;
      pendingLongPress = null;
      detachLongPressListeners();
      startDragSession(pending.peer, pending.pointerId, pending.currentY, pending.rowEl);
    }, LONG_PRESS_DELAY_MS);

    pendingLongPress = {
      peer,
      pointerId,
      startX: ev.clientX,
      startY: ev.clientY,
      currentY: ev.clientY,
      rowEl,
      timerId,
    };

    window.addEventListener('pointermove', onLongPressPointerMove);
    window.addEventListener('pointerup', onLongPressPointerEnd);
    window.addEventListener('pointercancel', onLongPressPointerEnd);
    listEl.addEventListener('scroll', onLongPressListScroll, { passive: true });
  }

  function handleRowClick(ev: MouseEvent, peer: string): void {
    if (suppressClick || dragState) {
      ev.preventDefault();
      ev.stopPropagation();
      suppressClick = false;
      if (suppressClickTimerId !== null) {
        window.clearTimeout(suppressClickTimerId);
        suppressClickTimerId = null;
      }
      return;
    }
    store.selectChatSession(peer);
  }

  function handleListContextMenu(ev: MouseEvent): void {
    if (dragState || pendingLongPress) {
      ev.preventDefault();
    }
  }

  function getRowStyle(idx: number): string | undefined {
    if (!dragState) return undefined;
    if (idx === dragState.fromIndex) {
      if (dragState.phase === 'settling') {
        return `transform: translate3d(0, ${dragState.settleDeltaY}px, 0) scale(1);`;
      }
      return `transform: translate3d(0, ${dragState.deltaY}px, 0) scale(1.018);`;
    }
    const shift = computeSiblingShiftY(
      idx,
      dragState.fromIndex,
      dragState.targetIndex,
      dragState.draggedHeight,
    );
    return `transform: translate3d(0, ${shift}px, 0);`;
  }

  function handleRowKeydown(ev: KeyboardEvent, peer: string): void {
    if (!canReorder || !ev.altKey) return;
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
          <div class="vi-seg vi-conv-sort-seg" role="group" aria-label="Sort sessions">
            <button
              type="button"
              aria-pressed={store.chatSessionSortMode === 'recent'}
              title="Newest conversation activity first"
              onclick={() => store.setChatSessionSortMode('recent')}
            >
              Recent
            </button>
            <button
              type="button"
              aria-pressed={store.chatSessionSortMode === 'custom'}
              title="Your saved drag-and-drop order"
              onclick={() => store.setChatSessionSortMode('custom')}
            >
              Custom
            </button>
          </div>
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

      <div
        class="vi-conv-list"
        bind:this={listEl}
        role="list"
        aria-label={isCustomSort ? 'Custom-order agent sessions' : 'Recent agent sessions'}
        oncontextmenu={handleListContextMenu}
      >
        {#if orderedOptions.length === 0}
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
          {#each orderedOptions as opt, idx (opt.peer)}
            {@const isSelected = store.activeThreadPeer === opt.peer}
            {@const isHardPinned = store.hardPinnedSession?.peer === opt.peer}
            {@const isDragOwner = dragState?.fromIndex === idx}
            {@const isActivelyDragging = isDragOwner && dragState?.phase === 'dragging'}
            {@const isSettling = isDragOwner && dragState?.phase === 'settling'}
            {@const relTime = formatRelativeTime(opt.lastActivityAt, nowMs)}
            {@const previewText =
              opt.lastPreview ?? (opt.listening ? 'Listening' : 'No messages yet')}
            <div
              class="vi-conv-row"
              role="listitem"
              data-conv-row
              data-reorderable={isCustomSort ? 'true' : 'false'}
              data-selected={isSelected ? 'true' : 'false'}
              data-dragging={isActivelyDragging ? 'true' : 'false'}
              data-settling={isSettling ? 'true' : 'false'}
              style={getRowStyle(idx)}
              onpointerdown={canReorder ? (ev) => handleRowPointerDown(ev, opt.peer) : undefined}
            >
              {#if isCustomSort}
                <button
                  type="button"
                  class="vi-conv-grip"
                  disabled={orderedOptions.length <= 1}
                  aria-label={`Drag to reorder ${opt.label}`}
                  title="Drag to reorder (or hold row / Alt+↑↓)"
                  onpointerdown={(ev) => handleGripPointerDown(ev, opt.peer)}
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
              {/if}

              <button
                type="button"
                class="vi-conv-row-btn"
                aria-current={isSelected ? 'true' : undefined}
                onclick={(ev) => handleRowClick(ev, opt.peer)}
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
                  {#if isHardPinned}
                    <span
                      class="vi-conv-pin-badge"
                      title="Pinned — all voice & messages go here"
                      aria-label="Pinned session"
                    >
                      <svg
                        width="10"
                        height="10"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="2.3"
                        stroke-linecap="round"
                        stroke-linejoin="round"
                        aria-hidden="true"
                      >
                        <path d="M12 17v5" />
                        <path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" />
                      </svg>
                    </span>
                  {/if}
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

              {#if canReorder && !dragState}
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
