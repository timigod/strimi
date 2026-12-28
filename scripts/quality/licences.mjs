/** Reads licence expressions. The checks for npm, for Rust and for the build share it. */

/**
 * Whether `expression` can be met using only licences that `allows` accepts. In
 * `MIT OR LGPL-2.1` the choice is ours. In `MIT AND LGPL-2.1` both apply.
 */
export function satisfies(expression, allows) {
  // Older packages write "or" as a slash.
  const tokens = expression.replaceAll('/', ' OR ').match(/[()]|[^\s()]+/g) ?? []
  let at = 0
  const one = () => {
    if (tokens[at] === '(') {
      at += 1
      const inner = any()
      const closed = tokens[at++] === ')'
      return closed && inner
    }
    const name = tokens[at++]
    const exception = tokens[at] === 'WITH' ? tokens[at + 1] : undefined
    if (tokens[at] === 'WITH') at += 2
    return name !== undefined && !['AND', 'OR', 'WITH', ')'].includes(name) && allows(name, exception)
  }
  const all = () => {
    let fine = one()
    while (tokens[at] === 'AND') {
      at += 1
      fine = one() && fine
    }
    return fine
  }
  const any = () => {
    let fine = all()
    while (tokens[at] === 'OR') {
      at += 1
      fine = all() || fine
    }
    return fine
  }
  return any() && at === tokens.length
}

/** GPL, LGPL and AGPL in every version, whatever exceptions they come with. */
const COPYLEFT = /^[AL]?GPL(?:v?\d|-|\+|$)/i

/** Names that say nothing, such as "SEE LICENSE IN x", are refused too. */
const KNOWN = /^[A-Za-z0-9][\w.+-]*$/
const VAGUE = /^(?:SEE|UNLICENSED|UNKNOWN|NONE|NOASSERTION|Custom|LicenseRef-.*)$/i

export const freeOfCopyleft = (expression) =>
  satisfies(expression, (name) => KNOWN.test(name) && !VAGUE.test(name) && !COPYLEFT.test(name))
