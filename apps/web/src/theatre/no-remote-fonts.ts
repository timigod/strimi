/**
 * Stands in for the renderer's list of fonts on the internet. Strimi only uses
 * fonts that came with the video, so the lookup is not in the app at all.
 */
export const queryRemoteFonts = async (): Promise<never[]> => []
