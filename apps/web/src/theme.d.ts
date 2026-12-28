import type { Theme } from '@strimi/core'

declare global {
  interface Window {
    /** Set by `public/theme.js`, which has already run when the app starts. */
    strimiTheme: { saved: () => Theme; use: (choice: Theme) => void }
  }
}
