const plain = (text: string): string => text.normalize('NFKD').replace(/\p{M}/gu, '').toLowerCase()
  .replaceAll('’', "'").replace(/(?<!\S)&(?!\S)/gu, 'and')
const compact = (word: string): string => word.replace(/[^\p{L}\p{N}]/gu, '')

/** Prepare the query once for the whole shelf. */
export function titleSearch(query: string): (title: string) => boolean {
  const words = Array.from(plain(query).matchAll(/\S+/gu), ([word]) => {
    const token = compact(word)
    return { word, token, length: Array.from(token).length }
  })
  return (title) => {
    const name = plain(title)
    const parts = Array.from(name.matchAll(/\S+/gu), ([part]) => compact(part))
    const initials = Array.from(name.matchAll(/[\p{L}\p{N}]+/gu), ([part]) => Array.from(part)[0]).join('')
    return words.every(({ word, token, length }) => name.includes(word)
      || (length >= 2 && initials === token)
      || (length >= 3 && (initials.includes(token) || parts.some(part => part.includes(token)))))
  }
}
