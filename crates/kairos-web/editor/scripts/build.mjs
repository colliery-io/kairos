// Builds the vendored editor: `node scripts/build.mjs`.
// With `--check` it writes nothing, and fails when a vendored file is not
// what this source gives.

import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

import { build } from 'esbuild';

import { licencesOf } from './licences.mjs';

const EDITOR = dirname(dirname(fileURLToPath(import.meta.url)));
const VENDOR = join(dirname(EDITOR), 'vendor', 'editor');

export const buildOptions = {
  absWorkingDir: EDITOR,
  bundle: true,
  format: 'iife',
  target: 'es2022',
  charset: 'utf8',
  define: {
    'process.env.NODE_ENV': '"production"',
    __VUE_OPTIONS_API__: 'false',
    __VUE_PROD_DEVTOOLS__: 'false',
    __VUE_PROD_HYDRATION_MISMATCH_DETAILS__: 'false',
  },
  logLevel: 'warning',
};

async function bundle() {
  const { metafile, outputFiles } = await build({
    ...buildOptions,
    entryPoints: ['src/index.js'],
    globalName: 'KairosEditor',
    minify: true,
    legalComments: 'none', // Their texts are in LICENSES.txt.
    metafile: true,
    write: false,
    outdir: 'out',
  });
  const files = new Map();
  for (const { path, contents } of outputFiles) {
    const kind = path.endsWith('.css') ? 'css' : 'js';
    // The server caches an asset for ever, so the name follows the content.
    files.set(`kairos-editor-${sha256(contents).slice(0, 12)}.${kind}`, Buffer.from(contents));
  }
  const packages = licencesOf(EDITOR, metafile);
  files.set('LICENSES.txt', Buffer.from(packages.text));
  files.set('README.md', Buffer.from(readme(files, packages.list)));
  return files;
}

const sha256 = (contents) => createHash('sha256').update(contents).digest('hex');

function readme(files, packages) {
  const assets = [...files].filter(([name]) => /\.(js|css)$/.test(name));
  const milkdown = packages.find(({ name }) => name === '@milkdown/crepe');
  const rows = assets.flatMap(([name, contents]) => [
    `| File | \`${name}\`, ${contents.length} bytes |`,
    `| SHA-256 of the file | \`${sha256(contents)}\` |`,
  ]);
  return `# Editor (vendored)

KAIROS-T-0903: the editor of the web app. The build writes each file of this
folder, this one too. Do not change them by hand. The files are vendored so
that the build of Kairos needs no npm, and a deployment works with no internet
access.

| | |
|---|---|
| Source | \`crates/kairos-web/editor\` |
| Main package | \`@milkdown/crepe\` ${milkdown.version} (MIT) |
| Licences | \`LICENSES.txt\`: the ${packages.length} packages in the bundle |
${rows.join('\n')}

To build the files again: \`angreal web editor\`. To compare them with the
source: \`angreal web editor --check\`. The name of a file changes with its
content, because the server caches each asset as immutable. So change the
references in \`crates/kairos-web/index.html\` too, if it has them.
`;
}

function write(files) {
  mkdirSync(VENDOR, { recursive: true });
  for (const name of readdirSync(VENDOR)) if (!files.has(name)) rmSync(join(VENDOR, name));
  for (const [name, contents] of files) {
    writeFileSync(join(VENDOR, name), contents);
    console.log(`${relative(process.cwd(), join(VENDOR, name))}: ${contents.length} bytes`);
  }
}

function check(files) {
  const vendored = existsSync(VENDOR) ? readdirSync(VENDOR) : [];
  const wrong = [
    ...vendored.filter((name) => !files.has(name)).map((name) => `${name}: the source does not give this file`),
    ...[...files].flatMap(([name, contents]) => {
      if (!vendored.includes(name)) return [`${name}: missing`];
      return readFileSync(join(VENDOR, name)).equals(contents) ? [] : [`${name}: another content`];
    }),
  ];
  if (!wrong.length) {
    console.log(`vendor/editor is what the source gives (${files.size} files)`);
    return;
  }
  console.error(`vendor/editor is not what the source gives. Run \`angreal web editor\`.\n  ${wrong.join('\n  ')}`);
  process.exitCode = 1;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const files = await bundle();
  if (process.argv.includes('--check')) check(files);
  else write(files);
}
