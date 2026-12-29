import { toast } from './toasts.tsx'

/** Copies something that may still be on its way. Safari only allows that inside the tap. */
export async function copy(text: string | Promise<string>, said: string): Promise<void> {
  try {
    if (typeof text === 'string') await navigator.clipboard.writeText(text)
    else {
      const blob = text.then((value) => new Blob([value], { type: 'text/plain' }))
      await navigator.clipboard.write([new ClipboardItem({ 'text/plain': blob })])
    }
    toast(said)
  } catch {
    toast('Your browser did not allow copying')
  }
}

/** Phones have a sheet for this. Everywhere else the link is copied. */
export async function send(title: string, url: string, from: HTMLElement): Promise<void> {
  if (navigator.maxTouchPoints > 0 && 'share' in navigator) {
    try {
      await navigator.share({ title, url })
      return
    } catch (error) {
      if (error instanceof DOMException && error.name === 'AbortError') return
    } finally {
      from.focus({ preventScroll: true })
    }
  }
  await copy(url, 'Link copied')
}
