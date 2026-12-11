import './app.css'
import { mount, tick } from 'svelte'
import App from './App.svelte'
import { win } from './lib/api'

const app = mount(App, { target: document.getElementById('app')! })

// The window starts hidden to avoid a white flash: show it once the first frame is painted.
tick().then(() => requestAnimationFrame(() => win.show()))

export default app
