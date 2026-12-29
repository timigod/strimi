/*
 * Shows alerts while Strimi is closed, and opens the page an alert is about.
 * It keeps nothing: every visit gets the app that the server has now.
 */

/** An address on this site, whatever the message says. */
function local(address) {
  try {
    const url = new URL(address, self.location.origin)
    if (url.origin === self.location.origin) return url.href
  } catch { /* Not an address at all. */ }
  return new URL('/app', self.location.origin).href
}

self.addEventListener('install', () => self.skipWaiting())
self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()))

self.addEventListener('push', (event) => {
  let message = {}
  try {
    message = event.data?.json() ?? {}
  } catch { /* Shown without words of its own. */ }
  event.waitUntil(self.registration.showNotification(message.title || 'Strimi', {
    body: message.body || '',
    icon: '/icon-192.png',
    badge: '/badge-96.png',
    tag: message.tag || undefined,
    data: { url: local(message.url || '/app') },
  }))
})

self.addEventListener('notificationclick', (event) => {
  event.notification.close()
  const url = local(event.notification.data?.url)
  event.waitUntil((async () => {
    const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true })
    const open = windows.find((one) => new URL(one.url).pathname.startsWith('/app'))
    if (!open) return self.clients.openWindow(url)
    // The page moves by itself, so a film that is playing is not cut off by a reload.
    open.postMessage({ open: url })
    return open.focus()
  })())
})
