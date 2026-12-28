import { defineConfig } from 'vitest/config'

export default defineConfig({
  test: {
    include: ['test/*.test.ts'],
    coverage: {
      include: ['src'],
      exclude: ['src/index.ts'],
      reporter: ['text'],
      // The missing branches are array reads the type checker cannot prove.
      thresholds: { lines: 100, functions: 100, statements: 99, branches: 96 },
    },
  },
})
