/// <reference lib="webworker" />

self.addEventListener('install', (event) => {
  event.waitUntil(self.skipWaiting());
});

self.addEventListener('activate', (event) => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener('push', (event) => {
  let payload = {};

  if (event.data) {
    try {
      payload = event.data.json() || {};
    } catch {
      const text = event.data.text();
      if (text) payload = { body: text };
    }
  }

  const messageId = payload.id || payload.message_id || payload.messageId || null;
  const rawOpenUrl = typeof payload.openUrl === 'string' ? payload.openUrl.trim() : '';
  let openUrl = null;
  if (rawOpenUrl && /^https?:\/\//i.test(rawOpenUrl)) {
    try {
      const parsed = new URL(rawOpenUrl);
      if (parsed.protocol === 'http:' || parsed.protocol === 'https:') {
        openUrl = parsed.href;
      }
    } catch {
      openUrl = null;
    }
  }
  const title =
    payload.title ||
    (payload.agent_peer
      ? `${payload.agent_peer}${payload.project ? ` — ${payload.project}` : ''}`
      : 'VoxLoop');
  const body =
    payload.body || payload.spoken_text || 'An agent is waiting for your reply.';
  const targetPath = messageId ? `./?msg=${encodeURIComponent(messageId)}` : payload.url || './';

  event.waitUntil(
    self.registration.showNotification(title, {
      body,
      icon: './icon.svg',
      badge: './icon.svg',
      tag: payload.tag || (messageId ? `voxloop-${messageId}` : 'voxloop'),
      renotify: true,
      requireInteraction: openUrl ? true : payload.mode ? payload.mode === 'ask' : true,
      data: {
        messageId,
        url: targetPath,
        openUrl,
      },
    }),
  );
});

self.addEventListener('notificationclick', (event) => {
  event.notification.close();
  const data = event.notification.data || {};
  const rawOpenUrl = typeof data.openUrl === 'string' ? data.openUrl.trim() : '';
  if (rawOpenUrl && /^https?:\/\//i.test(rawOpenUrl)) {
    try {
      const parsed = new URL(rawOpenUrl);
      if (
        (parsed.protocol === 'http:' || parsed.protocol === 'https:') &&
        self.clients.openWindow
      ) {
        event.waitUntil(self.clients.openWindow(parsed.href));
        return;
      }
    } catch {
      // Fall through to opening the app window if URL parsing fails
    }
  }

  const messageId = data.messageId || null;
  const relativeUrl = data.url || (messageId ? `./?msg=${encodeURIComponent(messageId)}` : './');
  const absoluteUrl = new URL(relativeUrl, self.location.origin).href;

  event.waitUntil(
    self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((clientList) => {
      for (const client of clientList) {
        if ('focus' in client) {
          return client.focus().then((focused) => {
            if (messageId) {
              (focused || client).postMessage({
                type: 'OPEN_MESSAGE',
                messageId,
              });
            }
            return focused;
          });
        }
      }
      if (self.clients.openWindow) {
        return self.clients.openWindow(absoluteUrl);
      }
      return undefined;
    }),
  );
});
