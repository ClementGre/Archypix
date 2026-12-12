// Archypix service worker (feature 41 §5.2). Every path derives from the registration scope, so the
// app works under any prefix. Only the app shell is cached: API calls, presigned picture URLs and
// every cross-origin request go straight to the network.
const VERSION = 'v1'
const SHELL = `archypix-shell-${VERSION}`
const INBOX = 'archypix-share-inbox'
const scope = new URL(self.registration.scope)
const at = (path) => new URL(path, scope).href

self.addEventListener('install', (event) => {
    event.waitUntil(caches.open(SHELL).then((c) => c.add(at('./'))).then(() => self.skipWaiting()))
})

self.addEventListener('activate', (event) => {
    event.waitUntil(
        caches.keys()
            .then((keys) => Promise.all(keys.filter((k) => k.startsWith('archypix-shell-') && k !== SHELL).map((k) => caches.delete(k))))
            .then(() => self.clients.claim()),
    )
})

self.addEventListener('fetch', (event) => {
    const req = event.request
    const url = new URL(req.url)
    if (url.origin !== scope.origin || !url.href.startsWith(scope.href)) return
    // A backend proxied on the same origin stays uncached, like any other.
    if (/\/(api|archypix-resolver|webdav)\//.test(url.pathname)) return
    if (req.method === 'POST' && url.href === at('share')) return event.respondWith(receiveShare(req))
    if (req.method !== 'GET') return
    if (req.mode === 'navigate') return event.respondWith(networkFirst(req, at('./')))
    if (url.href.startsWith(at('assets/'))) return event.respondWith(cacheFirst(req))
    if (/\.(js|webmanifest|svg|png)$/.test(url.pathname)) return event.respondWith(networkFirst(req, req))
})

/** Navigations: the network, else the cached shell (any route renders from `index.html`). */
async function networkFirst(req, fallback) {
    const cache = await caches.open(SHELL)
    try {
        const res = await fetch(req)
        if (res.ok) void cache.put(req.mode === 'navigate' ? at('./') : req, res.clone())
        return res
    } catch (e) {
        const hit = await cache.match(fallback)
        if (hit) return hit
        throw e
    }
}

/** Vite's hashed assets never change under one name. */
async function cacheFirst(req) {
    const cache = await caches.open(SHELL)
    const hit = await cache.match(req)
    if (hit) return hit
    const res = await fetch(req)
    if (res.ok) void cache.put(req, res.clone())
    return res
}

/** Web Share Target (§5.4): park the files under a random key; the gallery picks them up. */
async function receiveShare(req) {
    const form = await req.formData()
    const files = form.getAll('media').filter((f) => f instanceof File)
    const key = crypto.randomUUID()
    const inbox = await caches.open(INBOX)
    await Promise.all(files.map((f, i) => inbox.put(
        at(`share-inbox/${key}/${i}`),
        new Response(f, {headers: {
            'Content-Type': f.type,
            'X-Filename': encodeURIComponent(f.name),
            'X-Received-At': String(Date.now()),
        }}),
    )))
    return Response.redirect(at(`./?received=${key}`), 303)
}
