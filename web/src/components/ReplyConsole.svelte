<script lang="ts">
  import { resolveAttachmentUrl } from '../lib/api';
  import {
    cancelAndroidNativeVadUtterance,
    type NativeAndroidLiveState,
  } from '../lib/androidBridge';
  import { formatTime, type AudioQueue } from '../lib/audio.svelte';
  import { formatMatchReason, type PttController } from '../lib/ptt.svelte';
  import { selectRecentQuickPickSessions, type VoxLoopStore } from '../lib/store.svelte';
  import { isTauri, openExternalUrl } from '../lib/tauri';
  import {
    MAX_PENDING_ATTACHMENTS,
    attachmentDisplayName,
    attachmentTypeBadge,
    attachmentVisualKind,
    formatAttachmentBytes,
    isImageAttachment,
    type AttachmentRef,
    type ComposerMode,
    type RoutableSession,
    type ScreenshotMode,
  } from '../lib/types';
  import type { ContinuousVadEngine } from '../lib/vad.svelte';
  import AttachmentIcon from './AttachmentIcon.svelte';

  let {
    store,
    ptt,
    vad,
    audio,
    compactChat = false,
    nativeState = null,
    onCancelHandsFree,
  }: {
    store: VoxLoopStore;
    ptt: PttController;
    vad: ContinuousVadEngine;
    audio: AudioQueue;
    compactChat?: boolean;
    nativeState?: NativeAndroidLiveState | null;
    onCancelHandsFree?: () => void;
  } = $props();

  let draftText = $state('');
  let previewInputEl = $state<HTMLInputElement | null>(null);
  let fileInputEl = $state<HTMLInputElement | null>(null);
  let attachMenuOpen = $state(false);
  let attachWrapEl = $state<HTMLDivElement | null>(null);

  const isBusyPhase = $derived(
    ptt.phase === 'recording' || ptt.phase === 'transcribing' || ptt.phase === 'matching',
  );
  const attachBusy = $derived(store.capturingScreenshot || store.uploadingAttachment);
  const attachAtLimit = $derived(store.pendingAttachments.length >= MAX_PENDING_ATTACHMENTS);
  const canSubmitText = $derived(
    store.canCompose &&
      !store.replyBusy &&
      !isBusyPhase &&
      !attachBusy &&
      (Boolean(draftText.trim()) || store.pendingAttachments.length > 0),
  );

  function formatAttachmentBadge(att: AttachmentRef): string {
    if (att.width && att.height) {
      return `${att.width}×${att.height}`;
    }
    if (att.bytes > 0) {
      return formatAttachmentBytes(att.bytes);
    }
    return 'IMG';
  }

  function handleAttachButtonClick() {
    if (!store.canCompose || store.replyBusy || isBusyPhase || attachBusy || attachAtLimit) return;
    if (store.desktopRuntime) {
      attachMenuOpen = !attachMenuOpen;
    } else {
      fileInputEl?.click();
    }
  }

  function triggerFilePicker() {
    attachMenuOpen = false;
    fileInputEl?.click();
  }

  async function handleDesktopCapture(mode: ScreenshotMode) {
    attachMenuOpen = false;
    await store.captureAndAttachDesktopScreenshot(mode);
  }

  async function handleFileInputChange(ev: Event) {
    const input = ev.currentTarget as HTMLInputElement;
    const files = input.files ? Array.from(input.files) : [];
    input.value = '';
    for (const file of files) {
      if (store.pendingAttachments.length >= MAX_PENDING_ATTACHMENTS) {
        store.showToast(
          `Up to ${MAX_PENDING_ATTACHMENTS} attachments can be added at once.`,
          'info',
        );
        break;
      }
      await store.addAttachmentFromBlob(file, file.name);
    }
  }

  $effect(() => {
    if (typeof window === 'undefined') return;
    const onPaste = (ev: ClipboardEvent) => {
      if (store.settingsOpen || !store.canCompose || store.replyBusy || isBusyPhase) return;
      const items = ev.clipboardData?.items;
      const pastedFiles: File[] = [];

      if (items && items.length > 0) {
        for (let i = 0; i < items.length; i += 1) {
          const item = items[i];
          if (item.kind === 'file') {
            const file = item.getAsFile();
            if (file) pastedFiles.push(file);
          }
        }
      }

      if (pastedFiles.length === 0 && ev.clipboardData?.files?.length) {
        for (let i = 0; i < ev.clipboardData.files.length; i += 1) {
          const file = ev.clipboardData.files[i];
          if (file) pastedFiles.push(file);
        }
      }

      if (pastedFiles.length === 0) return;

      ev.preventDefault();
      void (async () => {
        for (const file of pastedFiles) {
          if (store.pendingAttachments.length >= MAX_PENDING_ATTACHMENTS) {
            store.showToast(
              `Up to ${MAX_PENDING_ATTACHMENTS} attachments can be added at once.`,
              'info',
            );
            break;
          }
          await store.addAttachmentFromBlob(file, file.name || undefined);
        }
      })();
    };

    window.addEventListener('paste', onPaste);
    return () => {
      window.removeEventListener('paste', onPaste);
    };
  });

  $effect(() => {
    if (!attachMenuOpen || typeof window === 'undefined') return;
    const onPointerDown = (ev: PointerEvent) => {
      const target = ev.target as Node | null;
      if (attachWrapEl && target && !attachWrapEl.contains(target)) {
        attachMenuOpen = false;
      }
    };
    const onKeydown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        attachMenuOpen = false;
      }
    };
    window.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('keydown', onKeydown);
    return () => {
      window.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('keydown', onKeydown);
    };
  });

  function sessionKey(session: RoutableSession): string {
    return `${session.source}:${session.peer}`;
  }

  function sessionLabel(session: RoutableSession): string {
    const nick = session.nickname?.trim() || store.sessionNicknames[session.peer]?.trim();
    const title = session.title?.trim();
    if (nick) {
      if (title && title.toLowerCase() !== nick.toLowerCase()) {
        return `${nick} (${title})`;
      }
      return nick;
    }
    if (title) return title;
    if (session.project && session.project !== session.peer) {
      return `${session.peer} · ${session.project}`;
    }
    return session.peer;
  }

  function quickPickLabel(session: RoutableSession): string {
    const nick = session.nickname?.trim() || store.sessionNicknames[session.peer]?.trim();
    if (nick) return nick;
    const title = session.title?.trim();
    if (title) return title;
    const project = session.project?.trim();
    if (project && project !== session.peer) return project;
    return session.peer;
  }

  const exampleCallsign = $derived.by(() => {
    const withNick = store.sessions.find((s) => s.nickname?.trim());
    return withNick?.nickname?.trim() || 'Alex';
  });

  const activeReplyLabel = $derived.by(() => {
    const msg = store.activeMessage;
    if (!msg) return '';
    return msg.sender_nickname?.trim() || store.getSessionNickname(msg.agent_peer) || msg.agent_peer;
  });

  const lockedReplyLabel = $derived.by(() => {
    return ptt.lockedCapture?.replyMessage?.label || activeReplyLabel;
  });

  const overrideSourceLabel = $derived.by(() => {
    if (!ptt.overrideSourcePeer) return '';
    return store.getSessionNickname(ptt.overrideSourcePeer) || ptt.overrideSourcePeer;
  });

  interface TargetOption {
    session: RoutableSession;
    reason?: string;
    isAutoMatched: boolean;
  }

  const previewTargetOptions = $derived.by((): TargetOption[] => {
    const out: TargetOption[] = [];
    const seen = new Set<string>();

    const push = (session: RoutableSession, isAutoMatched: boolean, reason?: string) => {
      const key = sessionKey(session);
      if (seen.has(key)) return;
      seen.add(key);
      out.push({ session, isAutoMatched, reason });
    };

    if (ptt.dispatchMatch?.matched) {
      push(ptt.dispatchMatch.matched.session, true, ptt.dispatchMatch.matched.reason);
    }

    for (const cand of ptt.dispatchCandidates) {
      push(cand.session, false, cand.reason);
    }

    if (ptt.selectedTarget) {
      push(ptt.selectedTarget, false);
    }

    for (const live of store.sessions) {
      push(live, false);
    }

    return out;
  });

  const showModeSeg = $derived(
    store.canReplyToActive &&
      (!store.hardPinnedSession ||
        store.activeMessage?.agent_peer === store.hardPinnedSession.peer) &&
      (!compactChat || store.activeMessage?.mode === 'ask'),
  );
  const showDispatchBanner = $derived(
    (!store.canReplyToActive ||
      (Boolean(store.hardPinnedSession) &&
        store.activeMessage?.agent_peer !== store.hardPinnedSession?.peer)) &&
      !compactChat,
  );
  const showStickyBar = $derived(
    !store.hardPinnedSession &&
      Boolean(store.stickyTarget) &&
      !(compactChat && store.activeThreadPeer),
  );
  const hardPinLabel = $derived(
    store.hardPinnedSession ? sessionLabel(store.hardPinnedSession) : null,
  );
  const hardPinShortLabel = $derived(
    store.hardPinnedSession ? quickPickLabel(store.hardPinnedSession) : null,
  );

  const pttLabel = $derived.by(() => {
    if (!store.canCompose) {
      return compactChat ? 'Configure server' : 'Configure server URL in settings';
    }
    if (ptt.phase === 'recording') {
      if (compactChat) {
        return ptt.toggleLocked ? 'Stop' : 'Release';
      }
      return ptt.toggleLocked ? 'Tap to finish' : 'Release to transcribe';
    }
    if (ptt.phase === 'transcribing') {
      return 'Transcribing…';
    }
    if (ptt.phase === 'matching') {
      return compactChat ? 'Matching…' : 'Matching agent…';
    }
    if (compactChat) {
      return 'Hold to talk';
    }
    return store.composerMode === 'dispatch' ? 'Hold to send to agent' : 'Hold to talk';
  });

  const countdownLabel = $derived.by(() => {
    if (ptt.previewMode === 'dispatch' && !ptt.selectedTarget) {
      return 'Pick a target session';
    }
    if (ptt.previewTotalMs <= 0) {
      return 'Manual review';
    }
    if (ptt.previewPaused) {
      return 'Auto-send paused';
    }
    const secs = (ptt.previewRemainingMs / 1000).toFixed(1);
    return `Sending in ${secs}s`;
  });

  const dispatchHintText = $derived.by(() => {
    if (hardPinLabel) {
      return `Pinned → ${hardPinLabel}`;
    }
    if (store.pinnedDispatchTarget) {
      return `→ ${sessionLabel(store.pinnedDispatchTarget)}`;
    }
    if (store.stickyTarget) {
      return `→ ${store.stickyTarget.label} (5m)`;
    }
    if (store.defaultDispatchTarget) {
      return `Auto · fallback: ${store.defaultDispatchTarget}`;
    }
    if (store.friendlyNamesEnabled) {
      return `Say a name (e.g. ${exampleCallsign}) or session`;
    }
    return 'Auto-route';
  });

  const routingPillText = $derived.by((): string | null => {
    if (ptt.previewMode !== 'dispatch' || !ptt.selectedTarget) return null;
    const nick =
      ptt.selectedTarget.nickname?.trim() ||
      store.sessionNicknames[ptt.selectedTarget.peer]?.trim();
    const baseName =
      ptt.selectedTarget.title?.trim() ||
      ptt.selectedTarget.project?.trim() ||
      ptt.selectedTarget.peer;
    const targetName = nick
      ? baseName.toLowerCase() !== nick.toLowerCase()
        ? `${nick} (${baseName})`
        : nick
      : baseName;
    if (ptt.routedBySticky) {
      return `Routed → ${targetName} · 5m lock`;
    }
    const reason = formatMatchReason(ptt.dispatchMatch, ptt.selectedTarget);
    if (ptt.autoRoutedFromNotify || ptt.dispatchMatch?.matched) {
      return `Routed → ${targetName}${reason ? ` · ${reason}` : ''}`;
    }
    return null;
  });

  const textPlaceholder = $derived.by(() => {
    if (!store.canCompose) {
      return 'Configure server URL to send';
    }
    if (hardPinLabel) {
      return `Message ${hardPinLabel} (pinned)…`;
    }
    if (store.composerMode === 'reply') {
      return 'Type a silent reply…';
    }
    if (store.pinnedDispatchTarget) {
      return `Message ${sessionLabel(store.pinnedDispatchTarget)}…`;
    }
    if (store.friendlyNamesEnabled) {
      return `Say a name (e.g. ${exampleCallsign}) or session…`;
    }
    return 'Send to agent (e.g. "VoxLoop, check logs")…';
  });

  const canCommitPreview = $derived(
    !ptt.submitting &&
      Boolean(ptt.previewText.trim()) &&
      (ptt.previewMode !== 'dispatch' || Boolean(ptt.selectedTarget)),
  );

  const nativeVadSpeaking = $derived(
    store.nativeAndroidRuntime &&
      (nativeState?.vadPhase ?? '').trim().toUpperCase() === 'SPEAKING',
  );
  const nativeVadTranscribing = $derived(
    store.nativeAndroidRuntime && Boolean(nativeState?.transcribing),
  );
  const nativeVadActive = $derived(nativeVadSpeaking || nativeVadTranscribing);
  const webHandsFreeActive = $derived(
    !store.nativeAndroidRuntime &&
      (vad.phase === 'speaking' ||
        store.handsFreePhase === 'transcribing' ||
        store.handsFreePhase === 'sending'),
  );
  const canCancelHandsFree = $derived(webHandsFreeActive || nativeVadActive);
  const activeLiveTargetPeer = $derived.by((): string | null => {
    if (store.liveTargetPeer) return store.liveTargetPeer;
    if (store.nativeAndroidRuntime && nativeState?.liveTargetPeer) {
      return nativeState.liveTargetPeer;
    }
    return null;
  });
  const activeLiveTargetLabel = $derived.by((): string | null => {
    if (store.liveTargetLabel) return store.liveTargetLabel;
    if (store.nativeAndroidRuntime && nativeState?.liveTargetLabel) {
      return nativeState.liveTargetLabel;
    }
    return null;
  });
  const isLiveTargetLocked = $derived(
    store.liveTargetSource === 'manual' ||
      (store.nativeAndroidRuntime && Boolean(nativeState?.liveTargetLocked)),
  );
  const liveQuickPickSessions = $derived(
    selectRecentQuickPickSessions(
      store.sessions,
      store.messages,
      store.dispatches,
      activeLiveTargetPeer,
      store.sessionNicknames,
      3,
    ),
  );
  const showLiveTargets = $derived(
    !store.hardPinnedSession &&
      store.settings.liveTargetPreview &&
      (webHandsFreeActive || nativeVadActive) &&
      liveQuickPickSessions.length > 0,
  );
  const showHandsFreeBar = $derived(
    store.nativeAndroidRuntime
      ? nativeVadActive || Boolean(store.handsFreeNotice)
      : vad.active || webHandsFreeActive || Boolean(store.handsFreeNotice),
  );

  const handsFreeStatus = $derived.by((): {
    label: string;
    tone: 'idle' | 'listening' | 'speaking' | 'busy' | 'gated' | 'warn' | 'error';
  } => {
    if (store.handsFreeNotice) {
      return {
        label: store.handsFreeNotice.text,
        tone:
          store.handsFreeNotice.tone === 'error'
            ? 'error'
            : store.handsFreeNotice.tone === 'warn'
              ? 'warn'
              : 'listening',
      };
    }
    if (store.nativeAndroidRuntime) {
      if (nativeVadTranscribing) {
        return { label: 'Transcribing…', tone: 'busy' };
      }
      if (nativeVadSpeaking) {
        return { label: 'Hearing you…', tone: 'speaking' };
      }
      return { label: 'Off', tone: 'idle' };
    }
    if (store.handsFreePhase === 'sending') {
      return { label: 'Sending…', tone: 'busy' };
    }
    if (store.handsFreePhase === 'transcribing') {
      return { label: 'Transcribing…', tone: 'busy' };
    }
    switch (vad.phase) {
      case 'starting':
        return { label: 'Starting mic…', tone: 'busy' };
      case 'speaking':
        return { label: 'Hearing you…', tone: 'speaking' };
      case 'gated':
        return { label: 'Paused while speaking', tone: 'gated' };
      case 'paused':
        return { label: 'Paused', tone: 'gated' };
      case 'listening':
        return { label: 'Listening…', tone: 'listening' };
      default:
        return { label: 'Off', tone: 'idle' };
    }
  });

  const handsFreeBars = $derived.by(() => {
    const lvl = vad.phase === 'listening' || vad.phase === 'speaking' ? vad.micLevel : 0;
    return [
      Math.max(0.22, Math.min(1, 0.22 + lvl * 0.72)),
      Math.max(0.22, Math.min(1, 0.22 + lvl * 1.0)),
      Math.max(0.22, Math.min(1, 0.22 + lvl * 0.86)),
      Math.max(0.22, Math.min(1, 0.22 + lvl * 0.58)),
    ];
  });

  const voiceLockActive = $derived(
    Boolean(store.speakerStatus?.enabled && store.speakerStatus?.enrolled),
  );

  function handleToggleHandsFree() {
    if (store.nativeAndroidRuntime) return;
    store.clearHandsFreeNotice();
    void vad.toggle();
  }

  function handleCancelHandsFree() {
    if (onCancelHandsFree) {
      onCancelHandsFree();
      return;
    }
    if (store.nativeAndroidRuntime) {
      if (cancelAndroidNativeVadUtterance()) {
        store.setHandsFreeNotice('Cancelled', 'info', 1800);
      }
      return;
    }
    const storeCancelled = store.cancelHandsFreeUtterance();
    const vadCancelled = vad.cancelCurrentUtterance();
    if (!storeCancelled && vadCancelled) {
      store.setHandsFreeNotice('Cancelled', 'info', 1800);
    }
  }

  function switchMode(mode: ComposerMode) {
    if (isBusyPhase) return;
    if (ptt.phase === 'preview' && ptt.previewMode !== mode) {
      ptt.cancelPreview();
    }
    store.setComposerMode(mode);
  }

  function togglePinnedTarget(session: RoutableSession) {
    if (
      store.pinnedDispatchTarget &&
      sessionKey(store.pinnedDispatchTarget) === sessionKey(session)
    ) {
      store.setPinnedDispatchTarget(null);
    } else {
      store.setPinnedDispatchTarget(session);
    }
  }

  async function submitText(ev: SubmitEvent) {
    ev.preventDefault();
    if (!canSubmitText) return;
    const text = draftText.trim();
    const hasAttachments = store.pendingAttachments.length > 0;
    if (!text && !hasAttachments) return;

    const hardPin = store.hardPinnedSession;
    if (hardPin) {
      const lockedReply = store.captureVoiceTarget().replyMessage;
      if (lockedReply && lockedReply.agent_peer === hardPin.peer) {
        const ok = await store.replyToLockedMessage(lockedReply, text, 'text');
        if (ok) {
          draftText = '';
        }
        return;
      }
      const ok = await store.dispatchToSession(hardPin, text);
      if (ok) {
        draftText = '';
      }
      return;
    }

    if (store.composerMode === 'reply') {
      const lockedReply = store.captureVoiceTarget().replyMessage;
      if (!lockedReply) return;
      if (text && lockedReply.mode === 'notify') {
        const rerouted = await ptt.checkNotifyTextOverride(text, lockedReply);
        if (rerouted) {
          draftText = '';
          return;
        }
      }
      const ok = await store.replyToLockedMessage(lockedReply, text, 'text');
      if (ok) {
        draftText = '';
      }
      return;
    }

    if (store.pinnedDispatchTarget) {
      const ok = await store.dispatchToSession(store.pinnedDispatchTarget, text);
      if (ok) {
        draftText = '';
      }
      return;
    }

    if (!text && hasAttachments) {
      const sticky = store.getActiveStickySession();
      const single = store.sessions.length === 1 ? store.sessions[0] : null;
      const fallback = sticky ?? single;
      if (fallback) {
        const ok = await store.dispatchToSession(fallback, '');
        if (ok) {
          draftText = '';
        }
      } else {
        store.showToast('Pick a target session or type who to send the attachment to.', 'info');
      }
      return;
    }

    const opened = await ptt.previewTextDispatch(text);
    if (opened) {
      draftText = '';
    }
  }

  function focusPreviewEdit() {
    ptt.pausePreview();
    previewInputEl?.focus();
    previewInputEl?.select();
  }

  function handlePreviewKeydown(ev: KeyboardEvent) {
    if (ev.key === 'Enter') {
      ev.preventDefault();
      if (canCommitPreview) {
        void ptt.commitPreview();
      }
    } else if (ev.key === 'Escape') {
      ev.preventDefault();
      ptt.cancelPreview();
    }
  }
