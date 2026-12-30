import { hydrate } from 'preact'
import { App } from './App.tsx'
import './styles.css'
import './scenes/scenes.css'

// The page already holds its words and pictures. This only makes the buttons work.
hydrate(<App />, document.getElementById('app')!)
