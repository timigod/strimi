/** Collects named checks, prints them, and says whether all of them passed. */
import fs from 'node:fs/promises'
import path from 'node:path'

const OUT = path.resolve(import.meta.dirname, '../out')

export function createReport(suite) {
  const checks = []
  const measured = {}
  return {
    measured,
    check(name, passed, detail) {
      checks.push({ name, passed: Boolean(passed), ...(passed ? {} : { detail }) })
      if (!passed) console.error(`FAIL  ${name}${detail === undefined ? '' : `: ${JSON.stringify(detail)}`}`)
      return Boolean(passed)
    },
    async finish() {
      const failed = checks.filter((check) => !check.passed).length
      const result = { suite, passed: checks.length - failed, failed, measured, checks }
      await fs.mkdir(OUT, { recursive: true })
      await fs.writeFile(path.join(OUT, `${suite}.json`), `${JSON.stringify(result, null, 2)}\n`)
      console.log(`${suite}: ${result.passed} passed, ${failed} failed`)
      return failed === 0 && checks.length > 0
    },
  }
}

/**
 * Runs a suite with a hard time limit and always exits. A browser or socket
 * left open would otherwise keep the process alive after the last check.
 */
export async function main(suite, limitMs, run) {
  const report = createReport(suite)
  // Leaving through `exit` is what ends the programs this one has started.
  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.once(signal, () => process.exit(1))
  const limit = setTimeout(async () => {
    report.check(`the suite ended within ${limitMs / 1000} seconds`, false)
    await report.finish()
    process.exit(1)
  }, limitMs)
  let passed = false
  try {
    await run(report)
    passed = await report.finish()
  } catch (error) {
    report.check('the suite ran to its end', false, String(error?.stack ?? error))
    await report.finish()
  } finally {
    clearTimeout(limit)
  }
  process.exit(passed ? 0 : 1)
}

export const percentile = (values, share) => {
  const sorted = [...values].sort((a, b) => a - b)
  return sorted[Math.min(sorted.length - 1, Math.ceil(sorted.length * share) - 1)]
}
export const round = (value, places = 1) => Number(value.toFixed(places))