</script>

{#snippet pttButtons()}
  <button
    type="button"
    class="vi-ptt-btn"
    data-state={ptt.phase}
    disabled={!store.canCompose || ptt.phase === 'transcribing' || ptt.phase === 'matching' || store.replyBusy}
    aria-pressed={ptt.phase === 'recording'}
    onpointerdown={(ev) => void ptt.onPointerDown(ev)}
    onpointerup={() => ptt.onPointerUp()}
    onpointercancel={() => ptt.onPointerCancel()}
    oncontextmenu={(ev) => ev.preventDefault()}
  >
    {#if ptt.phase === 'recording'}
      <span class="vi-vu" aria-hidden="true">
        {#each ptt.vuBars as level}
          <i style="height: {Math.round(level * 16)}px"></i>
        {/each}
      </span>
      <span class="vi-ptt-label">{pttLabel}</span>
      <span class="vi-rec-time">{formatTime(ptt.recordingMs / 1000)}</span>
    {:else}
      <svg
        width="15"
        height="15"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2.1"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <rect x="9" y="2" width="6" height="12" rx="3" />
        <path d="M5 10a7 7 0 0 0 14 0" />
        <line x1="12" y1="17" x2="12" y2="21" />
      </svg>
      <span class="vi-ptt-label">{pttLabel}</span>
      {#if store.canCompose && ptt.phase === 'idle' && store.desktopRuntime}
        <span class="vi-ptt-kbd">{store.settings.pttKey}</span>
      {/if}
    {/if}
  </button>

  {#if ptt.phase === 'recording'}
    <button
      type="button"
      class="vi-ptt-cancel"
      onclick={() => ptt.cancelRecording()}
    >
      Cancel
    </button>
  {:else if !store.nativeAndroidRuntime}
    <button
      type="button"
      class="vi-hf-btn"
      data-active={vad.active}
      data-phase={vad.phase}
      disabled={!store.canCompose}
      aria-pressed={vad.active}
      title={vad.active
        ? 'Stop continuous Hands-Free listening'
        : 'Start continuous Hands-Free listening (auto-sends on pause)'}
      onclick={handleToggleHandsFree}
    >
      {#if vad.active}
        <span
          class="vi-hf-dot"
          data-tone={handsFreeStatus.tone}
          style={`transform: scale(${(1 + vad.micLevel * 0.45).toFixed(2)})`}
          aria-hidden="true"
        ></span>
        <span>Live</span>
      {:else}
        <svg
          width="14"
          height="14"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M2 10v4" />
          <path d="M6 6v12" />
          <path d="M10 3v18" />
          <path d="M14 8v8" />
          <path d="M18 5v14" />
          <path d="M22 10v4" />
        </svg>
        <span class="vi-hf-label">Hands-Free</span>
      {/if}
    </button>
  {/if}
{/snippet}

{#snippet attachControl()}
  <div class="vi-attach-wrap" bind:this={attachWrapEl}>
    <button
      type="button"
      class="vi-attach-btn"
      data-open={attachMenuOpen ? 'true' : undefined}
      data-has-items={store.pendingAttachments.length > 0 ? 'true' : undefined}
      disabled={!store.canCompose || store.replyBusy || isBusyPhase || attachBusy || attachAtLimit}
      aria-label={store.desktopRuntime ? 'Capture screenshot or attach file' : 'Attach file or image'}
      aria-haspopup={store.desktopRuntime ? 'menu' : undefined}
      aria-expanded={store.desktopRuntime ? attachMenuOpen : undefined}
      title={attachAtLimit
        ? `Maximum ${MAX_PENDING_ATTACHMENTS} attachments added`
        : store.desktopRuntime
          ? 'Capture screenshot or attach file (or Ctrl+V)'
          : 'Attach file or image (or paste with Ctrl+V)'}
      onclick={handleAttachButtonClick}
    >
      {#if store.desktopRuntime}
        <svg
          width="15"
          height="15"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M23 19a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4l2-3h6l2 3h4a2 2 0 0 1 2 2z" />
          <circle cx="12" cy="13" r="4" />
        </svg>
      {:else}
        <svg
          width="15"
          height="15"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" />
        </svg>
      {/if}
      {#if store.pendingAttachments.length > 0}
        <span class="vi-attach-count">{store.pendingAttachments.length}</span>
      {/if}
    </button>

    {#if store.desktopRuntime && attachMenuOpen}
      <div class="vi-attach-popover" role="menu" aria-label="Screenshot and file options">
        <button
          type="button"
          role="menuitem"
          class="vi-attach-menu-item"
          onclick={() => void handleDesktopCapture('active_window')}
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="3" y="4" width="18" height="16" rx="2" />
            <line x1="3" y1="9" x2="21" y2="9" />
          </svg>
          <span class="vi-attach-menu-label">Active Window</span>
          <span class="vi-attach-menu-tag">Default</span>
        </button>

        <button
          type="button"
          role="menuitem"
          class="vi-attach-menu-item"
          onclick={() => void handleDesktopCapture('current_monitor')}
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="2" y="3" width="20" height="14" rx="2" />
            <line x1="8" y1="21" x2="16" y2="21" />
            <line x1="12" y1="17" x2="12" y2="21" />
          </svg>
          <span class="vi-attach-menu-label">Current Monitor</span>
        </button>

        <button
          type="button"
          role="menuitem"
          class="vi-attach-menu-item"
          onclick={() => void handleDesktopCapture('region')}
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M4 9V5a1 1 0 0 1 1-1h4" />
            <path d="M15 4h4a1 1 0 0 1 1 1v4" />
            <path d="M20 15v4a1 1 0 0 1-1 1h-4" />
            <path d="M9 20H5a1 1 0 0 1-1-1v-4" />
          </svg>
          <span class="vi-attach-menu-label">Select Region</span>
        </button>

        <button
          type="button"
          role="menuitem"
          class="vi-attach-menu-item"
          onclick={() => void handleDesktopCapture('clipboard')}
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="9" y="2" width="6" height="4" rx="1" />
            <path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2" />
          </svg>
          <span class="vi-attach-menu-label">From Clipboard</span>
        </button>

        <div class="vi-attach-menu-sep" role="separator"></div>

        <button
          type="button"
          role="menuitem"
          class="vi-attach-menu-item"
          onclick={triggerFilePicker}
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" />
          </svg>
          <span class="vi-attach-menu-label">Choose file…</span>
        </button>
      </div>
    {/if}
  </div>
{/snippet}

{#snippet statusAndAttachments()}
  {#if showHandsFreeBar}
    <div class="vi-hf-bar" data-tone={handsFreeStatus.tone} role="status" aria-live="polite">
      <div class="vi-hf-bar-left">
        <span
          class="vi-hf-dot"
          data-tone={handsFreeStatus.tone}
          style={`transform: scale(${(1 + (store.nativeAndroidRuntime ? 0 : vad.micLevel) * 0.4).toFixed(2)})`}
          aria-hidden="true"
        ></span>
        <span class="vi-hf-status-text">{handsFreeStatus.label}</span>
      </div>
      <div class="vi-hf-bar-right">
        {#if canCancelHandsFree}
          <button
            type="button"
            class="vi-hf-cancel-btn"
            aria-label="Cancel voice message"
            title="Cancel current voice message (Esc)"
            onclick={handleCancelHandsFree}
          >
            <span aria-hidden="true">✕</span>
            <span>Cancel</span>
          </button>
        {/if}
        {#if store.hardPinnedSession && hardPinShortLabel}
          <button
            type="button"
            class="vi-hf-hard-pin-pill"
            aria-label={`Unpin ${hardPinShortLabel}`}
            title="Pinned — all voice & messages go here. Click to unpin."
            onclick={() => store.unpinSession()}
          >
            <span class="vi-hf-hard-pin-text">Pinned: {hardPinShortLabel}</span>
            <span aria-hidden="true">✕</span>
          </button>
        {:else}
          {#if store.settings.liveTargetPreview && (webHandsFreeActive || nativeVadActive) && !showLiveTargets && activeLiveTargetLabel}
            <span
              class="vi-hf-target-pill"
              data-locked={isLiveTargetLocked ? 'true' : undefined}
              title={`Target: ${activeLiveTargetLabel}`}
            >
              → {activeLiveTargetLabel}
            </span>
          {/if}
          {#if store.stickyTarget}
            <span
              class="vi-sticky-pill"
              title={`5m conversation lock: follow-ups go to ${store.stickyTarget.label}`}
            >
              <span class="vi-sticky-label">→ {store.stickyTarget.label}</span>
              <button
                type="button"
                class="vi-sticky-clear"
                aria-label={`Clear 5m conversation lock for ${store.stickyTarget.label}`}
                title="Clear 5m conversation lock"
                onclick={() => store.clearStickyTarget()}
              >
                ×
              </button>
            </span>
          {/if}
        {/if}
        {#if audio.waitingForUserSpeech}
          <span
            class="vi-hf-held-pill"
            title="Agent audio is queued and will play once you finish speaking"
          >
            Holding {audio.deferredCount}
          </span>
        {/if}
        {#if voiceLockActive}
          <span class="vi-hf-lock-pill" title="Speaker voice lock active (only your voice)">
            Only my voice
          </span>
        {/if}
        {#if !store.nativeAndroidRuntime && vad.active && (vad.phase === 'listening' || vad.phase === 'speaking')}
          <span class="vi-hf-meter" aria-hidden="true">
            {#each handsFreeBars as h}
              <i style={`height: ${Math.round(h * 12)}px`}></i>
            {/each}
          </span>
        {/if}
      </div>
    </div>
    {#if showLiveTargets}
      <div class="vi-live-targets" role="group" aria-label="Live target quick-pick">
        <span class="vi-live-targets-label">Target</span>
        <div class="vi-live-targets-chips">
          {#each liveQuickPickSessions as session (sessionKey(session))}
            {@const isTarget = activeLiveTargetPeer === session.peer}
            <button
              type="button"
              class="vi-live-target-chip"
              aria-pressed={isTarget}
              data-locked={isTarget && isLiveTargetLocked ? 'true' : undefined}
              title={isTarget
                ? isLiveTargetLocked
                  ? `Locked target: ${sessionLabel(session)}`
                  : `Predicted target: ${sessionLabel(session)} — tap to lock`
                : `Send this utterance to ${sessionLabel(session)}`}
              onclick={() => store.setLiveTargetOverride(session)}
            >
              {#if isTarget}
                <span class="vi-live-target-arrow" aria-hidden="true">→</span>
              {:else}
                <span
                  class="vi-session-dot"
                  data-listening={session.listening}
                  aria-hidden="true"
                ></span>
              {/if}
              <span class="vi-live-target-name">{quickPickLabel(session)}</span>
            </button>
          {/each}
        </div>
      </div>
    {/if}
  {:else if showStickyBar && store.stickyTarget}
    <div class="vi-sticky-bar" role="status" aria-live="polite">
      <span
        class="vi-sticky-pill"
        title={`5m conversation lock: follow-ups go to ${store.stickyTarget.label}`}
      >
        <span class="vi-sticky-label">→ {store.stickyTarget.label}</span>
        <button
          type="button"
          class="vi-sticky-clear"
          aria-label={`Clear 5m conversation lock for ${store.stickyTarget.label}`}
          title="Clear 5m conversation lock"
          onclick={() => store.clearStickyTarget()}
        >
          ×
        </button>
      </span>
      <span class="vi-sticky-bar-hint">5m follow-up lock</span>
    </div>
  {/if}

  {#if ptt.error}
    <div class="vi-inline-error" role="alert">{ptt.error}</div>
  {:else if vad.error}
    <div class="vi-inline-error" role="alert">{vad.error}</div>
  {/if}

  {#if store.pendingAttachments.length > 0 || attachBusy}
    <div class="vi-attach-strip" role="region" aria-label="Pending attachments">
      {#each store.pendingAttachments as att (att.id)}
        {@const attSrc = resolveAttachmentUrl(store.baseUrl, att.url)}
        {#if isImageAttachment(att)}
          <div class="vi-attach-item">
            <button
              type="button"
              class="vi-attach-thumb-btn"
              title={`View ${attachmentDisplayName(att)} (${formatAttachmentBadge(att)})`}
              onclick={() => store.openLightbox(att)}
            >
              {#if attSrc}
                <img
                  src={attSrc}
                  alt={`Attachment ${attachmentDisplayName(att)}`}
                  class="vi-attach-thumb"
                />
              {/if}
              <span class="vi-attach-dims">{formatAttachmentBadge(att)}</span>
            </button>
            <button
              type="button"
              class="vi-attach-remove"
              aria-label={`Remove ${attachmentDisplayName(att)}`}
              title="Remove attachment"
              onclick={() => store.removePendingAttachment(att.id)}
            >
              ×
            </button>
          </div>
        {:else}
          {@const displayName = attachmentDisplayName(att)}
          {@const typeBadge = attachmentTypeBadge(att)}
          <div
            class="vi-attach-file-chip"
            title={`${displayName}${att.bytes > 0 ? ` · ${formatAttachmentBytes(att.bytes)}` : ''}`}
          >
            {#if attSrc}
              <a
                href={attSrc}
                target="_blank"
                rel="noopener noreferrer"
                class="vi-attach-file-link"
                onclick={(ev) => {
                  if (isTauri()) {
                    ev.preventDefault();
                    void openExternalUrl(attSrc);
                  }
                }}
              >
                <span class="vi-attach-file-icon" aria-hidden="true">
                  <AttachmentIcon kind={attachmentVisualKind(att)} size={15} />
                </span>
                <span class="vi-attach-file-info">
                  <span class="vi-attach-file-name">{displayName}</span>
                  <span class="vi-attach-file-meta">
                    <span class="vi-attach-file-ext">{typeBadge}</span>
                    {#if att.bytes > 0}
                      <span>· {formatAttachmentBytes(att.bytes)}</span>
                    {/if}
                  </span>
                </span>
              </a>
            {:else}
              <div class="vi-attach-file-link">
                <span class="vi-attach-file-icon" aria-hidden="true">
                  <AttachmentIcon kind={attachmentVisualKind(att)} size={15} />
                </span>
                <span class="vi-attach-file-info">
                  <span class="vi-attach-file-name">{displayName}</span>
                  <span class="vi-attach-file-meta">
                    <span class="vi-attach-file-ext">{typeBadge}</span>
                    {#if att.bytes > 0}
                      <span>· {formatAttachmentBytes(att.bytes)}</span>
                    {/if}
                  </span>
                </span>
              </div>
            {/if}
            <button
              type="button"
              class="vi-attach-file-remove"
              aria-label={`Remove ${displayName}`}
              title="Remove attachment"
              onclick={() => store.removePendingAttachment(att.id)}
            >
              ×
            </button>
          </div>
        {/if}
      {/each}

      {#if attachBusy}
        <div class="vi-attach-loading" role="status" aria-live="polite">
          <span class="vi-attach-spinner" aria-hidden="true"></span>
          <span>{store.capturingScreenshot ? 'Capturing…' : 'Uploading…'}</span>
        </div>
      {/if}
    </div>
  {/if}
{/snippet}

<section
  class="vi-composer"
  data-chat-compact={compactChat ? 'true' : undefined}
  aria-label="Reply and dispatch console"
>
  <input
    bind:this={fileInputEl}
    type="file"
    multiple
    hidden
    onchange={(ev) => void handleFileInputChange(ev)}
  />
  {#if ptt.phase === 'preview'}
    <div class="vi-preview" role="region" aria-label="Transcript preview">
      <div class="vi-preview-head">
        <span>
          {countdownLabel}{#if ptt.previewMode === 'reply' && lockedReplyLabel} · → {lockedReplyLabel}{/if}
        </span>
        {#if ptt.lastInferenceMs !== null}
          <span>
            {ptt.lastInferenceMs} ms{#if ptt.lastDetectedLang} · {ptt.lastDetectedLang}{/if}
          </span>
        {:else if ptt.previewMode === 'dispatch'}
          <span>Send to agent</span>
        {/if}
      </div>

      {#if routingPillText}
        <div class="vi-routing-row" role="status" aria-live="polite">
          <span class="vi-routing-pill" title={routingPillText}>
            {routingPillText}
          </span>
          {#if ptt.autoRoutedFromNotify && ptt.overrideSourcePeer}
            <button
              type="button"
              class="vi-routing-revert"
              disabled={ptt.submitting}
              title={`Switch back to replying to ${overrideSourceLabel}`}
              onclick={() => ptt.switchBackToReply()}
            >
              Reply to {overrideSourceLabel}
            </button>
          {/if}
        </div>
      {/if}

      {#if ptt.previewMode === 'dispatch'}
        <div class="vi-target-picker" role="group" aria-label="Target agent session">
          {#if previewTargetOptions.length > 0}
            {#each previewTargetOptions as opt (sessionKey(opt.session))}
              {@const isSelected =
                ptt.selectedTarget !== null &&
                sessionKey(ptt.selectedTarget) === sessionKey(opt.session)}
              <button
                type="button"
                class="vi-session-pill"
                aria-pressed={isSelected}
                title={[
                  `${opt.session.peer} (${opt.session.project} · ${opt.session.host})`,
                  opt.session.listening ? 'Listening' : 'Not listening',
                  opt.reason ? `Match: ${opt.reason}` : '',
                ]
                  .filter(Boolean)
                  .join(' — ')}
                onclick={() => ptt.selectDispatchTarget(opt.session)}
              >
                <span
                  class="vi-session-dot"
                  data-listening={opt.session.listening}
                  aria-hidden="true"
                ></span>
                <span class="vi-session-text">{sessionLabel(opt.session)}</span>
              </button>
            {/each}
          {:else}
            <div class="vi-target-empty">
              <span>No active agent sessions found.</span>
              <button
                type="button"
                class="vi-mini-btn"
                disabled={store.sessionsLoading}
                onclick={() => void store.refreshSessions()}
              >
                {store.sessionsLoading ? 'Checking…' : 'Refresh'}
              </button>
            </div>
          {/if}
        </div>
      {/if}

      <input
        bind:this={previewInputEl}
        type="text"
        class="vi-preview-input"
        aria-label={ptt.previewMode === 'dispatch' ? 'Edit message to send' : 'Edit transcribed reply'}
        placeholder={ptt.previewMode === 'dispatch'
          ? ptt.selectedTarget
            ? `Message for ${sessionLabel(ptt.selectedTarget)}…`
            : 'Edit message to send…'
          : lockedReplyLabel
            ? `Reply to ${lockedReplyLabel}…`
            : 'Edit reply…'}
        value={ptt.previewText}
        onfocus={() => ptt.pausePreview()}
        oninput={(ev) => ptt.updatePreviewText(ev.currentTarget.value)}
        onkeydown={handlePreviewKeydown}
      />

      {#if ptt.previewTotalMs > 0}
        <div class="vi-countdown-track" aria-hidden="true">
          <div
            class="vi-countdown-fill"
            style="width: {Math.round(ptt.previewProgress * 100)}%"
          ></div>
        </div>
      {/if}

      <div class="vi-preview-actions">
        <button
          type="button"
          class="vi-mini-btn"
          disabled={ptt.submitting}
          onclick={() => ptt.cancelPreview()}
        >
          Cancel
        </button>
        {#if !ptt.previewPaused && ptt.previewTotalMs > 0}
          <button
            type="button"
            class="vi-mini-btn"
            disabled={ptt.submitting}
            onclick={focusPreviewEdit}
          >
            Edit
          </button>
        {/if}
        <button
          type="button"
          class="vi-mini-btn send"
          disabled={!canCommitPreview}
          onclick={() => void ptt.commitPreview()}
        >
          {ptt.submitting ? 'Sending…' : 'Send now'}
        </button>
      </div>
    </div>
  {/if}

  {#if showModeSeg}
    <div class="vi-mode-seg" role="group" aria-label="Composer mode">
      <button
        type="button"
        disabled={isBusyPhase}
        aria-pressed={store.composerMode === 'reply'}
        onclick={() => switchMode('reply')}
      >
        Reply to {activeReplyLabel}
      </button>
      <button
        type="button"
        disabled={isBusyPhase}
        aria-pressed={store.composerMode === 'dispatch'}
        onclick={() => switchMode('dispatch')}
      >
        Send to agent
      </button>
    </div>
  {:else if showDispatchBanner}
    <div class="vi-dispatch-banner" role="status" aria-live="polite">
      <div class="vi-dispatch-banner-info">
        <span class="vi-dispatch-label">Send to agent</span>
        <span class="vi-dispatch-hint" title={dispatchHintText}>
          {dispatchHintText}
        </span>
      </div>
      <button
        type="button"
        class="vi-mini-btn vi-dispatch-refresh"
        disabled={store.sessionsLoading || !store.canCompose}
        onclick={() => void store.refreshSessions()}
      >
        {store.sessionsLoading ? 'Checking…' : 'Refresh'}
      </button>
    </div>
  {/if}

  {#if !store.hardPinnedSession && store.composerMode === 'dispatch' && ptt.phase === 'idle' && !(store.viewMode === 'chat' && store.activeThreadPeer)}
    {#if store.sessions.length > 0}
      <div class="vi-dispatch-strip" role="group" aria-label="Optional target agent">
        <button
          type="button"
          class="vi-session-pill compact"
          aria-pressed={store.pinnedDispatchTarget === null}
          title={store.defaultDispatchTarget
            ? `Auto-match agent from your message (fallback: ${store.defaultDispatchTarget})`
            : 'Auto-match agent from your message'}
          onclick={() => store.setPinnedDispatchTarget(null)}
        >
          Auto
        </button>
        {#each store.sessions as session (sessionKey(session))}
          {@const isPinned =
            store.pinnedDispatchTarget !== null &&
            sessionKey(store.pinnedDispatchTarget) === sessionKey(session)}
          <button
            type="button"
            class="vi-session-pill compact"
            aria-pressed={isPinned}
            title={`${session.peer} · ${session.project} (${session.host})${session.listening ? ' — listening' : ''}`}
            onclick={() => togglePinnedTarget(session)}
          >
            <span
              class="vi-session-dot"
              data-listening={session.listening}
              aria-hidden="true"
            ></span>
            <span class="vi-session-text">{sessionLabel(session)}</span>
          </button>
        {/each}
      </div>
    {:else}
      <div class="vi-dispatch-empty">
        {#if store.friendlyNamesEnabled}
          No listening sessions yet — say a name (e.g. {exampleCallsign}) or refresh
        {:else}
          No listening sessions yet — speak an agent name or refresh
        {/if}
      </div>
    {/if}
  {/if}

  {#if compactChat}
    {@render statusAndAttachments()}

    <form class="vi-composer-bar" onsubmit={submitText}>
      {@render attachControl()}

      <input
        type="text"
        class="vi-text-input"
        bind:value={draftText}
        disabled={!store.canCompose || store.replyBusy || isBusyPhase}
        placeholder={textPlaceholder}
        aria-label={store.composerMode === 'dispatch' ? 'Type a message to send to an agent' : 'Type a silent reply'}
      />

      <div class="vi-ptt-group">
        {@render pttButtons()}
      </div>

      <button
        type="submit"
        class="vi-text-send"
        disabled={!canSubmitText}
      >
        Send
      </button>
    </form>
  {:else}
    <div class="vi-ptt-row">
      {@render pttButtons()}
    </div>

    {@render statusAndAttachments()}

    <form class="vi-text-form" onsubmit={submitText}>
      {@render attachControl()}

      <input
        type="text"
        class="vi-text-input"
        bind:value={draftText}
        disabled={!store.canCompose || store.replyBusy || isBusyPhase}
        placeholder={textPlaceholder}
        aria-label={store.composerMode === 'dispatch' ? 'Type a message to send to an agent' : 'Type a silent reply'}
      />
      <button
        type="submit"
        class="vi-text-send"
        disabled={!canSubmitText}
      >
        Send
      </button>
    </form>
  {/if}
</section>
