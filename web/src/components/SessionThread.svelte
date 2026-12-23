<script lang="ts">
  import { tick } from 'svelte';
  import { resolveAttachmentUrl } from '../lib/api';
  import { formatTime, type AudioQueue } from '../lib/audio.svelte';
  import {
    buildSessionConversation,
    resolveSessionDisplayMeta,
    type ConversationTurn,
  } from '../lib/conversation';
  import type { VoxLoopStore } from '../lib/store.svelte';
  import { isSafeExternalUrl, isTauri, openExternalUrl } from '../lib/tauri';
  import {
    attachmentDisplayName,
    attachmentTypeBadge,
    attachmentVisualKind,
    formatAttachmentBytes,
    isImageAttachment,
    type AttachmentRef,
    type VoiceMessage,
  } from '../lib/types';
  import AttachmentIcon from './AttachmentIcon.svelte';

  let {
    store,
    audio,
    peer,
    embedded = false,
    backLabel = 'Queue',
    onBack,
  }: {
    store: VoxLoopStore;
    audio: AudioQueue;
    peer: string;
    embedded?: boolean;
    backLabel?: string;
    onBack?: () => void;
  } = $props();

  const showBackButton = $derived(!embedded || Boolean(onBack));

  function handleBack(): void {
    if (onBack) {
      onBack();
    } else {
      store.closeSessionThread();
    }
  }

  let timelineEl = $state<HTMLDivElement | null>(null);
  let lastScrolledPeer = '';
  let lastTurnCount = 0;
  let lastTailSignature = '';
  // Track whether the user is pinned near the bottom BEFORE new messages inflate scrollHeight.
  let pinnedToBottom = true;

  const meta = $derived(
    resolveSessionDisplayMeta(
      peer,
      store.sessions,
      store.messages,
      store.dispatches,
      store.sessionNicknames,
    ),
  );

  const turns = $derived(buildSessionConversation(peer, store.messages, store.dispatches));
  const isHardPinned = $derived(store.hardPinnedSession?.peer === peer);

  function handleToggleHardPin(): void {
    store.togglePinSession(store.getRoutableSessionForPeer(peer));
  }

  const subtitle = $derived.by(() => {
    const parts: string[] = [];
    if (meta.peer && meta.peer !== meta.title) {
      parts.push(meta.peer);
    }
    if (meta.project && meta.project !== meta.title && meta.project !== meta.peer) {
      parts.push(meta.project);
    }
    if (meta.host) {
      parts.push(meta.host);
    }
    return parts.join(' · ');
  });

  function isNearBottom(el: HTMLElement): boolean {
    return el.scrollHeight - el.scrollTop - el.clientHeight <= 140;
  }

  function handleTimelineScroll(): void {
    if (!timelineEl) return;
    pinnedToBottom = isNearBottom(timelineEl);
  }

  function scrollTimelineToBottom(behavior: ScrollBehavior): void {
    void tick().then(() => {
      if (!timelineEl) return;
      timelineEl.scrollTo({
        top: timelineEl.scrollHeight,
        behavior,
      });
      // Follow up one animation frame later in case audio controls / wrapping / images expand height.
      requestAnimationFrame(() => {
        if (!timelineEl || !pinnedToBottom) return;
        timelineEl.scrollTo({
          top: timelineEl.scrollHeight,
          behavior: 'instant',
        });
      });
    });
  }

  $effect(() => {
    const currentPeer = peer;
    const count = turns.length;
    const lastTurn = count > 0 ? turns[count - 1] : null;
    const tailSignature = lastTurn
      ? `${lastTurn.key}:${lastTurn.kind}:${lastTurn.timestamp}:${lastTurn.kind === 'agent' ? `${lastTurn.message.status}:${lastTurn.message.reply_text ?? ''}:${lastTurn.message.attachments?.length ?? 0}` : lastTurn.text}`
      : '';
    const peerChanged = currentPeer !== lastScrolledPeer;
    const grew = count > lastTurnCount;
    const tailUpdated = !peerChanged && tailSignature !== lastTailSignature && tailSignature.length > 0;
    const el = timelineEl;
    if (!el) return;

    if (peerChanged) {
      pinnedToBottom = true;
    }

    const shouldScroll =
      peerChanged ||
      ((grew || tailUpdated) && (pinnedToBottom || lastTurn?.kind === 'user'));

    lastScrolledPeer = currentPeer;
    lastTurnCount = count;
    lastTailSignature = tailSignature;

    if (!shouldScroll) return;

    pinnedToBottom = true;
    scrollTimelineToBottom(peerChanged ? 'instant' : 'smooth');
  });

  function dayKey(iso: string): string {
    const ts = Date.parse(iso);
    if (Number.isNaN(ts)) return '';
    const d = new Date(ts);
    return `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
  }

  function formatDayLabel(iso: string): string {
    const ts = Date.parse(iso);
    if (Number.isNaN(ts)) return '';
    const d = new Date(ts);
    const now = new Date();
    const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
    const startOfDate = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
    const diffDays = Math.round((startOfToday - startOfDate) / 86_400_000);
    if (diffDays === 0) return 'Today';
    if (diffDays === 1) return 'Yesterday';
    return d.toLocaleDateString(undefined, {
      month: 'short',
      day: 'numeric',
      ...(d.getFullYear() !== now.getFullYear() ? { year: 'numeric' } : {}),
    });
  }

  function formatClock(iso: string): string {
    const ts = Date.parse(iso);
    if (Number.isNaN(ts)) return '';
    return new Date(ts).toLocaleTimeString(undefined, {
      hour: '2-digit',
      minute: '2-digit',
    });
  }

  function safeMessageLinks(msg: VoiceMessage): Array<{ label: string; url: string }> {
    if (!msg.links?.length) return [];
    return msg.links
      .map((link) => ({ label: link.label.trim(), url: link.url.trim() }))
      .filter((link) => link.label.length > 0 && isSafeExternalUrl(link.url));
  }

  function formatViaLabel(via?: string): string {
    if (via === 'voice') return 'Voice';
    if (via === 'choice') return 'Quick choice';
    if (via === 'text') return 'Text';
    return '';
  }

  function formatAttachmentMeta(att: AttachmentRef): string {
    if (att.width && att.height) {
      return `${att.width}×${att.height}`;
    }
    if (att.bytes > 0) {
      return formatAttachmentBytes(att.bytes);
    }
    return isImageAttachment(att) ? 'Image' : attachmentTypeBadge(att);
  }

  function formatFileTooltip(att: AttachmentRef): string {
    const parts = [attachmentDisplayName(att)];
    const mime = att.mime?.trim();
    if (mime) parts.push(mime);
    if (att.bytes > 0) parts.push(formatAttachmentBytes(att.bytes));
    return parts.join(' · ');
  }

  function showDayDivider(list: ConversationTurn[], index: number): boolean {
    if (index === 0) return true;
    return dayKey(list[index].timestamp) !== dayKey(list[index - 1].timestamp);
  }
</script>

{#snippet attachmentGallery(items: AttachmentRef[], label: string)}
  <div class="vi-att-gallery vi-thread-att-gallery" role="group" aria-label={label}>
    {#each items as att (att.id)}
      {@const src = resolveAttachmentUrl(store.baseUrl, att.url)}
      {#if src}
        {#if isImageAttachment(att)}
          <button
            type="button"
            class="vi-att-card"
            title={`Open full image: ${attachmentDisplayName(att)} (${formatAttachmentMeta(att)})`}
            onclick={() => store.openLightbox(att)}
          >
            <img src={src} alt={`Attachment ${attachmentDisplayName(att)}`} />
          </button>
        {:else}
          {@const displayName = attachmentDisplayName(att)}
          <a
            href={src}
            target="_blank"
            rel="noopener noreferrer"
            class="vi-att-file-pill"
            title={formatFileTooltip(att)}
            onclick={(e) => {
              if (isTauri()) {
                e.preventDefault();
                void openExternalUrl(src);
              }
            }}
          >
            <span class="vi-att-file-pill-icon" aria-hidden="true">
              <AttachmentIcon kind={attachmentVisualKind(att)} size={15} />
            </span>
            <span class="vi-att-file-pill-body">
              <span class="vi-att-file-pill-name">{displayName}</span>
              <span class="vi-att-file-pill-meta">
                <span class="vi-att-file-type-tag">{attachmentTypeBadge(att)}</span>
                {#if att.bytes > 0}
                  <span class="vi-att-file-size">{formatAttachmentBytes(att.bytes)}</span>
                {/if}
              </span>
            </span>
          </a>
        {/if}
      {/if}
    {/each}
  </div>
{/snippet}

<section class="vi-thread" aria-label={`Conversation with ${meta.title}`}>
  <header class="vi-thread-head">
    {#if showBackButton}
      <button
        type="button"
        class="vi-thread-back"
        onclick={handleBack}
        title={onBack ? `Return to ${backLabel}` : 'Return to global queue'}
      >
        <svg
          width="13"
          height="13"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2.2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <polyline points="15 18 9 12 15 6" />
        </svg>
        <span>{backLabel}</span>
      </button>
    {/if}

    <div class="vi-thread-identity">
      <div class="vi-thread-title-row">
        <span
          class="vi-session-dot"
          data-listening={meta.listening}
          title={meta.listening ? 'Listening' : 'Idle'}
          aria-hidden="true"
        ></span>
        {#if meta.nickname}
          <span class="vi-callsign-pill">{meta.nickname}</span>
        {/if}
        <strong class="vi-thread-title" title={meta.title}>{meta.title}</strong>
        {#if meta.harness}
          <span class="vi-harness-tag">{meta.harness}</span>
        {/if}
      </div>
      {#if subtitle}
        <div class="vi-thread-sub" title={subtitle}>{subtitle}</div>
      {/if}
    </div>

    <button
      type="button"
      class="vi-thread-pin-btn"
      aria-pressed={isHardPinned}
      title={isHardPinned
        ? 'Pinned — all voice & messages go here. Click to unpin.'
        : `Pin ${meta.nickname || meta.title} so all voice & messages go here`}
      onclick={handleToggleHardPin}
    >
      <svg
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
      <span>{isHardPinned ? 'Pinned' : 'Pin'}</span>
    </button>

    <span class="vi-thread-count" title={`${turns.length} ${turns.length === 1 ? 'message' : 'messages'} in this conversation`}>
      {turns.length}
    </span>
  </header>

  <div
    class="vi-thread-timeline"
    bind:this={timelineEl}
    onscroll={handleTimelineScroll}
    role="log"
    aria-live="polite"
    aria-label="Session conversation history"
  >
    {#if turns.length === 0}
      <div class="vi-thread-empty">
        <div class="vi-empty-icon" aria-hidden="true">
          <svg
            width="18"
            height="18"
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
        <h3>No voice history yet</h3>
        <p>Hold to talk or type below to message {meta.nickname || meta.title}.</p>
        {#if showBackButton}
          <button
            type="button"
            class="vi-mini-btn"
            onclick={handleBack}
          >
            Back to {backLabel.toLowerCase()}
          </button>
        {/if}
      </div>
    {:else}
      {#each turns as turn, idx (turn.key)}
        {#if showDayDivider(turns, idx)}
          {@const dayLabel = formatDayLabel(turn.timestamp)}
          {#if dayLabel}
            <div class="vi-thread-day" role="separator">
              <span>{dayLabel}</span>
            </div>
          {/if}
        {/if}

        {#if turn.kind === 'agent'}
          {@const msg = turn.message}
          {@const isCurrentAudio = audio.currentMessageId === msg.id}
          {@const isPlaying = isCurrentAudio && audio.isPlaying}
          {@const isBodyActive = isCurrentAudio && audio.currentPhase === 'body'}
          {@const totalDurationSec =
            isBodyActive && audio.duration > 0
              ? audio.duration
              : msg.duration_ms
                ? msg.duration_ms / 1000
                : 0}
          {@const progress = isBodyActive ? audio.progress : 0}
          {@const links = safeMessageLinks(msg)}
          {@const isWaiting = msg.status === 'waiting'}
          {@const hasAudio = Boolean(
            msg.audio_url || (isCurrentAudio && audio.currentPhase === 'awaiting_body'),
          )}
          {@const hasNotifyAck = isWaiting && msg.mode === 'notify'}
          {@const hasSideRail = hasAudio || hasNotifyAck}

          <div class="vi-chat-row agent">
            <article
              class="vi-chat-bubble agent"
              class:is-waiting={isWaiting}
              class:has-side={hasSideRail}
              class:has-audio={hasAudio}
            >
              <div class="vi-chat-main">
                {#if msg.spoken_text.trim()}
                  <div class="vi-chat-text">{msg.spoken_text}</div>
                {/if}

                {#if msg.attachments && msg.attachments.length > 0}
                  {@render attachmentGallery(msg.attachments, 'Captured screenshot')}
                {/if}

                {#if links.length > 0}
                  <div class="vi-links" role="group" aria-label="Attached links">
                    {#each links as link}
                      <a
                        href={link.url}
                        target="_blank"
                        rel="noopener noreferrer"
                        class="vi-link-btn"
                        title={link.url}
                        onclick={(e) => {
                          if (isTauri()) {
                            e.preventDefault();
                            void openExternalUrl(link.url);
                          }
                        }}
                      >
                        <svg
                          class="vi-link-icon"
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
                          <polyline points="7 7 17 7 17 17" />
                        </svg>
                        <span class="vi-link-label">{link.label}</span>
                      </a>
                    {/each}
                  </div>
                {/if}

                {#if isWaiting && msg.mode === 'ask' && msg.choices.length > 0}
                  <div class="vi-choices" role="group" aria-label="Quick reply choices">
                    {#each msg.choices as choice}
                      <button
                        type="button"
                        class="vi-choice"
                        disabled={store.replyBusy}
                        onclick={() => void store.replyToMessage(msg.id, choice, 'choice')}
                      >
                        {choice}
                      </button>
                    {/each}
                  </div>
                {/if}
              </div>

              {#if hasSideRail}
                <div class="vi-chat-side">
                  {#if hasAudio}
                    {@const ringCirc = 2 * Math.PI * 16}
                    {@const ringOffset = ringCirc * (1 - Math.max(0, Math.min(1, progress)))}
                    <div class="vi-chat-audio" data-playing={isPlaying ? 'true' : undefined}>
                      <button
                        type="button"
                        class="vi-chat-play-btn"
                        data-playing={isPlaying ? 'true' : undefined}
                        disabled={!msg.audio_url}
                        aria-label={isPlaying ? 'Pause voice message' : 'Play voice message'}
                        onclick={() => audio.togglePlay(msg)}
                      >
                        {#if isBodyActive && progress > 0}
                          <svg class="vi-chat-play-ring" viewBox="0 0 36 36" aria-hidden="true">
                            <circle class="vi-chat-play-ring-track" cx="18" cy="18" r="16" />
                            <circle
                              class="vi-chat-play-ring-fill"
                              cx="18"
                              cy="18"
                              r="16"
                              stroke-dasharray={ringCirc}
                              stroke-dashoffset={ringOffset}
                            />
                          </svg>
                        {/if}
                        {#if isPlaying}
                          <svg width="11" height="11" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                            <rect x="6" y="5" width="4.5" height="14" rx="1" />
                            <rect x="13.5" y="5" width="4.5" height="14" rx="1" />
                          </svg>
                        {:else}
                          <svg width="11" height="11" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                            <path d="M8 5.14v13.72a1 1 0 0 0 1.53.85l10.9-6.86a1 1 0 0 0 0-1.7L9.53 4.29A1 1 0 0 0 8 5.14z" />
                          </svg>
                        {/if}
                      </button>

                      <span class="vi-chat-duration">
                        {#if isBodyActive && audio.duration > 0}
                          {formatTime(audio.currentTime)}/{formatTime(audio.duration)}
                        {:else if totalDurationSec > 0}
                          {formatTime(totalDurationSec)}
                        {:else}
                          Play
                        {/if}
                      </span>
                    </div>
                  {/if}

                  {#if hasNotifyAck}
                    <div class="vi-chat-actions">
                      <button
                        type="button"
                        class="vi-ack-btn"
                        disabled={store.replyBusy}
                        onclick={() => void store.dismissMessage(msg.id)}
                      >
                        <svg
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
                          <polyline points="20 6 9 17 4 12" />
                        </svg>
                        <span>Acknowledge</span>
                      </button>
                    </div>
                  {/if}
                </div>
              {/if}

              <div class="vi-chat-meta">
                <span class="vi-chat-time">{formatClock(msg.created_at)}</span>
                {#if isWaiting}
                  <span class="vi-chat-sep" aria-hidden="true">·</span>
                  <span class="vi-chat-status-badge" data-mode={msg.mode}>
                    {msg.mode === 'ask' ? 'Waiting for reply' : 'Notification'}
                  </span>
                {:else if msg.status === 'dismissed'}
                  <span class="vi-chat-sep" aria-hidden="true">·</span>
                  <span class="vi-chat-flag">Read</span>
                {:else if msg.status === 'expired'}
                  <span class="vi-chat-sep" aria-hidden="true">·</span>
                  <span class="vi-chat-flag">Expired</span>
                {/if}
                {#if isWaiting && msg.mode === 'ask'}
                  <button
                    type="button"
                    class="vi-discard-btn vi-chat-inline-discard"
                    disabled={store.replyBusy}
                    onclick={() => void store.dismissMessage(msg.id)}
                  >
                    Discard
                  </button>
                {/if}
              </div>
            </article>
          </div>
        {:else}
          {@const viaLabel = formatViaLabel(turn.via)}
          <div class="vi-chat-row user">
            <article class="vi-chat-bubble user">
              {#if turn.replyToSnippet}
                <div class="vi-chat-quote" title={turn.replyToSnippet}>
                  Re: {turn.replyToSnippet}
                </div>
              {/if}

              {#if turn.text}
                <div class="vi-chat-text">{turn.text}</div>
              {/if}

              {#if turn.attachments.length > 0}
                {@render attachmentGallery(turn.attachments, 'Sent attachments')}
              {/if}

              <div class="vi-chat-meta user">
                {#if viaLabel}
                  <span class="vi-chat-flag">{viaLabel}</span>
                {/if}
                {#if turn.delivered === false}
                  <span class="vi-chat-flag queued">Queued</span>
                {:else if turn.delivered === true}
                  <span class="vi-chat-flag delivered">Delivered</span>
                {/if}
                <span class="vi-chat-time">{formatClock(turn.timestamp)}</span>
              </div>
            </article>
          </div>
        {/if}
      {/each}
    {/if}
  </div>
</section>
