// The editor cannot say everything that Markdown can. When it opens such a
// block, it has another block, and it writes that one without an edit.

import { endOf, meaning, parse, startOf } from './tree.js';

/**
 * The stored text of each top-level block that the editor reads as something
 * else. `written` is what the editor writes for the stored text, unedited.
 */
export function fragileBlocks(stored, written) {
  const known = new Map();
  for (const block of parse(written).children) {
    known.set(meaning(block), (known.get(meaning(block)) ?? 0) + 1);
  }
  const fragile = [];
  for (const block of parse(stored).children) {
    const left = known.get(meaning(block)) ?? 0;
    if (left > 0) known.set(meaning(block), left - 1);
    else fragile.push(stored.slice(startOf(block), endOf(block)));
  }
  return fragile;
}
