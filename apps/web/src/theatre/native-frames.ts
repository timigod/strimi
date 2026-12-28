/**
 * The renderer asks for a GPL package that fills in video frame callbacks for
 * old browsers. That cannot ship here, so this stands in for it. A browser
 * without the callbacks is told that styled subtitles did not load.
 */
if (!('requestVideoFrameCallback' in HTMLVideoElement.prototype)) {
  throw new Error('This browser does not report video frames')
}

export {}
