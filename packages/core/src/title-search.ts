function plain(text: string): string {
  return text.normalize('NFKD').replace(/\p{M}/gu, '').toLowerCase()
    .replaceAll('’', "'").replace(/(?<!\S)&(?!\S)/gu, 'and')
}

function compact(word: string): string {
  return word.replace(/[^\p{L}\p{N}]/gu, '')
}

function numeral(word: string): string {
  if (/\D/u.test(word)) return word
  const n = Number(word)
  if (!(n >= 1 && n <= 20)) return word
  const units = n % 10
  return 'x'.repeat(Math.floor(n / 10)) + (units === 9 ? 'ix' : units === 4 ? 'iv'
    : 'v'.repeat(Math.floor(units / 5)) + 'i'.repeat(units % 5))
}

// At the first difference, the remaining suffix must agree after one edit.
function typo(a: string[], b: string[]): boolean {
  if (b.length < 4) return false
  const i = a.findIndex((c, j) => c !== b[j])
  const tail = (word: string[], start: number) => word.slice(start).join()
  if (i !== 0) {
    const left = tail(a, i + 1)
    const right = tail(b, i + 1)
    if (left === right || left === tail(b, i) || tail(a, i) === right) return true
  }
  return a[i] === b[i + 1] && b[i] === a[i + 1] && tail(a, i + 2) === tail(b, i + 2)
}

/** Prepare the query once for the whole shelf. */
export function titleSearch(query: string): (title: string, year?: string | null) => boolean {
  const normalized = plain(query)
  const joined = compact(normalized)
  const words = Array.from(normalized.matchAll(/\S+/gu), ([word]) => {
    const token = compact(word)
    return { word, token, letters: Array.from(token), number: numeral(token) }
  })
  return (title, year) => {
    const name = plain(title)
    if (Array.from(joined).length >= 4 && compact(name).includes(joined)) return true
    const parts = Array.from(name.matchAll(/\S+/gu), ([part]) => compact(part))
    const runs = Array.from(name.matchAll(/[\p{L}\p{N}]+/gu), ([part]) => part)
    const initials = runs.map(part => Array.from(part)[0]).join('')
    return words.every(({ word, token, letters, number }) => {
      if (token === year || runs.some(part => numeral(part) === number)) return true
      if (letters.length === 2) return initials === token
        || runs.some(part => part.startsWith(token)) || parts.some(part => part.startsWith(token))
      if (name.includes(word)) return true
      if (letters.length < 3) return false
      return initials.includes(token) || parts.some(part => part.includes(token))
        || (letters.length >= 4 && /\p{L}/u.test(token) && runs.some(part => typo(letters, Array.from(part))))
    })
  }
}
