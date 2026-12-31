// The two browser contexts share no cookie jar with the collecting desktop.
import { chromium, webkit } from 'playwright'
import { mkdir } from 'node:fs/promises'
import { startStrimi } from '../../../bench/lib/strimi.mjs'

const out = new URL('../artifacts/', import.meta.url)
await mkdir(out, { recursive: true })
const server = await startStrimi()
const device = server.origin + '/api/auth/device/'
const submit = (path, body) => fetch(device + path, {
  method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
})
try {
  for (const engine of [chromium, webkit]) {
    const browser = await engine.launch()
    try {
      const page = await browser.newPage({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true })
      const response = await page.request.post(server.origin + '/api/session', {
        data: { code: await server.code('Approval Test ' + engine.name()) },
      })
      if (response.status() !== 204) throw new Error('Could not sign in the test viewer')
      const start = await submit('start', { deviceName: 'Test desktop' })
      if (start.status !== 201) throw new Error('Could not start a pairing')
      const { code, pollToken } = await start.json()
      await page.goto(device + 'approve/browser')
      const input = page.getByLabel('Desktop code')
      const approve = page.getByRole('button', { name: 'Approve sign-in' })
      for (const control of [input, approve]) {
        const box = await control.boundingBox()
        if (!box || box.height < 44 || box.x < 0 || box.x + box.width > 390) throw new Error('Approval control does not fit')
      }
      const snapshot = (name) => page.screenshot({ path: out.pathname + engine.name() + '-' + name + '.png' })
      await snapshot('approve')
      await input.fill(code)
      await approve.tap()
      await page.getByRole('heading', { name: 'Approved' }).waitFor()
      await snapshot('approved')
      const poll = () => submit('poll', { pollToken })
      if ((await poll()).status !== 200 || (await poll()).status !== 401) throw new Error('Expected exactly one desktop session')
      console.log(engine.name(), 'approved once at 390 x 844')
    } finally {
      await browser.close()
    }
  }
} finally {
  await server.stop()
}
