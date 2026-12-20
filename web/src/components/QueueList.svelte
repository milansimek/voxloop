<script lang="ts">
  import { buildSessionHistoryOptions } from '../lib/conversation';
  import { compareCreatedDesc, type VoxLoopStore } from '../lib/store.svelte';
  import {
    attachmentDisplayName,
    attachmentTypeBadge,
    formatAttachmentBytes,
    isImageAttachment,
    type AttachmentRef,
    type SentDispatchItem,
    type VoiceMessage,
  } from '../lib/types';

  let { store }: { store: VoxLoopStore } = $props();

  const MAX_VISIBLE_ITEMS = 60;

  type QueueEntry =
    | { kind: 'message'; key: string; sortAt: string; message: VoiceMessage }
    | { kind: 'dispatch'; key: string; sortAt: string; dispatch: SentDispatchItem };

  const visibleItems = $derived.by((): QueueEntry[] => {
    const waitingEntries: QueueEntry[] = store.messages
      .filter((message) => message.status === 'waiting')
      .sort((a, b) => compareCreatedDesc(a.created_at, b.created_at))
      .map((message) => ({
        kind: 'message',
        key: `msg:${message.id}`,
        sortAt: message.created_at,
        message,
      }));

    const recentEntries: QueueEntry[] = [
      ...store.messages
        .filter((message) => message.status !== 'waiting')
        .map(
          (message): QueueEntry => ({
            kind: 'message',
            key: `msg:${message.id}`,
            sortAt: message.created_at,
            message,
          }),
        ),
      ...store.dispatches.map(
        (dispatch): QueueEntry => ({
          kind: 'dispatch',
          key: `disp:${dispatch.id}`,
          sortAt: dispatch.created_at,
          dispatch,
        }),
      ),
    ].sort((a, b) => compareCreatedDesc(a.sortAt, b.sortAt));

    const recentLimit = Math.max(0, MAX_VISIBLE_ITEMS - waitingEntries.length);
    return [...waitingEntries, ...recentEntries.slice(0, recentLimit)];
  });

  const recentCount = $derived(store.resolvedMessages.length + store.dispatches.length);
  const hasUnread = $derived(store.unreadCount > 0 || store.waitingMessages.length > 0);
  const sessionOptions = $derived(
    buildSessionHistoryOptions(
      store.sessions,
      store.messages,
      store.dispatches,
      store.sessionNicknames,
    ),
  );

  function handleSessionSelect(ev: Event): void {
    const select = ev.currentTarget as HTMLSelectElement;
    const peer = select.value;
    if (peer) {
      store.openSessionThread(peer);
    } else {
      store.closeSessionThread();
    }
  }

  function dotClass(msg: VoiceMessage): string {
    if (msg.status === 'waiting') {
      return msg.mode === 'notify' ? 'notify' : '';
    }
    return msg.status;
  }

  function relativeAge(iso: string): string {
    const ts = Date.parse(iso);
    if (Number.isNaN(ts)) return '';
    const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
    if (diffSec < 45) return 'now';
    const mins = Math.floor(diffSec / 60);
    if (mins < 60) return `${mins}m`;
    const hours = Math.floor(mins / 60);
    if (hours < 24) return `${hours}h`;
    const days = Math.floor(hours / 24);
    return `${days}d`;
  }
  function allImageAttachments(atts: AttachmentRef[]): boolean {
    return atts.length > 0 && atts.every((att) => isImageAttachment(att));
  }

  function summarizeSentAttachments(atts: AttachmentRef[]): string {
    if (atts.length === 1) {
      const only = atts[0];
      if (isImageAttachment(only)) return '1 image sent';
      const size = only.bytes > 0 ? ` (${formatAttachmentBytes(only.bytes)})` : '';
      return `${attachmentDisplayName(only)}${size}`;
    }
    if (allImageAttachments(atts)) {
      return `${atts.length} images sent`;
    }
    if (atts.every((att) => !isImageAttachment(att))) {
      return `${atts.length} files sent`;
    }
    return `${atts.length} attachments sent`;
  }

  function attachmentPillLabel(atts: AttachmentRef[]): string {
    if (atts.length === 1 && !isImageAttachment(atts[0])) {
      return attachmentTypeBadge(atts[0]);
    }
    return String(atts.length);
  }

  function attachmentPillTitle(atts: AttachmentRef[], inReply: boolean): string {
    const suffix = inReply ? ' in reply' : '';
    if (allImageAttachments(atts)) {
      return `${atts.length} ${atts.length === 1 ? 'image' : 'images'} attached${suffix}`;
    }
    const names = atts.map((att) => attachmentDisplayName(att)).join(', ');
    const noun = atts.every((att) => !isImageAttachment(att))
      ? atts.length === 1
        ? 'file'
        : 'files'
      : atts.length === 1
        ? 'attachment'
        : 'attachments';
    return `${atts.length} ${noun} attached${suffix}: ${names}`;
  }
