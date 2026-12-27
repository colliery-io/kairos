// A Chromium page with a bundle in it. Playwright comes from the e2e folder,
// so the repository has one version of it (`angreal test editor` installs it).

import { createRequire } from 'node:module';

import { build } from 'esbuild';

import { buildOptions } from '../../scripts/build.mjs';

const require = createRequire(new URL('../../../../../e2e/package.json', import.meta.url));
const { chromium } = require('@playwright/test');

/** Open an empty page and put the module in it as the global `name`. */
export async function openPage(entryPoint, name) {
  const { outputFiles } = await build({
    ...buildOptions, entryPoints: [entryPoint], globalName: name, write: false, outdir: 'out',
  });
  const [script, style] = ['.js', '.css'].map((end) => outputFiles.find(({ path }) => path.endsWith(end)).text);
  const browser = await chromium.launch();
  const page = await browser.newPage();
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.setContent('<!doctype html><meta charset="utf-8"><body><div id="editor"></div></body>');
  await page.addStyleTag({ content: style });
  await page.addScriptTag({ content: script });
  return { page, errors, close: () => browser.close() };
}
