// Service worker transitoire pour l'ancien scope /app/.
// Il nettoie les caches, redirige les onglets vers / et se désinscrit.
self.addEventListener('install', () => self.skipWaiting());

self.addEventListener('activate', (event) => {
  event.waitUntil((async () => {
    try {
      const keys = await caches.keys();
      await Promise.all(keys.map((key) => caches.delete(key)));
    } catch (_) {}
    try {
      const clients = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
      for (const client of clients) {
        try {
          const url = new URL(client.url);
          if (url.pathname === '/app' || url.pathname.startsWith('/app/')) {
            client.navigate(url.origin + '/' + url.search);
          }
        } catch (_) {}
      }
    } catch (_) {}
    await self.registration.unregister();
  })());
});

self.addEventListener('fetch', () => {});
