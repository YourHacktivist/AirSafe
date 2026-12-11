import type { Lang } from './types'

export type Theme = 'dark' | 'light'

export function load<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key)
    return v == null ? fallback : (JSON.parse(v) as T)
  } catch {
    return fallback
  }
}

export function save(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value))
  } catch {
    /* storage unavailable */
  }
}

const sys = matchMedia('(prefers-color-scheme: light)')
const storedTheme = load<Theme | null>('airsafe.theme', null)
let themeChosen = storedTheme != null

export const prefs = $state({
  lang: load<Lang | null>('airsafe.lang', null) ?? (navigator.language.toLowerCase().startsWith('fr') ? 'fr' : 'en'),
  theme: storedTheme ?? (sys.matches ? 'light' : 'dark'),
} as { lang: Lang; theme: Theme })

function apply() {
  document.documentElement.dataset.theme = prefs.theme
  document.documentElement.lang = prefs.lang
}
apply()

sys.addEventListener('change', (e) => {
  if (themeChosen) return
  prefs.theme = e.matches ? 'light' : 'dark'
  apply()
})

export function toggleTheme() {
  prefs.theme = prefs.theme === 'dark' ? 'light' : 'dark'
  themeChosen = true
  save('airsafe.theme', prefs.theme)
  apply()
}

export function toggleLang() {
  prefs.lang = prefs.lang === 'fr' ? 'en' : 'fr'
  save('airsafe.lang', prefs.lang)
  apply()
}
