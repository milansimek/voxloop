<script lang="ts">
  import { resolveAttachmentUrl } from '../lib/api';
  import type { AudioQueue } from '../lib/audio.svelte';
  import { countSessionConversationTurns } from '../lib/conversation';
  import type { VoxLoopStore } from '../lib/store.svelte';
  import { isSafeExternalUrl, isTauri, openExternalUrl } from '../lib/tauri';
  import {
    attachmentDisplayName,
    attachmentTypeBadge,
    attachmentVisualKind,
    formatAttachmentBytes,
    isImageAttachment,
    type AttachmentRef,
    type RoutableSession,
    type SentDispatchItem,
  } from '../lib/types';
  import AttachmentIcon from './AttachmentIcon.svelte';
  import AudioPlayer from './AudioPlayer.svelte';

  let {
    store,
    audio,
  }: {
    store: VoxLoopStore;
    audio: AudioQueue;
  } = $props();

  const dispatch = $derived(store.activeDispatch);
  const message = $derived(store.activeMessage);
  const messageNickname = $derived(
    message
      ? message.sender_nickname?.trim() || store.getSessionNickname(message.agent_peer)
      : null,
  );
  const dispatchNickname = $derived(dispatch ? store.getSessionNickname(dispatch.peer) : null);
  const activePeer = $derived(dispatch ? dispatch.peer : (message?.agent_peer ?? null));
  const activePeerTurnCount = $derived(
    activePeer ? countSessionConversationTurns(activePeer, store.messages, store.dispatches) : 0,
  );

  const safeLinks = $derived.by(() => {
    if (!message?.links?.length) return [];
    return message.links
      .map((link) => ({
        label: link.label.trim(),
        url: link.url.trim(),
      }))
      .filter((link) => link.label.length > 0 && isSafeExternalUrl(link.url));
  });

  const statusLabel = $derived.by(() => {
    if (!message) return '';
    if (message.status === 'waiting') {
      return message.mode === 'ask' ? 'Waiting for reply' : 'Notification';
    }
    if (message.status === 'replied') return 'Replied';
    if (message.status === 'dismissed') return 'Dismissed';
    return 'Expired';
  });

  const statusClass = $derived.by(() => {
    if (!message) return '';
    if (message.status === 'waiting') {
      return message.mode === 'ask' ? 'ask' : 'notify';
    }
    return message.status;
  });

  function formatReplyVia(via?: string): string {
    if (via === 'voice') return 'voice';
    if (via === 'choice') return 'quick choice';
    if (via === 'text') return 'text';
    return 'reply';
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

  function pinDispatchTarget(d: SentDispatchItem): void {
    const existing = store.sessions.find(
      (s) => s.peer === d.peer && s.source === d.source,
    );
    const target: RoutableSession = existing ?? {
      id: `${d.source}:${d.peer}`,
      peer: d.peer,
      harness: 'other',
      host: '',
      project: d.project ?? '',
      title: d.title ?? undefined,
      source: d.source,
      listening: d.delivered,
      last_seen_at: d.created_at,
    };
    store.setPinnedDispatchTarget(target);
    const label = target.nickname?.trim() ? `${target.nickname.trim()} (${d.peer})` : d.peer;
    store.showToast(`Pinned ${label} as target.`, 'info');
  }
</script>

{#snippet attachmentGallery(items: AttachmentRef[], label: string)}
  <div class="vi-att-gallery" role="group" aria-label={label}>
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

{#if dispatch}
  <section class="vi-deck" aria-label="Sent agent message">
    <div class="vi-msg-meta">
      <div class="vi-agent-id">
        <div class="vi-agent-line">
          <span class="vi-sent-tag">↗ Sent to</span>
          {#if dispatchNickname}
            <span class="vi-callsign-pill" title={`Voice callsign: ${dispatchNickname}`}>
              {dispatchNickname}
            </span>
          {/if}
          <span class="vi-agent-name">{dispatch.peer}</span>
          <span class="vi-harness-tag">{dispatch.source}</span>
        </div>
        {#if dispatch.project}
          <span class="vi-agent-host">{dispatch.project}</span>
        {/if}
        {#if dispatch.title}
          <span class="vi-session-title">{dispatch.title}</span>
        {/if}
      </div>

      <div class="vi-status-col">
        <span class="vi-status-pill {dispatch.delivered ? 'replied' : 'notify'}">
          {dispatch.delivered ? 'Delivered' : 'Queued'}
        </span>
      </div>
    </div>

    {#if dispatch.text.trim()}
      <div class="vi-msg-body">{dispatch.text}</div>
    {/if}

    {#if dispatch.attachments && dispatch.attachments.length > 0}
      {@render attachmentGallery(dispatch.attachments, 'Sent attachments')}
    {/if}

    <div class="vi-deck-actions">
      <button
        type="button"
        class="vi-thread-open-btn"
        title={`Open conversation history with ${dispatchNickname || dispatch.peer}`}
        onclick={() => store.openSessionThread(dispatch.peer)}
      >
        <svg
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
        <span>History{#if activePeerTurnCount > 0}{' '}({activePeerTurnCount}){/if}</span>
      </button>

      <div class="vi-deck-actions-right">
        {#if store.waitingMessages.length > 0}
          <button
            type="button"
            class="vi-ack-btn"
            onclick={() => store.selectMessage(store.waitingMessages[0].id)}
          >
            Back to waiting ({store.waitingMessages.length})
          </button>
        {/if}
        <button
          type="button"
          class="vi-ack-btn"
          onclick={() => pinDispatchTarget(dispatch)}
        >
          Send another
        </button>
      </div>
    </div>
  </section>
{:else if message}
  <section class="vi-deck" aria-label="Active agent message">
    <div class="vi-msg-meta">
      <div class="vi-agent-id">
        <div class="vi-agent-line">
          {#if messageNickname}
            <span class="vi-callsign-pill" title={`Voice callsign: ${messageNickname}`}>
              {messageNickname}
            </span>
          {/if}
          <span class="vi-agent-name">{message.agent_peer}</span>
          <span class="vi-harness-tag">{message.harness}</span>
        </div>
        <span class="vi-agent-host">{message.project} · {message.host}</span>
        {#if message.session_title}
          <span class="vi-session-title">{message.session_title}</span>
        {/if}
      </div>

      <div class="vi-status-col">
        <span class="vi-status-pill {statusClass}">{statusLabel}</span>
        {#if message.voice_id}
          <span class="vi-voice-pill">{message.voice_id}</span>
        {/if}
      </div>
    </div>

    {#if message.spoken_text.trim()}
      <div class="vi-msg-body">{message.spoken_text}</div>
    {/if}

    {#if message.attachments && message.attachments.length > 0}
      {@render attachmentGallery(message.attachments, 'Captured screenshot')}
    {/if}

    {#if message.audio_url || message.status === 'waiting'}
      <AudioPlayer
        {message}
        {audio}
        playbackRate={store.settings.playbackRate}
        onCycleSpeed={() => {
          store.cyclePlaybackRate();
        }}
      />
    {/if}

    {#if safeLinks.length > 0}
      <div class="vi-links" role="group" aria-label="Attached links">
        {#each safeLinks as link}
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

    {#if message.status === 'waiting' && message.mode === 'ask'}
      {#if message.choices.length > 0}
        <div class="vi-choices" role="group" aria-label="Quick reply choices">
          {#each message.choices as choice}
            <button
              type="button"
              class="vi-choice"
              disabled={store.replyBusy}
              onclick={() => void store.replyToActive(choice, 'choice')}
            >
              {choice}
            </button>
          {/each}
        </div>
      {/if}
      <div class="vi-deck-actions">
        <button
          type="button"
          class="vi-thread-open-btn"
          title={`Open conversation history with ${messageNickname || message.agent_peer}`}
          onclick={() => store.openSessionThread(message.agent_peer)}
        >
          <svg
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
          <span>History{#if activePeerTurnCount > 0}{' '}({activePeerTurnCount}){/if}</span>
        </button>

        <button
          type="button"
          class="vi-discard-btn"
          disabled={store.replyBusy}
          title="Discard this waiting question without replying"
          onclick={() => void store.dismissActive()}
        >
          <svg
            width="13"
            height="13"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <polyline points="3 6 5 6 21 6" />
            <path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6" />
            <path d="M10 11v6" />
            <path d="M14 11v6" />
            <path d="M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2" />
          </svg>
          <span>Discard</span>
        </button>
      </div>
    {:else if message.status === 'waiting' && message.mode === 'notify'}
      <div class="vi-deck-actions">
        <button
          type="button"
          class="vi-thread-open-btn"
          title={`Open conversation history with ${messageNickname || message.agent_peer}`}
          onclick={() => store.openSessionThread(message.agent_peer)}
        >
          <svg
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
          <span>History{#if activePeerTurnCount > 0}{' '}({activePeerTurnCount}){/if}</span>
        </button>

        <button
          type="button"
          class="vi-ack-btn"
          disabled={store.replyBusy}
          title="Acknowledge and dismiss this notification"
          onclick={() => void store.dismissActive()}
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
            <polyline points="20 6 9 17 4 12" />
          </svg>
          <span>Acknowledge</span>
        </button>
      </div>
    {:else}
      {#if message.status === 'replied' && (message.reply_text || (message.reply_attachments && message.reply_attachments.length > 0))}
        <div class="vi-replied-box" role="status">
          <strong>Sent via {formatReplyVia(message.reply_via)}</strong>
          {#if message.reply_text}
            <span>“{message.reply_text}”</span>
          {/if}
          {#if message.reply_attachments && message.reply_attachments.length > 0}
            {@render attachmentGallery(message.reply_attachments, 'Reply attachments')}
          {/if}
        </div>
      {/if}
      <div class="vi-deck-actions">
        <button
          type="button"
          class="vi-thread-open-btn"
          title={`Open conversation history with ${messageNickname || message.agent_peer}`}
          onclick={() => store.openSessionThread(message.agent_peer)}
        >
          <svg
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
          <span>History{#if activePeerTurnCount > 0}{' '}({activePeerTurnCount}){/if}</span>
        </button>
      </div>
    {/if}
  </section>
{:else}
  <section class="vi-empty" aria-label="Empty inbox">
    <div class="vi-empty-icon" aria-hidden="true">
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
        <path d="M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z" />
        <path d="M19 10v2a7 7 0 0 1-14 0v-2" />
        <line x1="12" y1="19" x2="12" y2="23" />
        <line x1="8" y1="23" x2="16" y2="23" />
      </svg>
    </div>
    <h2>No agent messages yet</h2>
    <p>
      When a coding agent calls <code>voxloop ask --wait</code>, its spoken question will appear here.
      You can also hold to talk below to send a message to any active agent.
    </p>
  </section>
{/if}
