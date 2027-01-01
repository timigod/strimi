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
      const input = page.getByLabel('Desktop code')
      const approve = page.getByRole('button', { name: 'Approve sign-in' })
      const snapshot = (name) => page.screenshot({ path: out.pathname + engine.name() + '-' + name + '.png' })
      await page.goto(server.origin + '/pair?code=48a913')
      if (await input.inputValue() !== '') throw new Error('Unexpected prefill for invalid code')
      for (const manual of [true, false]) {
        const start = await submit('start', { deviceName: 'Test desktop' })
        if (start.status !== 201) throw new Error('Could not start a pairing')
        const { code, pollToken } = await start.json()
        const poll = () => submit('poll', { pollToken })
        await page.goto(manual ? device + 'approve/browser' : server.origin + '/pair?code=' + code)
        if (await input.inputValue() !== (manual ? '' : code)) throw new Error('Unexpected desktop code')
        await page.getByText('Check that the code matches your own computer.', { exact: false }).waitFor()
        if ((await poll()).status !== 202) throw new Error('Approval must wait for a tap')
        for (const control of [input, approve]) {
          const box = await control.boundingBox()
          if (!box || box.height < 44 || box.x < 0 || box.x + box.width > 390) throw new Error('Approval control does not fit')
        }
        await snapshot(manual ? 'approve' : 'prefilled')
        if (manual) await input.fill(code)
        await approve.tap()
        await page.getByRole('heading', { name: 'Approved' }).waitFor()
        await snapshot('approved')
        if ((await poll()).status !== 200 || (await poll()).status !== 401) throw new Error('Expected exactly one desktop session')
      }
      console.log(engine.name(), 'approved manual and prefilled codes once each at 390 x 844')
    } finally {
      await browser.close()
    }
  }
} finally {
  await server.stop()
}
