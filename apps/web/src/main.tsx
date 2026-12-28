import { render } from 'solid-js/web'
import { App } from './app.tsx'
import { start } from './store.ts'
import './styles/tokens.css'
import './styles/base.css'
import './styles/shell.css'
import './styles/components.css'
import './styles/player.css'
import { followViewport } from './viewport.ts'

const root = document.getElementById('app')
if (!root) throw new Error('There is nowhere to draw the app')
followViewport()
render(App, root)
void start()
