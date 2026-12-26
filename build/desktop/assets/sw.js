const AION_CACHE = 'aion-static-v1';
self.addEventListener('install', (e) => {
  e.waitUntil(caches.open(AION_CACHE).then((c) => c.addAll(['/'])).catch(() => {}));
  self.skipWaiting();
});
self.addEventListener('activate', (e) => {
  e.waitUntil(self.clients.claim());
});
self.addEventListener('fetch', (e) => {
  if (e.request.method !== 'GET') return;
  const url = new URL(e.request.url);
  if (url.pathname.startsWith('/v1/') || url.pathname.startsWith('/__aion/')) return;
  if (/\.(wasm|js|css|png|jpg|jpeg|svg|ico|woff2?)$/i.test(url.pathname)) {
    e.respondWith(
      caches.match(e.request).then((hit) => hit || fetch(e.request).then((res) => {
        const clone = res.clone();
        caches.open(AION_CACHE).then((c) => c.put(e.request, clone)).catch(() => {});
        return res;
      }))
    );
    return;
  }
  e.respondWith(fetch(e.request).catch(() => caches.match(e.request)));
});
