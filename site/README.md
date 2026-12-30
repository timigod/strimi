# strimi.org

The public page for Strimi. The home page and installation guide are static HTML. The same guide is available as Markdown.

```sh
npm ci
npm run preview        # builds it and serves it on http://localhost:8641
npm run verify         # builds it, then looks at it in Chromium and WebKit
```

`verify` needs the browsers once: `npx playwright install chromium webkit`. It leaves
pictures of every scene in `out/screenshots`. Look at them after changing anything people see.
`npm run verify -- webkit` uses one browser only.

## Where things are

| | |
| --- | --- |
| `src/App.tsx` | The page and its words |
| `src/Install.tsx` | The commands and the prompt |
| `src/scenes` | The scenes. Each one shows its last step without JavaScript or movement |
| `src/art` | The film pictures. `npm run art` draws them |
| `public/install.md` | The installation steps, for people and agents |
| `public/_headers` | What the host sends with each file |
| `public/og.png` | The picture for shared links. `npm run og` draws it |
| `scripts/build.mjs` | Makes `dist/` |

The numbers under Install come from `bench/baselines/scorecard.json` when the page is built.
`scripts/guide.mjs` renders `public/install.md` and supplies its setup commands to `src/Install.tsx`.

## Put it online

Any static host that reads `_headers` works. On Cloudflare Pages, the build command is
`npm ci && npm run build`, the root folder is `site` and the output folder is `dist`.

| Setting | Default |
| --- | --- |
| `VITE_SITE_URL` | `https://strimi.org` |
| `VITE_REPO_URL` | `https://github.com/timigod/strimi` |
| `VITE_IMAGE` | `ghcr.io/timigod/strimi` |

## Credits

- The typeface is [Archivo](https://github.com/Omnibus-Type/Archivo), under the SIL Open Font
  License 1.1. Its license is in `src/fonts` and goes out with the page in `licenses.txt`.
- The films are made up. `scripts/art.mjs` draws their pictures from nothing. The Japanese sign
  on the pier is lettered with IPAGothic. The font itself is not part of the page.
