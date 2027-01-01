// The two browser contexts share no cookie jar with the collecting desktop.
import { chromium, webkit } from 'playwright'
import { mkdir } from 'node:fs/promises'
import { startMediaServer } from '../../../bench/lib/media-server.mjs'
import { openPage } from '../../../bench/browser/walk.mjs'
import { startStrimi } from '../../../bench/lib/strimi.mjs'

const out = new URL('../artifacts/', import.meta.url)
await mkdir(out, { recursive: true })
const media = await startMediaServer()
const server = await startStrimi({ mediaOrigin: media.origin })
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
        data: { code: await server.code('Approval Test ' + engine.name(), 'jf-viewer-' + engine.name()) },
      })
      if (response.status() !== 204) throw new Error('Could not sign in the test viewer')
      const snapshot = (name) => page.screenshot({ path: out.pathname + engine.name() + '-' + name + '.png' })
      const digits = page.locator('input[name=tv-code]')
      const signIn = page.getByRole('button', { name: 'Sign in this device' })
      const confirmed = page.getByText('It is signed in')
      const quick = () => media.requests.filter(({ url }) => url.pathname === '/QuickConnect/Authorize').length
      const before = quick()
      const started = await submit('start', { deviceName: 'Strimi Desktop' })
      const { code: shown, pollToken: ticket } = await started.json()
      if (started.status !== 201 || !/^[0-9]{6}$/.test(shown)) throw new Error('Expected six digits')
      await page.goto(server.origin + '/app')
      await openPage({ page }, 'Connect')
      await page.getByRole('link', { name: 'Computer', exact: true }).tap()
      await page.locator('.app', { hasText: 'Strimi Desktop' }).tap()
      await digits.fill(shown)
      await snapshot('computer')
      const collect = () => submit('poll', { pollToken: ticket })
      if ((await collect()).status !== 202) throw new Error('Premature approval')
      await signIn.tap()
      await confirmed.waitFor()
      if ((await collect()).status !== 200 || (await collect()).status !== 401 || quick() !== before) {
        throw new Error('Desktop approval must be local and single use')
      }
      await page.goto(server.origin + '/app/connect')
      await page.locator('.tile', { hasText: 'LG TV' }).tap()
      await digits.fill('111 111')
      await signIn.tap()
      await page.getByRole('alert').waitFor()
      await digits.fill('123 456')
      await signIn.tap()
      await confirmed.waitFor()
      if (quick() !== before + 2) throw new Error('Expected both TV codes at the media server')
      await snapshot('tv')
      console.log(engine.name(), 'approved from Connect and checked rejected and accepted TV codes')
      const input = page.getByLabel('Desktop code')
      const approve = page.getByRole('button', { name: 'Approve sign-in' })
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
  await media.close()
}
