<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import ConversationsView from './components/ConversationsView.svelte';
  import Header from './components/Header.svelte';
  import MessageDeck from './components/MessageDeck.svelte';
  import QueueList from './components/QueueList.svelte';
  import ReplyConsole from './components/ReplyConsole.svelte';
  import SessionsPanel from './components/SessionsPanel.svelte';
  import SessionThread from './components/SessionThread.svelte';
  import SettingsPanel from './components/SettingsPanel.svelte';
  import TvRemoteModal from './components/TvRemoteModal.svelte';
  import { resolveAttachmentUrl } from './lib/api';
  import {
    cancelAndroidNativeVadUtterance,
    parseAndroidNativeStateDetail,
    readAndroidNativeState,
    stopAndroidNativePlayback,
    type NativeAndroidLiveState,
  } from './lib/androidBridge';
  import { AudioQueue } from './lib/audio.svelte';
  import { PttController } from './lib/ptt.svelte';
  import { VoxLoopStore } from './lib/store.svelte';
  import { ContinuousVadEngine } from './lib/vad.svelte';
  import {
    clampUiZoom,
    detectPlatform,
    expandRecordingOverlayToMain,
    fetchTauriUiZoom,
    openExternalUrl,
    setTauriUiZoom,
    setTauriWindowSize,
    startTauriWindowResize,
    subscribeRecordingHudAction,
    subscribeTauriPtt,
    subscribeTauriWindowMode,
    syncRecordingHudState,
    syncTauriDnd,
    type WindowResizeDir,
  } from './lib/tauri';
  import {
    DEFAULT_UI_ZOOM,
    UI_ZOOM_STEP,
    formatAttachmentBytes,
    isNotifyFreshForAutoReply,
    shouldStickyOverrideNotify,
    type RecordingHudAction,
    type RecordingHudPhase,
    type RecordingHudState,
    type RoutableSession,
    type VoiceCaptureSnapshot,
    type VoiceMessage,
  } from './lib/types';

  const HUD_MIC_THROTTLE_MS = 40;
  const HUD_SENT_HIDE_MS = 900;
  const HUD_ERROR_HIDE_MS = 2400;
  const HUD_SPEECH_LINGER_MS = 2200;

  const EMPTY_NATIVE_STATE: NativeAndroidLiveState = {
    isAlwaysListening: false,
    vadPhase: 'IDLE',
    transcribing: false,
    manualRecording: false,
    isTtsPlaying: false,
    playingMessageId: null,
    playingAgentLabel: null,
    liveTargetPeer: null,
    liveTargetLabel: null,
    liveTargetLocked: false,
    pinnedPeer: null,
    pinnedLabel: null,
    pinnedSource: null,
  };

  const store = new VoxLoopStore();
  let nativeState = $state<NativeAndroidLiveState>(EMPTY_NATIVE_STATE);

  function isUserVoiceBusy(): boolean {
    return (
      vad.phase === 'speaking' ||
      store.handsFreePhase === 'transcribing' ||
      store.handsFreePhase === 'sending' ||
      ptt.isRecording ||
      ptt.phase === 'transcribing' ||
      ptt.phase === 'matching' ||
      ptt.phase === 'preview'
    );
  }

  const audio: AudioQueue = new AudioQueue({
    getBaseUrl: () => store.baseUrl,
    getMessage: (id) => store.getMessageById(id),
    getSelectedMessage: () => store.activeMessage,
    getPlaybackRate: () => store.settings.playbackRate,
    getVolume: () => store.settings.volume,
    getBluetoothWakeMs: () => store.settings.bluetoothWakeMs,
    isUserSpeaking: (): boolean => isUserVoiceBusy(),
    onAutoFocusMessage: (id) => {
      if (!store.settingsOpen && !store.isVoiceCaptureLocked() && !store.activeThreadPeer) {
        store.selectedDispatchId = null;
        store.selectedMessageId = id;
      }
    },
    onPlaybackFinished: (id) => {
      store.acknowledgeFinishedNotificationIfSuperseded(id);
    },
  });

  $effect(() => {
    audio.setPlaybackRate(store.settings.playbackRate);
  });

  $effect(() => {
    audio.setVolume(store.settings.volume);
  });

  $effect(() => {
    if (store.desktopRuntime) {
      void syncTauriDnd(store.isDnd);
    }
  });

  let hudSessionActive = $state(false);
  let hudSource = $state<'ptt' | 'hands-free'>('ptt');
  let hudExpandedForSession = $state(false);
  let hudSending = $state(false);
  let hudSentFlash = $state(false);
  let hudErrorFlash = $state<string | null>(null);
  let hudStatusLabelFlash = $state<string | null>(null);
  let lastHudTranscript = $state('');
  let lastHudTargetLabel = $state<string | null>(null);
  let speechCaptionMessageId = $state<string | null>(null);
  let speechCaptionLingering = $state(false);
  let dismissedSpeechCaptionId = $state<string | null>(null);
  let lastHandledHfSentSeq = 0;
  let lastHandledHfNotice: { text: string; tone: string } | null = null;
  let uiZoom = $state<number>(DEFAULT_UI_ZOOM);
  let uiZoomRequestId = 0;

  async function applyUiZoom(targetZoom: number, showFeedback = true): Promise<void> {
    if (!store.desktopRuntime) return;
    const clamped = clampUiZoom(targetZoom);
    const prev = uiZoom;
    uiZoom = clamped;
    if (showFeedback) {
      store.showToast(`Zoom ${Math.round(clamped * 100)}%`, 'info');
    }
    const reqId = ++uiZoomRequestId;
    const res = await setTauriUiZoom(clamped);
    if (reqId !== uiZoomRequestId) return;
    if (res.error) {
      uiZoom = prev;
      store.showToast(res.error, 'error');
      return;
    }
    uiZoom = res.zoom;
  }

  function adjustUiZoom(delta: number): void {
    void applyUiZoom(uiZoom + delta, true);
  }

  let hudHideTimer: number | null = null;
  let hudThrottleTimer: number | null = null;
  let speechLingerTimer: number | null = null;
  let pendingHudPayload: RecordingHudState | null = null;
  let lastHudPushAt = 0;
  let lastStructuralKey = '';

  function clearHudHideTimer(): void {
    if (hudHideTimer !== null) {
      window.clearTimeout(hudHideTimer);
      hudHideTimer = null;
    }
  }

  function clearHudThrottleTimer(): void {
    if (hudThrottleTimer !== null) {
      window.clearTimeout(hudThrottleTimer);
      hudThrottleTimer = null;
    }
    pendingHudPayload = null;
  }

  function clearSpeechLingerTimer(): void {
    if (speechLingerTimer !== null) {
      window.clearTimeout(speechLingerTimer);
      speechLingerTimer = null;
    }
  }

  function clearSpeechCaptionState(): void {
    clearSpeechLingerTimer();
    speechCaptionMessageId = null;
    speechCaptionLingering = false;
  }

  function hideHudNow(): void {
    clearHudHideTimer();
    clearHudThrottleTimer();
    clearSpeechCaptionState();
    lastStructuralKey = '';
    hudSessionActive = false;
    hudSending = false;
    hudSentFlash = false;
    hudErrorFlash = null;
    hudStatusLabelFlash = null;
    if (store.desktopRuntime) {
      void syncRecordingHudState({
        mode: store.settings.recordingIndicator === 'compact' ? 'compact' : 'pill',
        theme: store.settings.theme,
        phase: 'idle',
        micLevel: 0,
        elapsedMs: 0,
        transcript: '',
        targetLabel: null,
        countdownSec: null,
        countdownTotalSec: 0,
        errorText: null,
        statusLabel: null,
        playbackProgress: 0,
        agentMessageId: null,
      });
    }
  }

  function formatMessageSenderLabel(msg: VoiceMessage): string {
    return (
      msg.sender_nickname?.trim() ||
      store.getSessionNickname(msg.agent_peer) ||
      msg.session_title?.trim() ||
      msg.agent_peer
    );
  }

  function formatSessionShortLabel(session: RoutableSession): string {
    const nick = session.nickname?.trim() || store.sessionNicknames[session.peer]?.trim();
    if (nick) return nick;
    const title = session.title?.trim();
    if (title) return title;
    const project = session.project?.trim();
    if (project && project !== session.peer) return project;
    return session.peer;
  }

  function formatDefaultDispatchTargetLabel(): string | null {
    const defaultTarget = store.defaultDispatchTarget?.trim();
    if (!defaultTarget) return null;
    const matched = store.sessions.find((s) => s.peer === defaultTarget);
    if (matched) return formatSessionShortLabel(matched);
    return store.getSessionNickname(defaultTarget) || defaultTarget;
  }

  function formatLockedSnapshotTargetLabel(
    snapshot: VoiceCaptureSnapshot,
    allowStaleNotifyReply = false,
  ): string | null {
    if (snapshot.hardPinnedSession) {
      return formatSessionShortLabel(snapshot.hardPinnedSession);
    }

    if (snapshot.liveTargetOverrideSession) {
      return formatSessionShortLabel(snapshot.liveTargetOverrideSession);
    }

    const captureNow = snapshot.capturedAt;
    const lockedReply = snapshot.replyMessage;
    const isReplyMode = snapshot.composerMode === 'reply' && Boolean(lockedReply);
    const isWaitingAsk = Boolean(isReplyMode && lockedReply && lockedReply.mode === 'ask');
    const isWaitingNotify = Boolean(isReplyMode && lockedReply && lockedReply.mode === 'notify');
    const isFreshNotify = Boolean(
      isWaitingNotify && lockedReply && isNotifyFreshForAutoReply(lockedReply, captureNow),
    );

    if (!isReplyMode && snapshot.pinnedDispatchTarget) {
      return formatSessionShortLabel(snapshot.pinnedDispatchTarget);
    }

    if (isWaitingAsk && lockedReply) {
      return lockedReply.label;
    }

    const sticky = snapshot.stickyTarget;
    const newerNotifyBeatsSticky = Boolean(
      isWaitingNotify &&
        lockedReply &&
        sticky &&
        lockedReply.agent_peer !== sticky.peer &&
        !shouldStickyOverrideNotify(sticky, lockedReply, captureNow),
    );
    if (sticky && !newerNotifyBeatsSticky) {
      return sticky.label;
    }

    if (isFreshNotify && lockedReply) {
      return lockedReply.label;
    }

    if (allowStaleNotifyReply && isWaitingNotify && lockedReply) {
      return lockedReply.label;
    }

    if (snapshot.pinnedDispatchTarget) {
      return formatSessionShortLabel(snapshot.pinnedDispatchTarget);
    }

    return formatDefaultDispatchTargetLabel() ?? 'Auto-route';
  }

  function resolveHudTargetLabel(): string | null {
    if (ptt.phase === 'preview') {
      if (ptt.previewMode === 'dispatch') {
        if (ptt.selectedTarget) {
          return formatSessionShortLabel(ptt.selectedTarget);
        }
        return 'Auto-route';
      }
      if (ptt.lockedCapture?.replyMessage) {
        return ptt.lockedCapture.replyMessage.label;
      }
      const msg = store.activeMessage;
      if (msg) {
        return formatMessageSenderLabel(msg);
      }
      return null;
    }

    if (ptt.lockedCapture) {
      return formatLockedSnapshotTargetLabel(ptt.lockedCapture, true);
    }

    if (store.hardPinnedSession) {
      return formatSessionShortLabel(store.hardPinnedSession);
    }

    if (store.settings.liveTargetPreview) {
      const liveLabel = store.liveTargetLabel?.trim() || nativeState.liveTargetLabel?.trim();
      if (liveLabel) {
        return liveLabel;
      }
    }

    if (store.handsFreeLockedCapture) {
      return formatLockedSnapshotTargetLabel(store.handsFreeLockedCapture);
    }

    const activeSticky = store.getActiveStickyTarget();
    const nowMs = Date.now();

    if (store.composerMode === 'reply' && store.canReplyToActive && store.activeMessage) {
      const msg = store.activeMessage;
      if (shouldStickyOverrideNotify(activeSticky, msg, nowMs) && activeSticky) {
        return activeSticky.label;
      }
      return formatMessageSenderLabel(msg);
    }

    if (store.pinnedDispatchTarget) {
      return formatSessionShortLabel(store.pinnedDispatchTarget);
    }
    if (activeSticky) {
      return activeSticky.label;
    }
    return formatDefaultDispatchTargetLabel() ?? 'Auto-route';
  }

  function computeMicLevel(bars: number[], isRecording: boolean): number {
    if (!isRecording || bars.length === 0) return 0;
    let sum = 0;
    let peak = 0;
    for (const bar of bars) {
      const norm = Math.max(0, Math.min(1, (bar - 0.16) / 0.84));
      sum += norm;
      if (norm > peak) peak = norm;
    }
    const avg = sum / bars.length;
    return Math.max(0, Math.min(1, Number((avg * 0.55 + peak * 0.45).toFixed(3))));
  }

  function scheduleHudHideAfter(delayMs: number): void {
    clearHudHideTimer();
    hudHideTimer = window.setTimeout(() => {
      hudHideTimer = null;
      hideHudNow();
    }, delayMs);
  }

  function triggerHudSent(transcript: string, targetLabel: string | null): void {
    if (
      !store.desktopRuntime ||
      store.settings.recordingIndicator === 'full' ||
      !hudSessionActive ||
      hudExpandedForSession
    ) {
      return;
    }
    lastHudTranscript = transcript;
    lastHudTargetLabel = targetLabel;
    hudErrorFlash = null;
    hudStatusLabelFlash = null;
    hudSource = 'ptt';
    hudSentFlash = true;
    scheduleHudHideAfter(HUD_SENT_HIDE_MS);
  }

  const vad: ContinuousVadEngine = new ContinuousVadEngine({
    getSilenceMs: () => store.settings.handsFreeSilenceMs,
    getSensitivity: () => store.settings.handsFreeSensitivity,
    isAgentSpeaking: (): boolean => audio.isOutputActive,
    isBargeInEnabled: () => store.bargeInEnabled,
    onSpeechStart: () => {
      if (store.nativeAndroidRuntime) return;
      audio.setUserSpeaking(true);
      store.beginHandsFreeSpeech();
    },
    onEarlySpeechSample: (wavBlob) => {
      if (store.nativeAndroidRuntime) return;
      void store.handleHandsFreeEarlySample(wavBlob);
    },
    onSpeechCancel: () => {
      store.cancelHandsFreeSpeech();
    },
    onUtterance: (wavBlob) => {
      if (store.nativeAndroidRuntime) return;
      store.enqueueHandsFreeUtterance(wavBlob);
    },
  });

  const ptt = new PttController({
    getBaseUrl: () => store.baseUrl,
    getPreviewSecs: () => store.settings.previewSecs,
    getStripFillers: () => store.settings.stripFillers,
    getVerifySpeaker: () =>
      Boolean(store.speakerStatus?.enabled && store.speakerStatus?.apply_to_ptt),
    captureVoiceTarget: () => store.captureVoiceTarget(),
    canCommitReply: (target) => store.canCommitLockedReply(target),
    getLockedReplyStatus: (target) =>
      target ? (store.getMessageById(target.id)?.status ?? null) : null,
    onNotice: (text, tone) => store.showToast(text, tone ?? 'info'),
    getSessions: () => store.sessions,
    refreshSessions: () => store.refreshSessions(),
    hasPendingAttachments: () => store.pendingAttachments.length > 0,
    canRecord: () => store.canCompose,
    onBeforeRecord: () => {
      vad.setExternalPause(true);
      audio.setRecordingHold(true);
    },
    onCommitReply: async (text, via, lockedTarget) => {
      const targetLabel = lockedTarget?.label ?? resolveHudTargetLabel();
      lastHudTranscript = text;
      lastHudTargetLabel = targetLabel;
      hudSending = true;
      try {
        const ok = lockedTarget
          ? await store.replyToLockedMessage(lockedTarget, text, via, { fromVoiceCommit: true })
          : await store.replyToActive(text, via, { fromVoiceCommit: true });
        if (ok) {
          triggerHudSent(text, targetLabel);
        }
        return ok;
      } finally {
        hudSending = false;
      }
    },
    onCommitDispatch: async (target, text, opts) => {
      const targetLabel = formatSessionShortLabel(target);
      lastHudTranscript = text;
      lastHudTargetLabel = targetLabel;
      hudSending = true;
      try {
        const ok = await store.dispatchToSession(target, text, {
          ...opts,
          fromVoiceCommit: true,
        });
        if (ok) {
          triggerHudSent(text, targetLabel);
        }
        return ok;
      } finally {
        hudSending = false;
      }
    },
    onSwitchChat: (session) => {
      store.switchChatToSession(session);
    },
    onUnpinSession: () => {
      store.unpinSession();
      store.showToast('Session unpinned', 'info');
    },
  });

  store.setExternalVoiceCaptureProvider(() => ptt.lockedCapture);
  store.setExternalAudioPlaybackProvider(() => audio.getPendingPlaybackIds());

  $effect(() => {
    audio.setRecordingHold(ptt.isRecording);
  });

  $effect(() => {
    audio.setUserSpeaking(isUserVoiceBusy());
  });

  $effect(() => {
    const pttBusy = ptt.isStartingRecording || ptt.phase !== 'idle';
    vad.setExternalPause(pttBusy || store.speakerRecordingActive);
  });

  $effect(() => {
    if ((!store.canCompose || store.nativeAndroidRuntime) && vad.active) {
      vad.stop();
    }
  });

  // If the LOCKED target message is answered on another device, cancel the pending reply preview
  // so we never double-answer an `ask` card. If it was dismissed/expired/missing instead, convert
  // the preview into a paused dispatch follow-up so the user's spoken/edited text is never lost.
  // Arriving messages from other sessions do NOT cancel the preview.
  $effect(() => {
    if (
      ptt.phase === 'preview' &&
      ptt.previewMode === 'reply' &&
      !store.canCommitLockedReply(ptt.lockedCapture?.replyMessage)
    ) {
      const lockedReply = ptt.lockedCapture?.replyMessage ?? null;
      const liveStatus = lockedReply ? (store.getMessageById(lockedReply.id)?.status ?? null) : null;
      if (liveStatus === 'replied') {
        ptt.cancelPreview();
        store.showToast('Answered on another device.', 'info');
      } else {
        void ptt.convertReplyPreviewToDispatch(
          'Original card was already resolved — ready to send as follow-up.',
        );
      }
    }
  });

  // Trigger brief "Sent ✓" HUD flash when a Hands-Free utterance finishes sending
  $effect(() => {
    const sent = store.lastHandsFreeSent;
    if (!sent || sent.seq === lastHandledHfSentSeq) return;
    lastHandledHfSentSeq = sent.seq;
    if (!store.desktopRuntime || hudExpandedForSession) return;
    if (ptt.isStartingRecording || ptt.phase !== 'idle') return;
    lastHudTranscript = sent.text;
    lastHudTargetLabel = sent.targetLabel;
    clearSpeechCaptionState();
    hudErrorFlash = null;
    hudStatusLabelFlash = null;
    hudSentFlash = true;
    hudSource = 'hands-free';
    hudSessionActive = true;
    scheduleHudHideAfter(HUD_SENT_HIDE_MS);
  });

  // Trigger brief HUD notice flash when Hands-Free ignores another voice or hits an error
  $effect(() => {
    const notice = store.handsFreeNotice;
    if (!notice) {
      lastHandledHfNotice = null;
      return;
    }
    if (notice === lastHandledHfNotice) return;
    lastHandledHfNotice = notice;
    if (!store.desktopRuntime || hudExpandedForSession) return;
    if (ptt.isStartingRecording || ptt.phase !== 'idle') return;
    if (notice.tone !== 'warn' && notice.tone !== 'error') return;
    clearSpeechCaptionState();
    hudSentFlash = false;
    hudErrorFlash = notice.text;
    hudStatusLabelFlash = notice.text.startsWith('Ignored')
      ? 'Ignored'
      : notice.tone === 'warn'
        ? 'No match'
        : null;
    hudSource = 'hands-free';
    hudSessionActive = true;
    scheduleHudHideAfter(HUD_ERROR_HIDE_MS);
  });

  // Track recording session lifecycle for the floating HUD overlay & tray recording ring
  $effect(() => {
    if (!store.desktopRuntime) {
      if (hudSessionActive) {
        hideHudNow();
      }
      hudExpandedForSession = false;
      return;
    }

    const isActivePtt = ptt.isStartingRecording || ptt.phase !== 'idle';
    const isActiveHandsFree =
      !isActivePtt &&
      (vad.phase === 'speaking' ||
        store.handsFreePhase === 'transcribing' ||
        store.handsFreePhase === 'sending');
    const pttOverlayEnabled = store.settings.recordingIndicator !== 'full';
    const pttError = ptt.error;

    if (isActivePtt) {
      if (!pttOverlayEnabled) {
        if (hudSessionActive || speechCaptionMessageId !== null || speechCaptionLingering) {
          hideHudNow();
        }
        hudExpandedForSession = false;
        return;
      }
      clearSpeechCaptionState();
      if (ptt.isRecording) {
        hudExpandedForSession = false;
      }
      if (!hudExpandedForSession) {
        clearHudHideTimer();
        hudSentFlash = false;
        hudErrorFlash = null;
        hudStatusLabelFlash = null;
        hudSource = 'ptt';
        hudSessionActive = true;
      }
      return;
    }

    if (isActiveHandsFree) {
      clearSpeechCaptionState();
      if (vad.phase === 'speaking') {
        hudExpandedForSession = false;
      }
      if (!hudExpandedForSession) {
        clearHudHideTimer();
        hudSentFlash = false;
        hudErrorFlash = null;
        hudStatusLabelFlash = null;
        hudSource = 'hands-free';
        hudSessionActive = true;
      }
      return;
    }

    // Both PTT and Hands-Free are idle
    if (hudExpandedForSession) {
      hudExpandedForSession = false;
      hudSessionActive = false;
      return;
    }

    if (hudSentFlash) {
      return;
    }

    if (hudSource === 'hands-free' && hudErrorFlash) {
      return;
    }

    if (hudSessionActive && hudSource === 'ptt' && pttOverlayEnabled && pttError) {
      if (hudErrorFlash !== pttError) {
        hudErrorFlash = pttError;
        hudStatusLabelFlash = null;
        scheduleHudHideAfter(HUD_ERROR_HIDE_MS);
      }
      return;
    }

    if (hudSessionActive) {
      hideHudNow();
    }
  });

  function pushHudPayload(payload: RecordingHudState): void {
    const structuralKey = JSON.stringify([
      payload.mode,
      payload.theme,
      payload.phase,
      payload.transcript,
      payload.targetLabel,
      payload.countdownSec,
      payload.countdownTotalSec,
      payload.errorText,
      payload.statusLabel ?? null,
      payload.agentMessageId ?? null,
    ]);

    const now = performance.now();
    if (structuralKey !== lastStructuralKey) {
      clearHudThrottleTimer();
      lastStructuralKey = structuralKey;
      lastHudPushAt = now;
      void syncRecordingHudState(payload);
      return;
    }

    const elapsed = now - lastHudPushAt;
    if (elapsed >= HUD_MIC_THROTTLE_MS) {
      clearHudThrottleTimer();
      lastHudPushAt = now;
      void syncRecordingHudState(payload);
    } else {
      pendingHudPayload = payload;
      if (hudThrottleTimer === null) {
        hudThrottleTimer = window.setTimeout(() => {
          hudThrottleTimer = null;
          if (!pendingHudPayload) return;
          const next = pendingHudPayload;
          pendingHudPayload = null;
          lastHudPushAt = performance.now();
          void syncRecordingHudState(next);
        }, HUD_MIC_THROTTLE_MS - elapsed);
      }
    }
  }

  // Drive the floating speech caption balloon while an agent speaks in tray mode
  $effect(() => {
    if (!store.desktopRuntime || !store.settings.speechCaptionBalloon) {
      if (speechCaptionMessageId !== null || speechCaptionLingering) {
        clearSpeechCaptionState();
        if (!hudSessionActive) {
          hideHudNow();
        }
      }
      return;
    }

    const userHudBusy =
      hudSessionActive ||
      ptt.isStartingRecording ||
      ptt.phase !== 'idle' ||
      vad.phase === 'speaking' ||
      store.handsFreePhase !== 'idle';

    if (userHudBusy) {
      if (speechCaptionMessageId !== null || speechCaptionLingering) {
        clearSpeechCaptionState();
      }
      return;
    }

    const liveMsgId = audio.isPlaying && audio.currentMessageId ? audio.currentMessageId : null;
    if (liveMsgId) {
      if (dismissedSpeechCaptionId === liveMsgId) {
        return;
      }
      if (dismissedSpeechCaptionId !== null && dismissedSpeechCaptionId !== liveMsgId) {
        dismissedSpeechCaptionId = null;
      }
      const msg = store.getMessageById(liveMsgId);
      if (!msg || !msg.spoken_text.trim()) {
        return;
      }
      clearSpeechLingerTimer();
      if (speechCaptionMessageId !== liveMsgId) {
        speechCaptionMessageId = liveMsgId;
      }
      if (speechCaptionLingering) {
        speechCaptionLingering = false;
      }
      return;
    }

    // Hold steady without starting linger if intro just finished and body audio is still synthesizing
    if (
      audio.currentPhase === 'awaiting_body' &&
      audio.currentMessageId &&
      audio.currentMessageId === speechCaptionMessageId
    ) {
      clearSpeechLingerTimer();
      if (speechCaptionLingering) {
        speechCaptionLingering = false;
      }
      return;
    }

    // Audio ended while caption was visible: linger briefly so user can finish reading
    if (speechCaptionMessageId !== null && !speechCaptionLingering) {
      const msg = store.getMessageById(speechCaptionMessageId);
      if (!msg || !msg.spoken_text.trim()) {
        clearSpeechCaptionState();
        if (!hudSessionActive) {
          hideHudNow();
        }
        return;
      }
      speechCaptionLingering = true;
      clearSpeechLingerTimer();
      speechLingerTimer = window.setTimeout(() => {
        speechLingerTimer = null;
        speechCaptionMessageId = null;
        speechCaptionLingering = false;
        if (!hudSessionActive) {
          hideHudNow();
        }
      }, HUD_SPEECH_LINGER_MS);
    }
  });

  // Push live RecordingHudState snapshots to the secondary "recording-hud" window
  $effect(() => {
    if (!store.desktopRuntime) return;

    if (hudSessionActive && !hudExpandedForSession) {
      const indicator = store.settings.recordingIndicator;
      if (hudSource === 'ptt' && indicator === 'full') return;

      const mode: 'compact' | 'pill' = indicator === 'compact' ? 'compact' : 'pill';
      const resolvedTarget = resolveHudTargetLabel();

      let hudPhase: RecordingHudPhase = 'idle';
      let statusLabel: string | null = null;

      if (hudSentFlash) {
        hudPhase = 'sent';
      } else if (hudErrorFlash) {
        hudPhase = 'error';
        statusLabel = hudStatusLabelFlash;
      } else if (hudSource === 'hands-free') {
        if (vad.phase === 'speaking') {
          hudPhase = 'recording';
          statusLabel =
            mode === 'pill' && resolvedTarget && resolvedTarget !== 'Auto-route'
              ? `→ ${resolvedTarget}`
              : 'Hearing you…';
        } else if (store.handsFreePhase === 'transcribing') {
          hudPhase = 'transcribing';
        } else if (store.handsFreePhase === 'sending') {
          hudPhase = 'sending';
        }
      } else if (hudSending || ptt.submitting) {
        hudPhase = 'sending';
      } else if (ptt.isRecording) {
        hudPhase = 'recording';
      } else if (ptt.phase === 'transcribing' || ptt.phase === 'matching') {
        hudPhase = 'transcribing';
      } else if (ptt.phase === 'preview') {
        hudPhase = 'preview';
      }

      if (hudPhase === 'idle') return;

      const micLevel =
        hudPhase === 'recording'
          ? hudSource === 'hands-free'
            ? Math.max(0, Math.min(1, Number(vad.micLevel.toFixed(3))))
            : computeMicLevel(ptt.vuBars, true)
          : 0;

      const elapsedMs =
        hudPhase === 'recording'
          ? Math.round(hudSource === 'hands-free' ? vad.speakingMs : ptt.recordingMs)
          : 0;

      const countdownTotalSec =
        hudSource === 'ptt' && ptt.previewTotalMs > 0
          ? Math.round(ptt.previewTotalMs / 1000)
          : 0;
      const countdownSec =
        hudSource === 'ptt' &&
        hudPhase === 'preview' &&
        ptt.previewTotalMs > 0 &&
        !ptt.previewPaused
          ? Math.max(0, Math.round(ptt.previewRemainingMs / 100) / 10)
          : null;

      const transcript =
        hudSource === 'hands-free'
          ? hudPhase === 'sent'
            ? lastHudTranscript
            : hudPhase === 'sending'
              ? store.handsFreePendingTranscript || lastHudTranscript
              : ''
          : hudPhase === 'preview'
            ? ptt.previewText
            : hudPhase === 'sending' || hudPhase === 'sent'
              ? lastHudTranscript || ptt.previewText
              : '';

      const targetLabel =
        hudPhase === 'sending' || hudPhase === 'sent'
          ? lastHudTargetLabel ?? resolvedTarget
          : resolvedTarget;

      const errorText = hudPhase === 'error' ? hudErrorFlash : ptt.error;

      pushHudPayload({
        mode,
        theme: store.settings.theme,
        phase: hudPhase,
        micLevel,
        elapsedMs,
        transcript,
        targetLabel,
        countdownSec,
        countdownTotalSec,
        errorText,
        statusLabel,
      });
      return;
    }

    if (
      !hudSessionActive &&
      speechCaptionMessageId !== null &&
      store.settings.speechCaptionBalloon
    ) {
      const msg = store.getMessageById(speechCaptionMessageId);
      if (!msg || !msg.spoken_text.trim()) return;

      const playbackProgress = speechCaptionLingering
        ? 1
        : audio.currentMessageId === msg.id && audio.currentPhase === 'body'
          ? Math.max(0, Math.min(1, Number(audio.progress.toFixed(3))))
          : 0;

      pushHudPayload({
        mode: 'compact',
        theme: store.settings.theme,
        phase: 'speaking',
        micLevel: 0,
        elapsedMs: 0,
        transcript: msg.spoken_text,
        targetLabel: formatMessageSenderLabel(msg),
        countdownSec: null,
        countdownTotalSec: 0,
        errorText: null,
        statusLabel: speechCaptionLingering ? 'Done' : null,
        playbackProgress,
        agentMessageId: msg.id,
      });
    }
  });

  const isWebAudioSpeaking = $derived(
    audio.isOutputActive || audio.currentPhase === 'awaiting_body',
  );
  const isNativeAndroidSpeaking = $derived(
    store.nativeAndroidRuntime && nativeState.isTtsPlaying,
  );
  const isAgentSpeaking = $derived(isWebAudioSpeaking || isNativeAndroidSpeaking);
  const activePlaybackMessageId = $derived.by((): string | null => {
    if (isWebAudioSpeaking && audio.currentMessageId) {
      return audio.currentMessageId;
    }
    if (isNativeAndroidSpeaking && nativeState.playingMessageId) {
      return nativeState.playingMessageId;
    }
    return null;
  });

  function syncStorePlaybackState(): void {
    const webId =
      audio.isOutputActive || audio.currentPhase === 'awaiting_body'
        ? audio.currentMessageId
        : null;
    const nativePlaying = store.nativeAndroidRuntime && nativeState.isTtsPlaying;
    const nativeId = nativePlaying ? (nativeState.playingMessageId ?? null) : null;
    store.syncPlaybackState(
      webId ?? nativeId,
      audio.hasActiveOrQueuedPlayback || nativePlaying,
    );
  }

  $effect(() => {
    const playingId = activePlaybackMessageId;
    const isBusy = audio.hasActiveOrQueuedPlayback || isNativeAndroidSpeaking;
    untrack(() => {
      store.syncPlaybackState(playingId, isBusy);
    });
  });
  const speakingAgentLabel = $derived.by((): string | null => {
    if (!isAgentSpeaking) return null;
    const playingId =
      (isWebAudioSpeaking ? audio.currentMessageId : null) ??
      (isNativeAndroidSpeaking ? nativeState.playingMessageId : null);
    if (playingId) {
      const msg = store.getMessageById(playingId);
      if (msg) {
        const label = formatMessageSenderLabel(msg).trim();
        if (label) return label;
      }
    }
    if (isNativeAndroidSpeaking) {
      const nativeLabel = nativeState.playingAgentLabel?.trim();
      if (nativeLabel) return nativeLabel;
    }
    return null;
  });
  const queuedAudioCount = $derived(audio.queueIds.length);
  const isHandsFreeActive = $derived(
    vad.phase === 'speaking' ||
      store.handsFreePhase !== 'idle' ||
      (store.nativeAndroidRuntime &&
        ((nativeState.vadPhase ?? '').trim().toUpperCase() === 'SPEAKING' ||
          nativeState.transcribing)),
  );

  function cancelHandsFree(): void {
    const storeCancelled = store.cancelHandsFreeUtterance();
    const vadCancelled = vad.cancelCurrentUtterance();
    const nativeCancelled = store.nativeAndroidRuntime
      ? cancelAndroidNativeVadUtterance()
      : false;
    if (!storeCancelled && (vadCancelled || nativeCancelled)) {
      store.setHandsFreeNotice('Cancelled', 'info', 1800);
    }
    if (store.nativeAndroidRuntime && nativeCancelled) {
      nativeState = {
        ...nativeState,
        vadPhase: 'LISTENING',
        transcribing: false,
        liveTargetPeer: null,
        liveTargetLabel: null,
        liveTargetLocked: false,
      };
    }
    if (hudSource === 'hands-free' && hudSessionActive) {
      hideHudNow();
    }
  }

  function stopAgentPlayback(): void {
    audio.stop();
    clearSpeechCaptionState();
    if (!hudSessionActive) {
      hideHudNow();
    }
    if (store.nativeAndroidRuntime) {
      stopAndroidNativePlayback();
      if (nativeState.isTtsPlaying) {
        nativeState = {
          ...nativeState,
          isTtsPlaying: false,
          playingMessageId: null,
          playingAgentLabel: null,
        };
      }
    }
  }

  function handleRecordingHudAction(action: RecordingHudAction): void {
    switch (action.type) {
      case 'stop':
        if (ptt.isRecording) {
          ptt.stopExternal();
        } else if (vad.phase === 'speaking') {
          vad.flushCurrentUtterance();
        }
        break;
      case 'stop-playback':
        stopAgentPlayback();
        break;
      case 'cancel':
        if (ptt.isRecording) {
          ptt.cancelRecording();
        } else if (ptt.phase === 'preview') {
          ptt.cancelPreview();
        } else if (vad.phase === 'speaking' || store.handsFreePhase !== 'idle') {
          cancelHandsFree();
        } else {
          ptt.error = null;
          store.clearHandsFreeNotice();
        }
        hideHudNow();
        break;
      case 'dismiss-caption': {
        const id = action.messageId ?? speechCaptionMessageId ?? audio.currentMessageId;
        if (id) {
          dismissedSpeechCaptionId = id;
        }
        clearSpeechCaptionState();
        if (!hudSessionActive) {
          hideHudNow();
        }
        break;
      }
      case 'send':
        if (ptt.phase === 'preview') {
          void ptt.commitPreview();
        }
        break;
      case 'edit':
        if (ptt.phase === 'preview') {
          ptt.updatePreviewText(action.text);
        }
        break;
      case 'expand': {
        const expandMsgId = action.messageId ?? (hudSessionActive ? null : speechCaptionMessageId);
        if (expandMsgId) {
          store.selectMessage(expandMsgId);
          dismissedSpeechCaptionId = expandMsgId;
        }
        clearSpeechCaptionState();
        if (ptt.phase === 'preview') {
          ptt.pausePreview();
        }
        clearHudHideTimer();
        clearHudThrottleTimer();
        lastStructuralKey = '';
        if (hudSessionActive) {
          hudExpandedForSession = true;
        }
        hudSessionActive = false;
        hudSentFlash = false;
        hudErrorFlash = null;
        hudStatusLabelFlash = null;
        void expandRecordingOverlayToMain();
        break;
      }
    }
  }

  store.setLifecycleListeners({
    onMessageCreated: (msg) => {
      if (store.isActiveSpeaker && !store.isDnd && !store.nativeAndroidRuntime) {
        audio.enqueueIncoming(msg);
      } else if (msg.intro_audio_url || msg.audio_url) {
        // Preload audio quietly so manual playback starts instantaneously
        void audio.preloadMessage(msg);
      }
    },
    onMessageAudioReady: (id, audioUrl, durationMs, error) => {
      if (!store.nativeAndroidRuntime) {
        audio.handleMessageAudioReady(id, audioUrl, durationMs, error);
      }
      if (audioUrl && (!store.isActiveSpeaker || store.isDnd || store.nativeAndroidRuntime)) {
        void audio.preloadUrl(audioUrl);
      }
    },
    onMessageResolved: (id) => {
      audio.removeFromQueue(id);
      audio.cancelIfCurrent(id);
    },
  });

  onMount(() => {
    store.start();

    if (store.nativeAndroidRuntime) {
      const initialNative = readAndroidNativeState();
      if (initialNative) {
        nativeState = initialNative;
        store.syncHardPinFromNative(
          initialNative.pinnedPeer ?? null,
          initialNative.pinnedLabel ?? null,
          initialNative.pinnedSource ?? null,
        );
        syncStorePlaybackState();
      }
    }

    const onNativeStateChanged = (ev: Event) => {
      if (!store.nativeAndroidRuntime) return;
      const detail = (ev as CustomEvent<unknown>).detail;
      const parsed = parseAndroidNativeStateDetail(detail) ?? readAndroidNativeState();
      if (parsed) {
        nativeState = parsed;
        store.syncHardPinFromNative(
          parsed.pinnedPeer ?? null,
          parsed.pinnedLabel ?? null,
          parsed.pinnedSource ?? null,
        );
        syncStorePlaybackState();
        const nativeActive =
          (parsed.vadPhase ?? '').trim().toUpperCase() === 'SPEAKING' || parsed.transcribing;
        if (!nativeActive && (store.liveTargetPeer || store.liveTargetOverrideSession)) {
          store.clearLiveTargetState();
        }
      }
    };
    window.addEventListener('voxloop:native-state-changed', onNativeStateChanged);

    const switchChatHook = (peer: string, label?: string) => {
      const cleanPeer = peer.trim();
      if (!cleanPeer) return;
      store.openChatView(cleanPeer);
      const liveSession = store.sessions.find((s) => s.peer === cleanPeer);
      const displayLabel =
        label?.trim() ||
        (liveSession
          ? formatSessionShortLabel(liveSession)
          : store.getSessionNickname(cleanPeer) || cleanPeer);
      store.setStickyTarget(cleanPeer, liveSession?.source ?? 'voxloop', displayLabel);
      store.showToast(`Switched chat to ${displayLabel}`, 'info');
    };
    window.__voxloopSwitchChat = switchChatHook;

    let unmounted = false;
    let unlistenTauri: (() => void) | null = null;
    void subscribeTauriPtt({
      onStart: () => void ptt.startExternal(),
      onStop: () => ptt.stopExternal(),
    }).then((fn) => {
      if (unmounted) {
        fn();
      } else {
        unlistenTauri = fn;
      }
    });

    let unlistenWindowMode: (() => void) | null = null;
    void subscribeTauriWindowMode((mode) => {
      store.applyExternalWindowMode(mode);
    }).then((fn) => {
      if (unmounted) {
        fn();
      } else {
        unlistenWindowMode = fn;
      }
    });

    let unlistenHudAction: (() => void) | null = null;
    if (store.desktopRuntime) {
      void fetchTauriUiZoom().then((saved) => {
        if (!unmounted && saved !== null && uiZoomRequestId === 0) {
          uiZoom = saved;
        }
      });
      void subscribeRecordingHudAction((action) => {
        handleRecordingHudAction(action);
      }).then((fn) => {
        if (unmounted) {
          fn();
        } else {
          unlistenHudAction = fn;
        }
      });
    }

    const onSwMessage = (ev: MessageEvent) => {
      const data = ev.data as { type?: string; messageId?: string } | null;
      if (data?.type === 'OPEN_MESSAGE' && data.messageId) {
        store.focusDeepLink(data.messageId);
      }
    };

    if (!store.desktopRuntime && 'serviceWorker' in navigator) {
      navigator.serviceWorker.addEventListener('message', onSwMessage);
      void navigator.serviceWorker.register('./sw.js').catch(() => {
        // Non-HTTPS dev origins may disallow SW registration
      });
    }

    const onKeydown = (ev: KeyboardEvent) => {
      if (store.desktopRuntime && (ev.ctrlKey || ev.metaKey) && !ev.altKey) {
        if (ev.key === '+' || ev.key === '=' || ev.code === 'NumpadAdd') {
          ev.preventDefault();
          adjustUiZoom(UI_ZOOM_STEP);
          return;
        }
        if (ev.key === '-' || ev.key === '_' || ev.code === 'NumpadSubtract') {
          ev.preventDefault();
          adjustUiZoom(-UI_ZOOM_STEP);
          return;
        }
        if (ev.key === '0' || ev.code === 'Numpad0') {
          ev.preventDefault();
          void applyUiZoom(DEFAULT_UI_ZOOM);
          return;
        }
      }

      const tag = (ev.target as HTMLElement | null)?.tagName;
      const isEditable =
        tag === 'INPUT' ||
        tag === 'TEXTAREA' ||
        tag === 'SELECT' ||
        Boolean((ev.target as HTMLElement | null)?.isContentEditable);

      if (ev.key === 'Escape') {
        if (store.lightboxAttachment) {
          store.closeLightbox();
        } else if (store.tvRemoteOpen) {
          store.closeTvRemote();
        } else if (ptt.isStartingRecording || ptt.phase === 'recording') {
          ptt.cancelRecording();
        } else if (ptt.phase === 'preview') {
          ptt.cancelPreview();
        } else if (isHandsFreeActive) {
          cancelHandsFree();
        } else if (isAgentSpeaking) {
          stopAgentPlayback();
        } else if (store.settingsOpen) {
          store.settingsOpen = false;
        } else if (store.activeThreadPeer) {
          if (store.viewMode === 'inbox') {
            store.closeSessionThread();
          } else if (window.innerWidth < 580) {
            store.selectChatSession(null);
          }
        }
        return;
      }

      if (
        !isEditable &&
        !store.settingsOpen &&
        !store.tvRemoteOpen &&
        (store.viewMode === 'chat' || store.activeTab === 'queue') &&
        !store.activeDispatch &&
        ev.key.toLowerCase() === 'r'
      ) {
        audio.replay(store.activeMessage);
      }
    };

    window.addEventListener('keydown', onKeydown);

    return () => {
      unmounted = true;
      if (window.__voxloopSwitchChat === switchChatHook) {
        delete window.__voxloopSwitchChat;
      }
      clearHudHideTimer();
      clearHudThrottleTimer();
      clearSpeechLingerTimer();
      window.removeEventListener('keydown', onKeydown);
      window.removeEventListener('voxloop:native-state-changed', onNativeStateChanged);
      if (!store.desktopRuntime && 'serviceWorker' in navigator) {
        navigator.serviceWorker.removeEventListener('message', onSwMessage);
      }
      unlistenTauri?.();
      unlistenWindowMode?.();
      unlistenHudAction?.();
      vad.destroy();
      ptt.destroy();
      audio.destroy();
      store.destroy();
    };
  });

  function beginFloatingResize(ev: PointerEvent, dir: WindowResizeDir) {
    if (ev.button !== 0 || !store.desktopRuntime || store.settings.windowMode !== 'floating') {
      return;
    }
    ev.preventDefault();
    const platform = detectPlatform();
    if (platform === 'windows' || platform === 'macos') {
      void startTauriWindowResize(dir);
      return;
    }
    const target = ev.currentTarget as HTMLElement | null;
    try {
      target?.setPointerCapture(ev.pointerId);
    } catch {
      // Ignore if pointer capture is unsupported
    }

    const zoomScale = uiZoom > 0 ? uiZoom : 1;
    const startWidth = Math.round(window.innerWidth * zoomScale);
    const startHeight = Math.round(window.innerHeight * zoomScale);
    const offsetX = startWidth - ev.clientX * zoomScale;
    const offsetY = startHeight - ev.clientY * zoomScale;
    let rafId: number | null = null;
    let pendingW = startWidth;
    let pendingH = startHeight;
    let lastSentW = startWidth;
    let lastSentH = startHeight;
    let inFlight = false;
    let dirty = false;
    let ended = false;

    const pump = () => {
      rafId = null;
      if (inFlight || !dirty) {
        return;
      }
      const w = pendingW;
      const h = pendingH;
      dirty = false;
      if (w === lastSentW && h === lastSentH) {
        return;
      }
      inFlight = true;
      lastSentW = w;
      lastSentH = h;
      void setTauriWindowSize(w, h).finally(() => {
        inFlight = false;
        if (ended) {
          if (pendingW !== lastSentW || pendingH !== lastSentH) {
            const finalW = pendingW;
            const finalH = pendingH;
            lastSentW = finalW;
            lastSentH = finalH;
            void setTauriWindowSize(finalW, finalH);
          }
          return;
        }
        if (dirty && rafId === null) {
          rafId = window.requestAnimationFrame(pump);
        }
      });
    };

    const schedulePump = () => {
      if (!inFlight && rafId === null) {
        rafId = window.requestAnimationFrame(pump);
      }
    };

    const onMove = (moveEv: PointerEvent) => {
      const nextW =
        dir === 'East' || dir === 'SouthEast'
          ? Math.max(340, Math.min(2560, Math.round(moveEv.clientX * zoomScale + offsetX)))
          : pendingW;
      const nextH =
        dir === 'South' || dir === 'SouthEast'
          ? Math.max(460, Math.min(1800, Math.round(moveEv.clientY * zoomScale + offsetY)))
          : pendingH;
      pendingW = nextW;
      pendingH = nextH;
      if (Math.abs(nextW - lastSentW) >= 3 || Math.abs(nextH - lastSentH) >= 3) {
        dirty = true;
        schedulePump();
      }
    };

    const onUp = () => {
      ended = true;
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
        rafId = null;
      }
      if (!inFlight && (pendingW !== lastSentW || pendingH !== lastSentH)) {
        lastSentW = pendingW;
        lastSentH = pendingH;
        void setTauriWindowSize(pendingW, pendingH);
      }
    };

    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onUp);
  }
