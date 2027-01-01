/**
 * Passkeys, between the browser's own bytes and the text the server speaks.
 * The browser asks for the face or the finger. Nothing of that comes here.
 */
import { ApiError, call } from '../api.ts'

interface Named { type: 'public-key'; id: string }
type Creation = Omit<PublicKeyCredentialCreationOptions, 'challenge' | 'user' | 'excludeCredentials'> & {
  challenge: string
  user: { id: string; name: string; displayName: string }
  excludeCredentials: Named[]
}
type Request = Omit<PublicKeyCredentialRequestOptions, 'challenge' | 'allowCredentials'> & { challenge: string; allowCredentials: Named[] }
interface Ceremony<T> { ceremony: string; options: T }

export const canUsePasskeys = (): boolean => 'PublicKeyCredential' in window && isSecureContext

function bytes(text: string): Uint8Array<ArrayBuffer> {
  const plain = atob(text.replace(/-/g, '+').replace(/_/g, '/'))
  return Uint8Array.from(plain, (character) => character.charCodeAt(0))
}

function text(buffer: ArrayBuffer): string {
  let plain = ''
  for (const byte of new Uint8Array(buffer)) plain += String.fromCharCode(byte)
  return btoa(plain).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}

const named = (all: Named[]): PublicKeyCredentialDescriptor[] => all.map((one) => ({ ...one, id: bytes(one.id) }))

/** A person who closes the browser's own sheet has not done anything wrong. */
async function ask(asked: Promise<Credential | null>): Promise<PublicKeyCredential | undefined> {
  try {
    return ((await asked) as PublicKeyCredential | null) ?? undefined
  } catch (error) {
    const name = error instanceof DOMException ? error.name : ''
    if (name === 'NotAllowedError' || name === 'AbortError') return undefined
    if (name === 'InvalidStateError') throw new ApiError(0, 'passkey_known', 'This device already has a passkey for Strimi.')
    throw new ApiError(0, 'passkey_failed', 'This browser could not use a passkey here.')
  }
}

const whole = (credential: PublicKeyCredential, response: Record<string, string>) =>
  ({ id: credential.id, rawId: text(credential.rawId), type: credential.type, response })

/** Makes a passkey on this device. Answers false when somebody thought better of it. */
export async function makePasskey(base: string, body: object): Promise<boolean> {
  const adding = base === '/passkeys/add'
  const { ceremony, options } = await call<Ceremony<Creation>>('POST', `${base}/${adding ? 'start' : 'options'}`, body)
  const credential = await ask(navigator.credentials.create({
    publicKey: {
      ...options, challenge: bytes(options.challenge), user: { ...options.user, id: bytes(options.user.id) }, excludeCredentials: named(options.excludeCredentials ?? []),
    },
  }))
  if (!credential) return false
  const { clientDataJSON, attestationObject } = credential.response as AuthenticatorAttestationResponse
  await call('POST', `${base}/${adding ? 'finish' : 'verify'}`, { ceremony, response: whole(credential, { clientDataJSON: text(clientDataJSON), attestationObject: text(attestationObject) }) })
  return true
}

/** Signs in with a passkey this device or this person's phone already has. */
export async function usePasskey(): Promise<boolean> {
  const { ceremony, options } = await call<Ceremony<Request>>('POST', '/passkeys/login/options', {})
  // Some browsers expose PublicKeyCredential without a working credentials.get.
  // A missing method, a dismissed prompt and a null result have the same way out.
  let credential: PublicKeyCredential | null
  try {
    credential = await navigator.credentials.get({
      publicKey: { ...options, challenge: bytes(options.challenge), allowCredentials: named(options.allowCredentials ?? []) },
    }) as PublicKeyCredential | null
  } catch {
    credential = null
  }
  if (!credential) throw new ApiError(0, 'passkey_unavailable', 'Could not use a passkey. Sign in with a one-time code or open your invite link.')
  const { clientDataJSON, authenticatorData, signature, userHandle } = credential.response as AuthenticatorAssertionResponse
  await call('POST', '/passkeys/login/verify', {
    ceremony,
    response: whole(credential, {
      clientDataJSON: text(clientDataJSON), authenticatorData: text(authenticatorData), signature: text(signature), ...(userHandle && { userHandle: text(userHandle) }),
    }),
  })
  return true
}
