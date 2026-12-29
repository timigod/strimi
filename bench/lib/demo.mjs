#!/usr/bin/env node
/** Runs Strimi with made-up titles, to look at it: npm run demo */
import { startMediaServer } from './media-server.mjs'
import { startOtherServices } from './other-services.mjs'
import { startStrimi } from './strimi.mjs'

const [media, others] = await Promise.all([startMediaServer(), startOtherServices()])
const strimi = await startStrimi({ mediaOrigin: media.origin, demo: true, port: Number(process.env.PORT ?? 8640), more: others.env })
console.log(`Strimi demo: ${strimi.origin}  (Ctrl+C stops it)`)
const stop = async () => {
  await strimi.stop()
  await Promise.all([media.close(), others.close()])
  process.exit(0)
}
process.once('SIGINT', stop)
process.once('SIGTERM', stop)