</script>

<div
  class="vi-viewport"
  data-desktop-popover={store.desktopRuntime}
  data-native-android={store.nativeAndroidRuntime}
  data-window-mode={store.desktopRuntime ? store.settings.windowMode : 'web'}
  data-view-mode={store.viewMode}
>
  <main class="vi-shell" aria-label="VoxLoop dispatch console">
    <Header
      {store}
      {isAgentSpeaking}
      {speakingAgentLabel}
      {queuedAudioCount}
      onStopPlayback={stopAgentPlayback}
    />

    {#if !store.settingsOpen && store.viewMode === 'inbox'}
      <nav class="vi-tabs" aria-label="Primary sections">
        <div class="vi-tab-seg" role="tablist" aria-label="Views">
          <button
            type="button"
            role="tab"
            class="vi-tab-btn"
            aria-selected={store.activeTab === 'queue'}
            onclick={() => store.setActiveTab('queue')}
          >
            <span>Queue</span>
            {#if store.waitingMessages.length > 0}
              <span class="vi-tab-badge waiting">{store.waitingMessages.length}</span>
            {/if}
          </button>
          <button
            type="button"
            role="tab"
            class="vi-tab-btn"
            aria-selected={store.activeTab === 'sessions'}
            onclick={() => store.setActiveTab('sessions')}
          >
            <span>Sessions</span>
            {#if store.listeningSessionsCount > 0}
              <span class="vi-tab-badge live">{store.listeningSessionsCount}</span>
            {/if}
          </button>
        </div>
      </nav>
    {/if}

    {#if store.pendingOpenUrl}
      {@const openReq = store.pendingOpenUrl}
      {@const openHost = (() => {
        try {
          return new URL(openReq.url).hostname;
        } catch {
          return openReq.url;
        }
      })()}
      <div class="vi-open-url-banner" role="region" aria-label="Open link prompt">
        <div class="vi-open-url-info">
          <div class="vi-open-url-title">
            {openReq.label?.trim() || `Open ${openHost}`}
          </div>
          <div class="vi-open-url-host" title={openReq.url}>{openHost}</div>
        </div>
        <div class="vi-open-url-actions">
          <button
            type="button"
            class="vi-mini-btn send"
            onclick={() => store.openPendingUrl()}
          >
            Open
          </button>
          <button
            type="button"
            class="vi-mini-btn"
            onclick={() => store.dismissPendingUrl()}
          >
            Dismiss
          </button>
        </div>
      </div>
    {/if}

    {#if store.settingsOpen}
      <div class="vi-settings-viewport">
        <SettingsPanel {store} {uiZoom} onSetUiZoom={(z) => void applyUiZoom(z, true)} />
      </div>
    {:else if store.viewMode === 'chat'}
      <div class="vi-main-workspace vi-chat-workspace" data-view="chat">
        <ConversationsView {store} {audio}>
          {#snippet composer()}
            <ReplyConsole
              {store}
              {ptt}
              {vad}
              {audio}
              compactChat={true}
              {nativeState}
              onCancelHandsFree={cancelHandsFree}
            />
          {/snippet}
        </ConversationsView>
      </div>
    {:else}
      <div class="vi-main-workspace" data-tab={store.activeTab}>
        {#if store.activeTab === 'sessions'}
          <div class="vi-scroll-body vi-sessions-scroll">
            <SessionsPanel {store} />
          </div>
        {:else}
          {@const hasQueueItems =
            store.messages.length > 0 || store.dispatches.length > 0 || store.unreadCount > 0}
          <div
            class="vi-inbox-scroll"
            data-has-queue={hasQueueItems ? 'true' : 'false'}
            data-thread-open={store.activeThreadPeer ? 'true' : 'false'}
          >
            <div class="vi-inbox-deck">
              {#if store.activeThreadPeer}
                <SessionThread {store} {audio} peer={store.activeThreadPeer} />
              {:else}
                <MessageDeck {store} {audio} />
              {/if}
            </div>
            <div class="vi-inbox-queue">
              <QueueList {store} />
            </div>
          </div>
        {/if}
        <div class="vi-workspace-composer">
          <ReplyConsole
            {store}
            {ptt}
            {vad}
            {audio}
            {nativeState}
            onCancelHandsFree={cancelHandsFree}
          />
        </div>
      </div>
    {/if}

    {#if store.tvRemoteOpen}
      <TvRemoteModal {store} />
    {/if}

    {#if store.lightboxAttachment}
      {@const att = store.lightboxAttachment}
      {@const attUrl = resolveAttachmentUrl(store.baseUrl, att.url)}
      <div
        class="vi-lightbox-backdrop"
        role="dialog"
        aria-modal="true"
        aria-label="Image attachment preview"
        tabindex="-1"
        onclick={(ev) => {
          if (ev.target === ev.currentTarget) {
            store.closeLightbox();
          }
        }}
        onkeydown={(ev) => {
          if (ev.key === 'Escape') {
            store.closeLightbox();
          }
        }}
      >
        <div class="vi-lightbox">
          <div class="vi-lightbox-bar">
            <span class="vi-lightbox-meta">
              {#if att.filename}
                {att.filename} ·
              {/if}
              {#if att.width && att.height}
                {att.width}×{att.height}
              {:else}
                Image
              {/if}
              {#if att.bytes > 0}
                · {formatAttachmentBytes(att.bytes)}
              {/if}
            </span>
            <div class="vi-lightbox-actions">
              {#if attUrl}
                <a
                  href={attUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  class="vi-mini-btn"
                  onclick={(ev) => {
                    if (store.desktopRuntime) {
                      ev.preventDefault();
                      void openExternalUrl(attUrl);
                    }
                  }}
                >
                  Open full size
                </a>
              {/if}
              <button
                type="button"
                class="vi-mini-btn"
                aria-label="Close image preview"
                onclick={() => store.closeLightbox()}
              >
                Close
              </button>
            </div>
          </div>
          {#if attUrl}
            <div class="vi-lightbox-stage">
              <img src={attUrl} alt="Full-size attachment preview" />
            </div>
          {/if}
        </div>
      </div>
    {/if}

    {#if store.toast}
      <div class="vi-toast" data-tone={store.toast.tone} role="status" aria-live="polite">
        <span>{store.toast.text}</span>
      </div>
    {/if}

    {#if store.desktopRuntime && store.settings.windowMode === 'floating'}
      <div
        class="vi-resize-edge-e"
        aria-hidden="true"
        onpointerdown={(ev) => beginFloatingResize(ev, 'East')}
      ></div>
      <div
        class="vi-resize-edge-s"
        aria-hidden="true"
        onpointerdown={(ev) => beginFloatingResize(ev, 'South')}
      ></div>
      <div
        class="vi-resize-grip"
        title="Drag to resize window"
        aria-hidden="true"
        onpointerdown={(ev) => beginFloatingResize(ev, 'SouthEast')}
      >
        <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round">
          <line x1="4" y1="11" x2="11" y2="4" />
          <line x1="8" y1="11" x2="11" y2="8" />
        </svg>
      </div>
    {/if}
  </main>
</div>
