// Random edits in the real editor. Its serializer is a part of the result.
// The word MARK shows the place of the edit in the text and in the editor.
// KAIROS_EDITOR_SEED=<seed> KAIROS_EDITOR_BROWSER_CASES=1 runs one case.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { randomDocument } from '../documents.mjs';
import { findForbiddenChange } from '../edits.mjs';
import { markedBlock, withMark } from '../marks.mjs';
import { randomFrom } from '../random.mjs';
import { openPage } from './chromium.mjs';

const FIRST_SEED = Number(process.env.KAIROS_EDITOR_SEED ?? 1);
const CASES = Number(process.env.KAIROS_EDITOR_BROWSER_CASES ?? 1500);
const MOST_UNSURE = 0.06;
const MOST_UNSURE_TYPING = 0.02;

// The editor puts text that a person types at the end of a link after the link.
function typedTexts(stored) {
  const inside = stored.replace('MARK', 'MARK new');
  const after = stored.replace(/MARK\](?:\([^)]*\)|\[[^\]]*\])/, '$& new');
  return after === stored ? [inside] : [after];
}

// What goes in at one place, and nothing else may change.
const INSERTED = {
  menuTable: /^[\s>]*\| +\| +\| +\|[^]*\|[\s>]*$/,
  menuCode: /^[\s>]*```mermaid[^]*```[\s>]*$/,
  menuDivider: /^[\s>]*(\*\*\*|---|\* \* \*)[\s>]*$/,
  menuSection: /^\s*## New_part\r?\n\*Why {2}so\?\* a_b\r?\n\r?\n\+ one\r?\n\+ two\s*$/,
  mention: /^ ?@robin_x ?$/,
  image: /^!\[p\\?_q\.png\]\(\/images\/[0-9a-f-]+\)$/,
  pasteWords: /^ ?(\*\*|__)bold\1 a\\?_b$/,
};

/** The text that `result` has more than `stored`, when it is at one place. */
function insertedText(stored, result) {
  let head = 0;
  while (head < stored.length && stored[head] === result[head]) head++;
  const texts = [];
  for (let at = head; at >= Math.max(0, head - 40); at--) {
    if (result.endsWith(stored.slice(at))) texts.push(result.slice(at, result.length - stored.length + at));
  }
  return texts;
}

function allowedChange(name, stored) {
  if (['pasteBlocks', 'menuSection', 'menuTable', 'menuCode', 'menuDivider'].includes(name)) return { kind: 'insert' };
  if (name === 'undo') return { kind: 'same' };
  if (['newItem', 'addRow'].includes(name)) return { kind: 'insert' };
  if (['removeItem', 'removeRow', 'removeBlock'].includes(name)) return { kind: 'remove' };
  if (['addColumn', 'removeColumn'].includes(name)) return { kind: 'blocks', kept: [] };
  if (name === 'toggleTask') return null;
  return { kind: 'change', ...markedBlock(stored) };
}

const shortest = (failures) => failures.sort((a, b) => a.stored.length - b.stored.length).slice(0, 3);

test(`${CASES} random edits in the editor from seed ${FIRST_SEED}`, async (context) => {
  const { page, close } = await openPage('test/browser/page.js', 'TestEditor');
  context.after(close);
  const names = await page.evaluate(() => TestEditor.editNames);
  const counts = new Map();
  const failures = [];
  const thrown = []; // the editor itself failed
  const notShown = []; // not sure, and a new editor shows another document
  for (let seed = FIRST_SEED; seed < FIRST_SEED + CASES; seed++) {
    const random = randomFrom(seed);
    const stored = withMark(random, randomDocument(random));
    if (!stored || !markedBlock(stored)) continue;
    const name = random.pick(names);
    let found;
    try {
      found = await page.evaluate(([edit, text]) => TestEditor.edit(edit, text), [name, stored]);
    } catch (error) {
      failures.push({ seed, name, problem: error.message.split('\n').slice(0, 3).join(' '), stored });
      continue;
    }
    if (found.done !== true) {
      if (found.done) thrown.push(seed);
      continue;
    }
    const count = counts.get(name) ?? { cases: 0, unsure: 0, reasons: {} };
    counts.set(name, count);
    count.cases++;
    const { opened, result, shown } = found;
    if (!result.sure) {
      count.unsure++;
      if (process.env.KAIROS_EDITOR_SHOW_UNSURE) console.log(JSON.stringify({ seed, name, stored, ...found }));
      count.reasons[result.reason] = [...(count.reasons[result.reason] ?? []), seed].slice(0, 4);
    }
    const allowed = allowedChange(name, stored);
    let problem = null;
    if (opened.text !== stored || !opened.sure) problem = 'open and save changes the text';
    else if (!shown && result.sure) problem = 'a new editor shows another document';
    else if (result.sure && allowed) problem = findForbiddenChange(stored, result.text, allowed);
    if (!shown && !result.sure) notShown.push(seed);
    if (!problem && name === 'type' && result.sure && !typedTexts(stored).includes(result.text)) {
      problem = 'more than the typed word changed';
    }
    if (!problem && INSERTED[name] && result.sure && !insertedText(stored, result.text).some((text) => INSERTED[name].test(text))) {
      problem = 'more than the new part changed';
    }
    if (problem) failures.push({ seed, name, problem, stored, result });
  }
  const total = { cases: 0, unsure: 0 };
  for (const [name, { cases, unsure, reasons }] of [...counts].sort()) {
    context.diagnostic(`${name}: ${cases} edits, ${unsure} not sure ${unsure ? JSON.stringify(reasons) : ''}`);
    total.cases += cases;
    total.unsure += unsure;
  }
  context.diagnostic(`total: ${total.cases} edits, ${total.unsure} not sure, ${failures.length} wrong`);
  context.diagnostic(`the command of the editor threw: seeds ${thrown.join() || 'none'}`);
  context.diagnostic(`not sure, and the text gives another document: seeds ${notShown.join() || 'none'}`);
  assert.equal(failures.length, 0, JSON.stringify(shortest(failures), null, 2));
  const typing = counts.get('type');
  if (CASES >= 300) assert.ok(typing.unsure / typing.cases <= MOST_UNSURE_TYPING, 'typing is not sure too often');
  if (CASES >= 300) assert.ok(total.unsure / total.cases <= MOST_UNSURE, 'too many edits are not sure');
});
