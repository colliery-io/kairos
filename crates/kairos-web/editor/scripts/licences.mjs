// The licence texts of the packages that are in the bundle.

import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

// Packages whose npm tarball has no licence file.
const WITHOUT_FILE = new Map([]);

export function licencesOf(root, metafile) {
  const folders = new Set();
  for (const input of usedInputs(metafile)) {
    const found = /^(.*node_modules\/(?:@[^/]+\/)?[^/]+)\//.exec(input);
    if (found) folders.add(found[1]);
  }
  const list = [...folders].map((folder) => readPackage(join(root, folder)));
  list.sort((a, b) => (`${a.name}@${a.version}` < `${b.name}@${b.version}` ? -1 : 1));
  const line = '='.repeat(78);
  const text = list
    .map(({ name, version, licence, notice }) => `${line}\n${name} ${version} (${licence})\n${line}\n\n${notice}\n`)
    .join('\n');
  return { list, text: `The packages in the editor bundle and their licences.\n\n${text}` };
}

// An input with no bytes in the output was removed by the bundler.
function usedInputs({ outputs }) {
  return Object.values(outputs).flatMap(({ inputs }) =>
    Object.entries(inputs).filter(([, { bytesInOutput }]) => bytesInOutput > 0).map(([path]) => path));
}

function readPackage(folder) {
  const { name, version, license } = JSON.parse(readFileSync(join(folder, 'package.json'), 'utf8'));
  const file = readdirSync(folder).find((entry) => /^licen[cs]e(\.|$)/i.test(entry));
  const notice = file ? readFileSync(join(folder, file), 'utf8') : WITHOUT_FILE.get(name);
  if (!notice) throw new Error(`${name} ${version} (${license}) has no licence file. Add its text to scripts/licences.mjs.`);
  return { name, version, licence: license, notice: notice.replace(/\r\n/g, '\n').trim() };
}
