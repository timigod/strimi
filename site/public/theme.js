// Runs before the first paint, so the page never flashes the wrong theme.
window.strimiTheme = {
  use(theme, keep) {
    document.documentElement.dataset.theme = theme
    document.querySelector('meta[name="theme-color"]').content = theme === 'light' ? '#f6f3ee' : '#000000'
    try {
      if (keep) localStorage.setItem('strimi.theme', theme)
    } catch {}
  },
}
;(() => {
  let saved
  try {
    saved = localStorage.getItem('strimi.theme')
  } catch {}
  const known = saved === 'dark' || saved === 'light'
  window.strimiTheme.use(known ? saved : matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark', false)
})()
