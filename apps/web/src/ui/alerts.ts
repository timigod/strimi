/** Alerts that arrive while Strimi is closed, on the device somebody is holding. */
import { ApiError, call } from '../api.ts'

export const canGetAlerts = (): boolean => 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window && isSecureContext

/** iPhones only give alerts to an app on the Home Screen. */
export const needsHomeScreen = (): boolean => /iPhone|iPad/.test(navigator.userAgent) && !matchMedia('(display-mode: standalone)').matches

/** Somebody said no before, so the browser does not ask them again. */
export const alertsAreBlocked = (): boolean => Notification.permission === 'denied'

const kept = async (): Promise<PushSubscription | null> => (await (await navigator.serviceWorker.getRegistration())?.pushManager.getSubscription()) ?? null

export const alertsAreOn = async (): Promise<boolean> => canGetAlerts() && Notification.permission === 'granted' && (await kept()) !== null

export async function turnOnAlerts(): Promise<void> {
  if (alertsAreBlocked()) throw new ApiError(0, 'blocked', 'Alerts are blocked in your browser settings.')
  if ((await Notification.requestPermission()) !== 'granted') throw new ApiError(0, 'not_allowed', 'Allow alerts when your browser asks.')
  const [{ publicKey }] = await Promise.all([call<{ publicKey: string }>('GET', '/push/public-key'), navigator.serviceWorker.register('/sw.js')])
  const { pushManager } = await navigator.serviceWorker.ready
  const options = { userVisibleOnly: true, applicationServerKey: publicKey }
  let subscription: PushSubscription
  try {
    subscription = await pushManager.subscribe(options)
  } catch (error) {
    // An older one, made for another key, is in the way.
    const old = await pushManager.getSubscription()
    if (!old) throw new ApiError(0, 'no_push', `This browser could not turn alerts on. ${error instanceof DOMException && error.name === 'AbortError' ? 'Try again in a moment.' : ''}`.trim())
    await old.unsubscribe()
    subscription = await pushManager.subscribe(options)
  }
  const { endpoint, keys } = subscription.toJSON()
  await call('POST', '/push/subscriptions', { endpoint, keys: { p256dh: keys?.['p256dh'], auth: keys?.['auth'] } })
}

/** Done before signing out too, or the next person here would get this one's alerts. */
export async function turnOffAlerts(): Promise<void> {
  const subscription = canGetAlerts() ? await kept() : null
  if (!subscription) return
  await call('DELETE', '/push/subscriptions', { endpoint: subscription.endpoint })
  await subscription.unsubscribe()
}
