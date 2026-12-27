// Random documents and random edits. The seed of a case is in each message:
// KAIROS_EDITOR_SEED=<seed> KAIROS_EDITOR_CASES=1 npm test

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { restore } from '../src/restore/index.js';
import { meaning, parse, sameMeaning } from '../src/restore/tree.js';
import { randomDocument } from './documents.mjs';
import { findForbiddenChange, randomEdit, textsOfBlocks } from './edits.mjs';
import { randomFrom } from './random.mjs';

const FIRST_SEED = Number(process.env.KAIROS_EDITOR_SEED ?? 1);
const CASES = Number(process.env.KAIROS_EDITOR_CASES ?? 3000);
// The part of the edits with `sure: false`. It is a warning to a person, so a
// function that is never sure would pass the other tests and be of no use.
const MOST_UNSURE = 0.03;

test(`${CASES} random edits from seed ${FIRST_SEED}`, (context) => {
  const counts = new Map();
  const failures = [];
  for (let seed = FIRST_SEED; seed < FIRST_SEED + CASES; seed++) {
    const random = randomFrom(seed);
    const stored = randomDocument(random);
    const edit = randomEdit(random, stored);
    if (!edit) continue;
    const result = restore(stored, edit.edited);
    const count = counts.get(edit.name) ?? { cases: 0, unsure: 0 };
    counts.set(edit.name, count);
    count.cases++;
    if (!result.sure) count.unsure++;

    const problem = !sameMeaning(result.text, edit.edited)
      ? 'the result means something else'
      : result.sure && findForbiddenChange(stored, result.text, edit.allowed);
    if (problem) failures.push({ seed, name: edit.name, problem, stored, edited: edit.edited, result });
    if (process.env.KAIROS_EDITOR_SHOW_UNSURE && !result.sure) console.log(JSON.stringify({ seed, name: edit.name, stored, edited: edit.edited, result }, null, 1));
  }
  const total = { cases: 0, unsure: 0 };
  for (const [name, { cases, unsure }] of [...counts].sort()) {
    context.diagnostic(`${name}: ${cases} edits, ${unsure} not sure`);
    total.cases += cases;
    total.unsure += unsure;
  }
  context.diagnostic(`total: ${total.cases} edits, ${total.unsure} not sure, ${failures.length} wrong`);
  assert.equal(failures.length, 0, JSON.stringify(failures.slice(0, 3), null, 2));
  if (CASES >= 1000) assert.ok(total.unsure / total.cases <= MOST_UNSURE, 'too many edits are not sure');
});

// A person does many edits before a save. Each block that means the same at
// the end must have its stored text.
test(`${CASES / 5} documents with four edits from seed ${FIRST_SEED}`, (context) => {
  let unsure = 0;
  for (let seed = FIRST_SEED; seed < FIRST_SEED + CASES / 5; seed++) {
    const random = randomFrom(seed);
    const stored = randomDocument(random);
    let edited = stored;
    for (let step = 0; step < 4; step++) edited = randomEdit(random, edited)?.edited ?? edited;
    const result = restore(stored, edited);
    const message = () => JSON.stringify({ seed, stored, edited, result }, null, 2);
    assert.ok(sameMeaning(result.text, edited), message());
    if (!result.sure) unsure++;
    else assert.equal(findForbiddenChange(stored, result.text, { kind: 'blocks', kept: unchanged(stored, edited) }), null, message());
  }
  context.diagnostic(`${unsure} not sure`);
});

// Without the blocks that occur two times: nobody can say which one is left.
function unchanged(stored, edited) {
  const before = parse(stored).children.map(meaning);
  const after = new Set(parse(edited).children.map(meaning));
  const isOnce = (key) => before.indexOf(key) === before.lastIndexOf(key);
  return textsOfBlocks(stored).filter((_, at) => after.has(before[at]) && isOnce(before[at]));
}