</script>

{#if visibleItems.length > 0 || hasUnread}
  <section class="vi-queue" aria-label="Message queue">
    <div class="vi-queue-head">
      <div class="vi-queue-head-meta">
        <span class="vi-queue-label">Queue</span>
        <span class="vi-queue-counts">
          {store.waitingMessages.length} waiting{#if store.dispatches.length > 0 && store.resolvedMessages.length === 0} · {store.dispatches.length}<span class="vi-queue-count-word"> sent</span>{:else if recentCount > 0} · {recentCount}<span class="vi-queue-count-word"> recent</span>{#if store.dispatches.length > 0 && !hasUnread} <span class="vi-queue-count-word">({store.dispatches.length} sent)</span>{/if}{/if}
        </span>
      </div>
      <div class="vi-queue-head-actions">
        {#if sessionOptions.length > 0}
          <select
            class="vi-queue-session-select"
            aria-label="Open session conversation thread"
            value={store.activeThreadPeer ?? ''}
            onchange={handleSessionSelect}
          >
            <option value="">Threads</option>
            {#each sessionOptions as opt (opt.peer)}
              <option value={opt.peer}>
                {opt.label}{opt.turnCount > 0 ? ` (${opt.turnCount})` : ''}
              </option>
            {/each}
          </select>
        {/if}
        {#if hasUnread}
          <button
            type="button"
            class="vi-queue-mark-all"
            disabled={store.markingAllRead || !store.canCompose}
            onclick={() => void store.markAllMessagesRead()}
            title="Mark all waiting messages as read"
          >
            {store.markingAllRead ? 'Marking…' : 'Mark all read'}
          </button>
        {/if}
      </div>
    </div>

    {#each visibleItems as item (item.key)}
      {#if item.kind === 'message'}
        {@const msg = item.message}
        {@const nick = msg.sender_nickname?.trim() || store.getSessionNickname(msg.agent_peer)}
        {@const isSelected = !store.activeDispatch && store.activeMessage?.id === msg.id}
        {@const isWaiting = msg.status === 'waiting'}
        <div
          class="vi-queue-item"
          class:is-waiting={isWaiting}
          data-current={isSelected ? 'true' : undefined}
        >
          <button
            type="button"
            class="vi-queue-select"
            aria-current={isSelected ? 'true' : undefined}
            onclick={() => store.selectMessage(msg.id)}
          >
            <div class="vi-queue-left">
              <span class="vi-q-dot {dotClass(msg)}" aria-hidden="true"></span>
              <div class="vi-q-copy">
                <span class="vi-q-title">
                  {#if nick}
                    <span class="vi-q-callsign">{nick}</span>
                    <span class="vi-q-sep" aria-hidden="true">·</span>
                  {/if}
                  <span class="vi-q-peer">{msg.agent_peer}</span>
                </span>
                <span class="vi-q-snippet">
                  {msg.spoken_text}
                  {#if msg.reply_attachments && msg.reply_attachments.length > 0}
                    {@const replyAtts = msg.reply_attachments}
                    <span class="vi-q-att-pill" title={attachmentPillTitle(replyAtts, true)}>
                      {#if allImageAttachments(replyAtts)}
                        <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                          <rect x="3" y="3" width="18" height="18" rx="2" />
                          <circle cx="8.5" cy="8.5" r="1.5" />
                          <polyline points="21 15 16 10 5 21" />
                        </svg>
                      {:else}
                        <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                          <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" />
                        </svg>
                      {/if}
                      {attachmentPillLabel(replyAtts)}
                    </span>
                  {/if}
                </span>
              </div>
            </div>

            <div class="vi-q-right">
              {#if isWaiting}
                <span class="vi-q-pill {msg.mode === 'ask' ? 'ask' : 'notify'}">
                  {msg.mode === 'ask' ? 'Needs reply' : 'Unread'}
                </span>
                <span class="vi-q-meta-line">
                  <span class="vi-q-proj">{msg.project}</span>
                  <span class="vi-q-age">{relativeAge(msg.created_at)}</span>
                </span>
              {:else}
                <span class="vi-q-proj">{msg.project}</span>
                <span class="vi-q-age">{relativeAge(msg.created_at)}</span>
              {/if}
            </div>
          </button>

          {#if isWaiting}
            <button
              type="button"
              class="vi-q-read-btn"
              disabled={store.replyBusy || store.markingAllRead}
              title={msg.mode === 'ask' ? 'Dismiss and mark read' : 'Mark read'}
              aria-label={msg.mode === 'ask'
                ? `Mark question from ${nick || msg.agent_peer} read`
                : `Mark notification from ${nick || msg.agent_peer} read`}
              onclick={(e) => {
                e.stopPropagation();
                void store.dismissMessage(msg.id);
              }}
            >
              <svg
                width="13"
                height="13"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="2.4"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <polyline points="20 6 9 17 4 12" />
              </svg>
            </button>
          {/if}
        </div>
      {:else}
        {@const d = item.dispatch}
        {@const nick = store.getSessionNickname(d.peer)}
        {@const isSelected = store.activeDispatch?.id === d.id}
        <div
          class="vi-queue-item"
          data-current={isSelected ? 'true' : undefined}
        >
          <button
            type="button"
            class="vi-queue-select"
            aria-current={isSelected ? 'true' : undefined}
            onclick={() => store.selectDispatch(d.id)}
          >
            <div class="vi-queue-left">
              <span
                class="vi-q-dir {d.delivered ? 'delivered' : 'queued'}"
                aria-hidden="true"
              >↗</span>
              <div class="vi-q-copy">
                <span class="vi-q-title">
                  {#if nick}
                    <span class="vi-q-prefix">To</span>
                    <span class="vi-q-callsign">{nick}</span>
                    <span class="vi-q-sep" aria-hidden="true">·</span>
                    <span class="vi-q-peer">{d.peer}</span>
                  {:else}
                    <span class="vi-q-peer">To {d.peer}</span>
                  {/if}
                </span>
                <span class="vi-q-snippet">
                  {#if d.text.trim()}
                    {d.text}
                  {:else if d.attachments && d.attachments.length > 0}
                    {summarizeSentAttachments(d.attachments)}
                  {/if}
                  {#if d.attachments && d.attachments.length > 0}
                    {@const dispAtts = d.attachments}
                    <span class="vi-q-att-pill" title={attachmentPillTitle(dispAtts, false)}>
                      {#if allImageAttachments(dispAtts)}
                        <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                          <rect x="3" y="3" width="18" height="18" rx="2" />
                          <circle cx="8.5" cy="8.5" r="1.5" />
                          <polyline points="21 15 16 10 5 21" />
                        </svg>
                      {:else}
                        <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                          <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" />
                        </svg>
                      {/if}
                      {attachmentPillLabel(dispAtts)}
                    </span>
                  {/if}
                </span>
              </div>
            </div>

            <div class="vi-q-right">
              <span class="vi-q-proj">{d.project || d.source}</span>
              <span class="vi-q-age">
                <span class="vi-q-status {d.delivered ? 'delivered' : 'queued'}">
                  {d.delivered ? 'Delivered' : 'Queued'}
                </span>
                · {relativeAge(d.created_at)}
              </span>
            </div>
          </button>
        </div>
      {/if}
    {/each}
  </section>
{:else}
  <section class="vi-queue-empty-pane" aria-label="Message queue">
    <div class="vi-queue-head">
      <div class="vi-queue-head-meta">
        <span class="vi-queue-label">Queue</span>
        <span class="vi-queue-counts">0 waiting</span>
      </div>
    </div>
    <div class="vi-queue-empty-note">
      Incoming questions, alerts, and sent messages appear here.
    </div>
  </section>
{/if}
