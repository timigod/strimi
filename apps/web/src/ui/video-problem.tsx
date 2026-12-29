import { createSignal, For, Show } from 'solid-js'
import type { JSX } from 'solid-js'
import { ApiError, call } from '../api.ts'
import { watchContext } from '../router.ts'
import type { WatchContext } from '../router.ts'
import { messageOf, user } from '../store.ts'
import { Dialog } from './dialog.tsx'
import type { DialogHandle } from './dialog.tsx'
import type { Card, Lease } from './shapes.ts'
import '../styles/forms.css'

const REASONS = ['Wrong show or movie', 'No audio or wrong language', 'Subtitles out of sync', 'Frozen or broken video']

/** Older leases identify only the file. Never infer an episode from its title or its successor. */
async function identify(lease: Lease): Promise<WatchContext | undefined> {
  const from = watchContext()
  const series = lease.nextEpisode?.tmdbId ?? lease.nextEpisodeGap?.tmdbId ?? lease.finale?.tmdbId
  const id = lease.tmdbId ?? from?.tmdbId ?? series
  const kind = lease.mediaType ?? from?.mediaType
  if (kind === 'movie' && id) return { mediaType: 'movie', tmdbId: id }
  const info = from?.episodeNumber != null ? from : lease.episodeNumber != null ? lease :
    await call<Partial<WatchContext>>('GET', `/titles/${lease.itemId}`)
  const { seasonNumber, episodeNumber } = info
  if (seasonNumber != null && episodeNumber != null) {
    const tmdbId = id ?? info.tmdbId
    if (tmdbId) return { mediaType: 'tv', tmdbId, seasonNumber, episodeNumber }
    return
  }
  if (kind === 'tv') return
  const tmdbId = info.tmdbId ?? (await call<{ items: Card[] }>('GET', '/library/items')).items
    .find((one) => one.mediaType === 'movie' && one.itemId === lease.itemId)?.tmdbId
  return tmdbId ? { mediaType: 'movie', tmdbId } : undefined
}

type Source = { target: WatchContext } | { lease: Lease; video: HTMLVideoElement; onOpen: (open: boolean) => void }

export function VideoProblem(props: Source): JSX.Element {
  let dialog!: DialogHandle
  const [open, setOpen] = createSignal(false)
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal('')
  const [done, setDone] = createSignal('')
  const [replace, setReplace] = createSignal(false)
  let positionMs: number | undefined
  let reason!: HTMLSelectElement
  let note!: HTMLInputElement
  const show = () => {
    if ('video' in props) {
      positionMs = Math.round(props.video.currentTime * 1000)
      props.onOpen(true)
    }
    setError('')
    setDone('')
    setReplace(false)
    setOpen(true)
    dialog.open()
  }
  const send = async (replacing: boolean) => {
    setBusy(true)
    setError('')
    try {
      const target = 'target' in props ? props.target : await identify(props.lease)
      if (!target) return void setError('This video could not be identified. Open the title to report it.')
      if (replacing) {
        await call('POST', '/media/replace', target)
      } else {
        await call('POST', '/media/report', { ...target, reason: reason.value, note: note.value.trim() || undefined, positionMs })
      }
      setDone(replacing ? 'Replacement requested' : 'Problem reported')
    } catch (error) {
      setError(replacing && error instanceof ApiError && error.code === 'currently_playing'
        ? 'Someone is watching right now. Try again when playback stops.' : messageOf(error))
    } finally {
      setBusy(false)
    }
  }
  return (
    <>
      <button class="link small" type="button" onClick={show}>Problem with video</button>
      <Dialog label="Problem with video" ref={(handle) => (dialog = handle)} onClose={() => {
        setOpen(false)
        if ('onOpen' in props) props.onOpen(false)
      }}>
        <Show when={open()}>
          <Show when={!done()} fallback={<p role="status">{done()}</p>}>
            <form class="form" onSubmit={(event) => { event.preventDefault(); void send(false) }}>
              <label class="field"><span>What went wrong?</span>
                <select class="input" ref={reason}><For each={REASONS}>{(one) => <option>{one}</option>}</For></select>
              </label>
              <label class="field"><span>Note (optional)</span><input class="input" ref={note} maxlength="240" /></label>
              <button class="button primary" type="submit" disabled={busy()}>Send report</button>
            </form>
            <Show when={user()?.isOwner || user()?.isAdmin}>
              <Show when={replace()} fallback={<button class="button" type="button" disabled={busy()} onClick={() => setReplace(true)}>Replace copy</button>}>
                <p>Request another copy for everyone?</p>
                <div class="buttons">
                  <button class="button danger" type="button" disabled={busy()} onClick={() => void send(true)}>Confirm replacement</button>
                  <button class="button" type="button" disabled={busy()} onClick={() => setReplace(false)}>Keep this copy</button>
                </div>
              </Show>
            </Show>
            <Show when={error()}><p role="alert">{error()}</p></Show>
          </Show>
        </Show>
      </Dialog>
    </>
  )
}
