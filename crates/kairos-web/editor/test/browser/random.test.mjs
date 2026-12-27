// Random edits in the real editor. Its serializer is a part of the result.
// The word MARK shows the place of the edit in the text and in the editor.
// KAIROS_EDITOR_SEED=<seed> KAIROS_EDITOR_BROWSER_CASES=1 runs one case.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { parse } from '../../src/restore/tree.js';
import { cellContent } from '../../src/restore/table.js';
import { randomDocument } from '../documents.mjs';
import { findForbiddenChange } from '../edits.mjs';
import { randomFrom } from '../random.mjs';
import { openPage } from './chromium.mjs';

const FIRST_SEED = Number(process.env.KAIROS_EDITOR_SEED ?? 1);
const CASES = Number(process.env.KAIROS_EDITOR_BROWSER_CASES ?? 600);
const MOST_UNSURE = 0.06;

const TEXT_BLOCKS = ['paragraph', 'heading', 'tableCell'];
const startOf = (node) => node.position.start.offset;
const endOf = (node) => node.position.end.offset;

/** Put MARK after a word of a random text block. */
function withMark(random, text) {
  const places = [];
  const visit = (node, block) => {
    const inside = TEXT_BLOCKS.includes(node.type) ? node : block;
    if (node.type === 'text' && inside && /[a-z]$/.test(text.slice(startOf(node), endOf(node)))) places.push(endOf(node));
    for (const child of node.children ?? []) visit(child, inside);
  };
  visit(parse(text), null);
  if (!places.length) return null;
  const at = random.pick(places);
  return `${text.slice(0, at)} MARK${text.slice(at)}`;
}

function markedBlock(text) {
  let found = null;
  const visit = (node) => {
    if (TEXT_BLOCKS.includes(node.type) && text.slice(startOf(node), endOf(node)).includes('MARK')) found ??= node;
    for (const child of node.children ?? []) visit(child);
  };
  visit(parse(text));
  if (found?.type === 'tableCell') return cellContent(text, found);
  return found && { from: startOf(found), to: endOf(found) };
}

function allowedChange(name, stored) {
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
  if (CASES >= 300) assert.ok(total.unsure / total.cases <= MOST_UNSURE, 'too many edits are not sure');
});
