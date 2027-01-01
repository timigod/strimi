// Exercise the desktop transport against a disposable server and fixture library.
import { delayedResponses } from './delayed-responses.mjs'
import { spawn } from 'node:child_process'
import { startMediaServer } from '../../../bench/lib/media-server.mjs'
import { startStrimi } from '../../../bench/lib/strimi.mjs'
import { ITEMS } from '../../../bench/lib/world.mjs'

const media = await startMediaServer()
try {
  const server = await startStrimi({ mediaOrigin: media.origin })
  const delayed = await delayedResponses(server)
  try {
    const env = {
      ...process.env,
      STRIMI_TEST_ORIGIN: server.origin,
      STRIMI_TEST_CODE: await server.code('Desktop Test', 'jf-desktop'),
      STRIMI_TEST_DELAYED: delayed.origin,
      STRIMI_TEST_DELAYED_CODE: await server.code('Delayed Test', 'jf-delay'),
      STRIMI_TEST_ITEM: ITEMS[0].Id,
    }
    const child = spawn('blood', ['test', '-k', 'loopback server'], {
      cwd: new URL('../', import.meta.url), env, stdio: 'inherit',
    })
    const status = await new Promise((resolve, reject) => {
      child.once('error', reject)
      child.once('close', resolve)
    })
    delayed.check()
    const streamed = media.requests.some(({ url }) =>
      url.pathname.endsWith('/stream') && url.searchParams.get('static') === 'true')
    if (status !== 0 || !streamed || server.openLeases('Desktop Test') !== 0) {
      throw new Error('The desktop must play the original and leave no active lease')
    }
  } finally {
    delayed.close()
    await server.stop()
  }
} finally {
  await media.close()
}
