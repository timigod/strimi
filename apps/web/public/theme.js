// Apply the saved theme before the first paint, even while the session loads.
window.strimiTheme = {
  saved() {
    try {
      const theme = localStorage.getItem('strimi.theme')
      if (theme === 'dark' || theme === 'light') return theme
    } catch {}
    return 'system'
  },
  use(choice) {
    const light = choice === 'system' ? matchMedia('(prefers-color-scheme: light)').matches : choice === 'light'
    document.documentElement.dataset.theme = light ? 'light' : 'dark'
    const playing = document.querySelector('.theatre[data-open="true"]')
    document.querySelector('meta[name="theme-color"]').content = light && !playing ? '#f6f3ee' : '#000000'
    try {
      localStorage.setItem('strimi.theme', choice)
    } catch {}
  },
}
window.strimiTheme.use(window.strimiTheme.saved())
