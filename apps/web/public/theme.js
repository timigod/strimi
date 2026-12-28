/*
 * Runs before the page is first painted, so a saved light theme never starts
 * out dark. It is a file of its own because the content policy allows no
 * script inside the page. The app calls it again whenever the choice changes.
 */
window.strimiTheme = {
  saved() {
    try {
      const theme = localStorage.getItem('strimi.theme')
      if (theme === 'dark' || theme === 'light') return theme
    } catch { /* Storage can be switched off. */ }
    return 'system'
  },
  use(choice) {
    const light = choice === 'system' ? matchMedia('(prefers-color-scheme: light)').matches : choice === 'light'
    document.documentElement.dataset.theme = light ? 'light' : 'dark'
    document.querySelector('meta[name="theme-color"]').content = light ? '#f6f3ee' : '#000000'
    try {
      localStorage.setItem('strimi.theme', choice)
    } catch { /* Then the server's copy decides, a moment later. */ }
  },
}
window.strimiTheme.use(window.strimiTheme.saved())
