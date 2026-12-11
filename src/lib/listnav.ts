/** Arrow up / down moves the selection in a list of `[data-id]` buttons and focuses the new row. */
export function arrowNav(e: KeyboardEvent, ids: string[], cur: string | null | undefined, set: (id: string) => void) {
  if ((e.key !== 'ArrowDown' && e.key !== 'ArrowUp') || !ids.length) return
  e.preventDefault()
  const i = cur ? ids.indexOf(cur) : -1
  const n = e.key === 'ArrowDown' ? Math.min(ids.length - 1, i + 1) : Math.max(0, i - 1)
  set(ids[n])
  const root = e.currentTarget as HTMLElement
  root.querySelector<HTMLElement>(`[data-id="${CSS.escape(ids[n])}"]`)?.focus()
}
