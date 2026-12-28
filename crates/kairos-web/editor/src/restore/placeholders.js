// Things that the editor puts in a document on its own. A person did not
// write them, so they must not get into the stored text.

import { lineEnd } from './lines.js';
import { keepApart } from './lists.js';
import { Patches } from './patches.js';
import { delimiterRow } from './table.js';
import { endOf, meaning, parse, startOf } from './tree.js';

const PLACEHOLDER = '<br />';

export const withoutPlaceholders = (written, stored) =>
  withoutAddedRows(withoutEmptyParagraphs(written, stored), stored);

// The editor writes an empty paragraph as `<br />`. Kairos shows that tag as
// text.
function withoutEmptyParagraphs(written, stored) {
  if (!written.includes(PLACEHOLDER) || /<br\s*\/?>/i.test(stored)) return written;
  const patches = new Patches();
  const visit = (node) => {
    const children = node.children ?? [];
    const kept = children.filter((child) => !isPlaceholder(child));
    for (const child of children) {
      if (!isPlaceholder(child)) visit(child);
      else if (!kept.length) patches.remove(startOf(child), endOf(child));
      else removeWithGap(patches, children, child, kept);
    }
    for (let at = 1; at < kept.length; at++) {
      const wereNeighbours = children.indexOf(kept[at]) === children.indexOf(kept[at - 1]) + 1;
      if (!wereNeighbours) keepApart(patches, written, kept[at - 1], kept[at]);
    }
  };
  visit(parse(written));
  return patches.applyTo(written) ?? written;
}

function isPlaceholder(node) {
  if (node.type === 'paragraph') return node.children.length === 1 && isPlaceholder(node.children[0]);
  return node.type === 'html' && node.value === PLACEHOLDER;
}

// Take the gap before it, but the gap after it when it is before all others.
function removeWithGap(patches, children, child, kept) {
  const at = children.indexOf(child);
  if (at > children.indexOf(kept[0])) patches.remove(endOf(children[at - 1]), endOf(child));
  else patches.remove(startOf(child), startOf(children[at + 1]));
}

// The editor gives an empty row to a table that has only a header.
function withoutAddedRows(written, stored) {
  const tables = tablesIn(parse(written));
  if (!tables.some(hasOneEmptyRow)) return written;
  const isAdded = findAddedRows(tables, tablesIn(parse(stored)));
  const patches = new Patches();
  for (const table of tables.filter(hasOneEmptyRow).filter(isAdded)) {
    patches.remove(delimiterRow(written, table).to, lineEnd(written, endOf(table)));
  }
  return patches.applyTo(written) ?? written;
}

// The empty row can be in the stored text too. Look at the same table there:
// the one at the same place, or else one with the same header or width.
function findAddedRows(tables, storedTables) {
  if (tables.length === storedTables.length) {
    return (table) => !hasOneEmptyRow(storedTables[tables.indexOf(table)]);
  }
  return (table) => {
    const header = meaning(table.children[0]);
    const same = storedTables.find((stored) => meaning(stored.children[0]) === header);
    if (same) return !hasOneEmptyRow(same);
    return !storedTables.some((stored) => hasOneEmptyRow(stored) && widthOf(stored) === widthOf(table));
  };
}

const widthOf = (table) => table.children[0].children.length;
const hasOneEmptyRow = (table) =>
  table.children.length === 2 && table.children[1].children.every((cell) => !cell.children.length);

function tablesIn(node) {
  return node.type === 'table' ? [node] : (node.children ?? []).flatMap(tablesIn);
}
