import { marked, Renderer } from 'marked'

// The manual setup on the home page uses the shell blocks from the same guide.
export function guide(markdown) {
  const tokens = marked.lexer(markdown)
  const commands = {}
  const anchors = new Set()
  const renderer = new Renderer()
  renderer.heading = function ({ depth, text, tokens }) {
    const id = text.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/-$/, '')
    if (!id || anchors.has(id)) throw new Error(`Invalid guide heading: ${text}`)
    anchors.add(id)
    return `<h${depth} id="${id}">${this.parser.parseInline(tokens)}</h${depth}>\n`
  }
  const sections = {
    '1. Download the config files': 'download',
    '2. Create a private settings file': 'settings',
    'Create the owner account': 'owner',
  }
  let step
  for (const token of tokens) {
    if (token.type === 'heading') step = sections[token.text]
    if (step && token.type === 'code' && token.lang === 'sh') {
      commands[step] = token.text
      step = undefined
    }
  }
  if (Object.keys(commands).length !== Object.keys(sections).length) throw new Error('Missing setup commands')
  return { commands, html: marked.parser(tokens, { renderer }) }
}
