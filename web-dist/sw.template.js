const CACHE = 'fedivers-shell-__VERSION__';
const BASE = '/';
const ASSETS = [
  BASE,
  BASE + 'index.html',
  BASE + 'manifest.json',
  BASE + 'icon.svg',
  BASE + 'icon-192.png',
  BASE + 'icon-512.png',
  BASE + 'pkg/fedivers_web.js',
  BASE + 'pkg/fedivers_web_bg.wasm',
];
const SHELL_PATHS = new Set([
  '/',
  '/index.html',
  '/manifest.json',
  '/confirm.html',
  '/icon.svg',
  '/icon-192.png',
  '/icon-512.png',
]);

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches.open(CACHE)
      .then((cache) => cache.addAll(ASSETS))
      .then(() => self.skipWaiting())
  );
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((key) => key !== CACHE).map((key) => caches.delete(key))))
      .then(() => self.clients.claim())
  );
});

self.addEventListener('fetch', (event) => {
  const url = new URL(event.request.url);
  if (event.request.method !== 'GET' || url.origin !== self.location.origin) return;
  const isPkgAsset = url.pathname.startsWith('/pkg/');
  if (!SHELL_PATHS.has(url.pathname) && !isPkgAsset) return;
  if (url.pathname === '/confirm.html') return;
  event.respondWith(
    caches.match(event.request, { ignoreSearch: true }).then((cached) => {
      if (cached) return cached;
      return fetch(event.request)
        .then((response) => {
          if (response.ok && (SHELL_PATHS.has(url.pathname) || isPkgAsset)) {
            const copy = response.clone();
            caches.open(CACHE).then((cache) => cache.put(event.request, copy));
          }
          return response;
        })
        .catch(() => caches.match('/index.html'));
    })
  );
});
