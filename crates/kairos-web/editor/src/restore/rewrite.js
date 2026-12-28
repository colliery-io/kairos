// Finds the smallest set of changes that makes the stored text mean what the
// edited text means. It walks the two trees side by side. Where two nodes
// mean the same, it does nothing, so their stored text stays.

import { alignNodes } from './align.js';
import { contentRange } from './atoms.js';
import { changePrefix, continuationPrefix, lineEnd, lineEndingOf, lineStart } from './lines.js';
import { keepApart, LIST_MARKER } from './lists.js';
import { Patches } from './patches.js';
import { cellContent, cellRange, dashes, delimiterRow } from './table.js';
import { endOf, meaning, ownMeaning, startOf } from './tree.js';
import { changeCodeLines, changeWords } from './words.js';

const CONTAINERS = new Set(['root', 'list', 'listItem', 'blockquote', 'footnoteDefinition']);
const WITH_INLINE = new Set(['paragraph', 'heading', 'tableCell']);

/** How much of a changed block may be written again. The first is the best. */
export const DETAIL = { WORDS: 'words', CONTENT: 'content', BLOCK: 'block', TOP_BLOCK: 'top block' };

/**
 * @param stored  `{ text, tree }` of the stored Markdown
 * @param edited  `{ text, tree }` of what the editor wrote
 * @param snippets  `{ text, tree }` of each Markdown that went in as it is
 * @returns the stored text with the changes, or `null` when they collide
 */
export function rewrite(stored, edited, detail, snippets = []) {
  const job = {
    stored: stored.text,
    storedTree: stored.tree,
    edited: edited.text,
    lineEnding: lineEndingOf(stored.text),
    storedNodes: nodesByMeaning(stored.tree),
    snippetBlocks: snippets.flatMap(({ text, tree }) => tree.children.map((node, at) => ({ text, tree, node, at }))),
    definitions: definitionsOf(stored) + definitionsOf(edited),
    leaving: new Set(),
    patches: new Patches(),
    detail,
  };
  change(job, stored.tree, edited.tree);
  return job.patches.applyTo(stored.text);
}

const definitionsOf = ({ text, tree }) =>
  tree.definitions.map((node) => `${text.slice(startOf(node), endOf(node))}\n\n`).join('');

// A block that moved, or that is in another container now, keeps its text.
function nodesByMeaning(tree) {
  const nodes = new Map();
  const visit = (node) => {
    nodes.set(meaning(node), [...(nodes.get(meaning(node)) ?? []), node]);
    for (const child of node.children ?? []) visit(child);
  };
  visit(tree);
  return nodes;
}

function change(job, was, now) {
  if (meaning(was) === meaning(now)) return;
  if (job.detail === DETAIL.TOP_BLOCK && was.type !== 'root') {
    replaceNode(job, was, now);
    return;
  }
  if (was.type === 'table' && now.type === 'table' && changeTable(job, was, now)) return;
  if (isSameCode(was, now) && job.detail === DETAIL.WORDS && changeCodeLines(job, was, now)) return;
  if (ownMeaning(was) !== ownMeaning(now) && !changeCheckbox(job, was, now)) {
    replaceNode(job, was, now);
    return;
  }
  if (was.type === 'tableCell') changeCell(job, was, now);
  else if (CONTAINERS.has(was.type)) changeChildren(job, was, now);
  else if (WITH_INLINE.has(was.type)) changeInline(job, was, now);
  else replaceNode(job, was, now);
}

const isSameCode = (was, now) =>
  was.type === 'code' && now.type === 'code' && was.lang === now.lang && was.meta === now.meta;

function replaceNode(job, was, now) {
  job.patches.replace(startOf(was), endOf(was), textOf(job, now, continuationPrefix(job.stored, startOf(was))));
}

/** The text of a node of the edited tree, for a place with this prefix. */
function textOf(job, node, prefix) {
  return changePrefix(ownText(job, node), continuationPrefix(job.edited, startOf(node)), prefix, job.lineEnding);
}

// A part of the node that the stored text has too keeps its stored text: a
// person can split a list item, and only one of the two halves is new.
function ownText(job, node) {
  const known = storedNode(job, node);
  if (known) {
    const raw = job.stored.slice(startOf(known), endOf(known));
    const [oldPrefix, newPrefix] = [
      continuationPrefix(job.stored, startOf(known)),
      continuationPrefix(job.edited, startOf(node)),
    ];
    return changePrefix(raw, oldPrefix, newPrefix, job.lineEnding);
  }
  const [snippet] = snippetsOf(job, node);
  if (snippet) {
    const raw = snippet.text.slice(startOf(snippet.node), endOf(snippet.node));
    return changePrefix(raw, '', continuationPrefix(job.edited, startOf(node)), job.lineEnding);
  }
  if (!CONTAINERS.has(node.type) || !node.children.length) return job.edited.slice(startOf(node), endOf(node));
  let text = '';
  let done = startOf(node);
  for (const child of node.children) {
    text += job.edited.slice(done, startOf(child)) + ownText(job, child);
    done = endOf(child);
  }
  return text + job.edited.slice(done, endOf(node));
}

const snippetsOf = (job, node) => job.snippetBlocks.filter((block) => meaning(block.node) === meaning(node));

/** The text between two new blocks, when a snippet has the two in that order. */
function snippetGap(job, left, right) {
  for (const { text, tree, node, at } of snippetsOf(job, left)) {
    const next = tree.children[at + 1];
    if (next && meaning(next) === meaning(right)) return changePrefix(text.slice(endOf(node), startOf(next)), '', '', job.lineEnding);
  }
  return null;
}

// Prefer a node that leaves its place: it is the one that moved.
function storedNode(job, node) {
  const nodes = job.storedNodes.get(meaning(node)) ?? [];
  const moved = nodes.find((known) => job.leaving.has(known));
  job.leaving.delete(moved);
  return moved ?? nodes[0];
}

// ---- Inline content ----------------------------------------------------

function changeInline(job, was, now) {
  if (!was.children.length || !now.children.length) return replaceNode(job, was, now);
  if (job.detail === DETAIL.BLOCK) return replaceNode(job, was, now);
  if (job.detail === DETAIL.WORDS && changeWords(job, was, now)) return;
  replaceContent(job, was, now);
}

function replaceContent(job, was, now) {
  const [old, next] = [contentRange(job.stored, was), contentRange(job.edited, now)];
  const [oldPrefix, newPrefix] = [
    continuationPrefix(job.edited, startOf(now)),
    continuationPrefix(job.stored, startOf(was)),
  ];
  const text = changePrefix(job.edited.slice(next.from, next.to), oldPrefix, newPrefix, job.lineEnding);
  job.patches.replace(old.from, old.to, text);
}

function sameStart(a, b) {
  let at = 0;
  while (at < a.length && at < b.length && a[at] === b[at]) at++;
  return at;
}

function sameEnd(a, b, most) {
  let count = 0;
  while (count < most && a[a.length - 1 - count] === b[b.length - 1 - count]) count++;
  return count;
}

// How much two nodes look alike, to find the node that a changed node was.
function likeness(a, b) {
  if (a.type !== b.type) return 0;
  const [x, y] = [plainText(a), plainText(b)];
  const head = sameStart(x, y);
  const same = head + sameEnd(x, y, Math.min(x.length, y.length) - head);
  return 0.01 + same / Math.max(x.length, y.length, 1);
}

const plainText = (node) => node.value ?? (node.children ?? []).map(plainText).join(' ');

// ---- Blocks in a container ---------------------------------------------

function changeChildren(job, was, now) {
  const steps = alignNodes(was.children, now.children, meaning, likeness);
  const kept = steps.filter(([i, j]) => i !== null && j !== null).map(([i]) => was.children[i]);
  if (!kept.length) return replaceAllChildren(job, was, now);

  removeChildren(job, was, kept);
  insertChildren(job, was, now, steps, kept);
  for (const [i, j] of steps) {
    if (i !== null && j !== null) change(job, was.children[i], now.children[j]);
  }
  keepListsApart(job, was, steps);
}

function replaceAllChildren(job, was, now) {
  if (was.type !== 'root') return replaceNode(job, was, now);
  for (const child of was.children) job.leaving.add(child);
  const text = now.children.reduce((all, child, at) => {
    const gap = at ? snippetGap(job, now.children[at - 1], child) ?? job.lineEnding.repeat(2) : '';
    return all + gap + textOf(job, child, '');
  }, '');
  if (was.children.length) {
    job.patches.replace(startOf(was.children[0]), endOf(was.children.at(-1)), text);
  } else {
    job.patches.insert(0, text);
  }
}

function removeChildren(job, was, kept) {
  const firstKept = was.children.indexOf(kept[0]);
  for (const child of was.children) {
    if (kept.includes(child)) continue;
    job.leaving.add(child);
    const at = was.siblings.indexOf(child);
    // Take the gap before the child with it. Before the first kept child
    // there is no such gap, so take the gap after it.
    if (was.children.indexOf(child) > firstKept) {
      job.patches.remove(endOf(was.siblings[at - 1]), endOf(child));
    } else if (was.type === 'list' && was.ordered) {
      removeBeforeInOrderedList(job, child, was.siblings[at + 1]);
    } else {
      job.patches.remove(startOf(child), startOf(was.siblings[at + 1]));
    }
  }
}

// The first number is the start of the list. Keep that marker, so the next
// item takes it over and the list still starts at the same number.
function removeBeforeInOrderedList(job, child, next) {
  job.patches.remove(afterMarker(job.stored, child), afterMarker(job.stored, next));
}

function afterMarker(text, item) {
  const marker = LIST_MARKER.exec(text.slice(startOf(item), endOf(item)));
  return startOf(item) + (marker ? marker[0].trimEnd().length : 0);
}

function insertChildren(job, was, now, steps, kept) {
  let after = null;
  for (const [i, j] of steps) {
    if (i !== null && j !== null) after = was.children[i];
    if (i !== null) continue;
    const near = after ?? kept[0];
    const prefix = continuationPrefix(job.stored, startOf(near));
    const text = was.type === 'list'
      ? newItem(job, was, now.children[j], j, prefix)
      : textOf(job, now.children[j], prefix);
    const isAfterNew = steps.some(([a, b]) =>
      b === j - 1 && (a === null || meaning(was.children[a]) !== meaning(now.children[b])));
    const known = after && was.type === 'root' && isAfterNew ? snippetGap(job, now.children[j - 1], now.children[j]) : null;
    const gap = known ?? gapBetween(job, was, now, j, prefix);
    if (after) job.patches.insert(endOf(after), gap + text + gapBeforeOld(job, was, after, steps, j));
    else job.patches.insert(startOf(near), text + gap);
  }
}

// A list or a table can stand on the line after a paragraph. After another
// block it needs a blank line, or it becomes a part of that block.
function gapBeforeOld(job, was, after, steps, j) {
  const isLast = steps.findIndex(([, b]) => b === j) + 1;
  const next = was.siblings[was.siblings.indexOf(after) + 1];
  if (was.type !== 'root' || !next || steps[isLast]?.[0] === null) return '';
  return /\n[ \t]*\r?\n/.test(job.stored.slice(endOf(after), startOf(next))) ? '' : job.lineEnding;
}

// A new item gets the marker of its list, and the same spaces after it.
function newItem(job, list, item, index, prefix) {
  const raw = ownText(job, item);
  const first = LIST_MARKER.exec(job.stored.slice(startOf(list.children[0])));
  const written = LIST_MARKER.exec(raw);
  const mark = list.ordered ? numberFor(job, list, index) + first[2] : first[0].trimEnd();
  const marker = mark.padEnd(Math.max(first[0].length, mark.length + 1));
  const oldPrefix = continuationPrefix(job.edited, startOf(item)) + ' '.repeat(written[0].length);
  const content = changePrefix(raw.slice(written[0].length), oldPrefix, prefix + ' '.repeat(marker.length), job.lineEnding);
  return (marker + content).trimEnd();
}

// Some people write "1." for each item. Then a new item gets "1." too.
function numberFor(job, list, index) {
  const numbers = list.children.map((item) => LIST_MARKER.exec(job.stored.slice(startOf(item)))?.[1]);
  const allEqual = numbers.length > 1 && new Set(numbers).size === 1;
  return allEqual ? numbers[0] : String((list.start ?? 1) + index);
}

function gapBetween(job, was, now, index, prefix) {
  const newLine = job.lineEnding + prefix;
  const blankLine = job.lineEnding + prefix.trimEnd() + newLine;
  if (was.type === 'root') return blankLine;
  const sample = was.type === 'list' && was.children.length > 1
    ? job.stored.slice(endOf(was.children[0]), startOf(was.children[1]))
    : job.edited.slice(...editedGap(now, index));
  return /\n[\s>]*\n/.test(sample) ? blankLine : newLine;
}

function editedGap(now, index) {
  const left = Math.max(index - 1, 0);
  if (now.children.length < 2) return [0, 0];
  return [endOf(now.children[left]), startOf(now.children[left + 1])];
}

// When the block between two lists goes, two lists with the same marker
// become one. Give the second list another marker. This changes text that
// the person did not touch, so the check in `audit.js` reports it.
function keepListsApart(job, was, steps) {
  const children = steps.filter(([, j]) => j !== null).map(([i]) => (i === null ? null : was.children[i]));
  for (let at = 1; at < children.length; at++) {
    const [left, right] = [children[at - 1], children[at]];
    if (!left || !right) continue;
    if (was.children.indexOf(right) === was.children.indexOf(left) + 1) continue;
    keepApart(job.patches, job.stored, left, right);
  }
}

// A click on a checkbox changes one character.
function changeCheckbox(job, was, now) {
  if (was.type !== 'listItem' || now.type !== 'listItem') return false;
  if (was.checked == null || now.checked == null) return false;
  const at = job.stored.indexOf('[', startOf(was)) + 1;
  if (was.checked !== now.checked) job.patches.replace(at, at + 1, now.checked ? 'x' : ' ');
  return true;
}

// ---- Tables -------------------------------------------------------------

function changeTable(job, was, now) {
  const width = was.children[0].children.length;
  if (was.children.some((row) => row.children.length > width) && !sameWidth(was, now)) return false;
  if (sameWidth(was, now)) {
    if (!changeAlignment(job, was, now)) return false;
    return changeRows(job, was, now);
  }
  // A change of the columns together with the rows is written again.
  if (was.children.length !== now.children.length) return false;
  return changeColumns(job, was, now);
}

const widthOf = (table) => Math.max(...table.children.map((row) => row.children.length));
// The editor fills a short row, and gives a header cell to each extra cell.
const sameWidth = (was, now) => widthOf(was) === widthOf(now);

function changeAlignment(job, was, now) {
  const { cells } = delimiterRow(job.stored, was);
  for (let column = 0; column < was.children[0].children.length; column++) {
    const [old, next] = [was.align[column] ?? 'left', now.align[column] ?? 'left'];
    if (old === next) continue;
    if (!cells[column]) return false;
    job.patches.replace(cells[column].from, cells[column].to, dashes(next));
  }
  return true;
}

function changeRows(job, was, now) {
  const steps = alignNodes(was.children, now.children, meaning, likeness);
  // The header is the first row, whatever is in it.
  if (steps[0][0] !== 0 || steps[0][1] !== 0) return false;
  let after = 0;
  for (const [i, j] of steps) {
    if (i === null) {
      job.patches.insert(rowEnd(job, was, after), newRow(job, was, now.children[j]));
    } else if (j === null) {
      job.patches.remove(rowEnd(job, was, i - 1), rowEnd(job, was, i));
    } else if (!changeRow(job, was.children[i], now.children[j])) {
      return false;
    }
    if (i !== null) after = i;
  }
  return true;
}

// The row of dashes belongs to the header.
function rowEnd(job, table, index) {
  if (index === 0) return delimiterRow(job.stored, table).to;
  return lineEnd(job.stored, endOf(table.children[index]));
}

function newRow(job, table, row) {
  const start = lineStart(job.stored, startOf(table.children[0]));
  const prefix = continuationPrefix(job.stored, startOf(table));
  // A table in a list item starts after the marker, so take the spaces.
  const line = job.stored.slice(start, startOf(table)).trim() ? prefix : job.stored.slice(start, startOf(table));
  const cells = row.children.map((cell) => {
    const { from, to } = cellContent(job.edited, cell);
    return job.edited.slice(from, to);
  });
  return `${job.lineEnding}${line}| ${cells.join(' | ')} |`;
}

function changeRow(job, was, now) {
  for (let column = 0; column < now.children.length; column++) {
    const [old, next] = [was.children[column], now.children[column]];
    if (old) change(job, old, next);
    // A short row has no text for this cell.
    else if (next.children.length) return false;
  }
  return true;
}

function changeCell(job, was, now) {
  const { from, to } = cellContent(job.edited, now);
  const text = job.edited.slice(from, to);
  if (was.children.length && now.children.length) return changeInline(job, was, now);
  if (was.children.length) {
    const old = cellContent(job.stored, was);
    return job.patches.remove(old.from, old.to);
  }
  const { inside } = cellRange(job.stored, was);
  // Use the spaces that the cell has.
  const room = inside.to - inside.from;
  if (room >= 2) return job.patches.replace(inside.from + 1, inside.from + 1, text);
  return job.patches.replace(inside.from, inside.to, ` ${text} `);
}

function changeColumns(job, was, now) {
  const steps = alignNodes(columnsOf(was), columnsOf(now), (column) => column.key, columnLikeness);
  const lines = [delimiterRow(job.stored, was).cells, ...was.children.map((row) => rowCells(job, row))];
  if (lines.some((cells) => cells.length !== was.children[0].children.length)) return false;
  // Each new column goes after an old one, so the first must be an old one.
  if (steps[0][0] === null || steps.every(([i, j]) => i === null || j === null)) return false;

  let after = 0;
  for (const [i, j] of steps) {
    if (i === null) insertColumn(job, lines, now, after, j);
    else if (j === null) for (const cells of lines) removeCell(job, cells, i);
    else was.children.forEach((row, at) => change(job, row.children[i], now.children[at].children[j]));
    if (i !== null) after = i;
  }
  return true;
}

function columnsOf(table) {
  return Array.from({ length: widthOf(table) }, (_, at) => {
    const cells = table.children.map((row) => row.children[at]);
    return { cells, key: cells.map((cell) => (cell ? meaning(cell) : '')).join() };
  });
}

function columnLikeness(a, b) {
  const same = a.cells.filter((cell, at) => cell && b.cells[at] && meaning(cell) === meaning(b.cells[at]));
  return same.length / a.cells.length;
}

const rowCells = (job, row) => row.children.map((cell) => cellRange(job.stored, cell));

function insertColumn(job, [delimiters, ...rows], now, after, column) {
  const at = delimiters[after].inside.to;
  const spaced = job.stored[at - 1] === ' ';
  const line = dashes(now.align[column] === 'left' ? null : now.align[column]);
  job.patches.insert(at, spaced ? `| ${line} ` : `|${line}`);
  rows.forEach((cells, index) => {
    const { from, to } = cellContent(job.edited, now.children[index].children[column]);
    job.patches.insert(cells[after].to, `| ${job.edited.slice(from, to)} `);
  });
}

// Take the pipe before the cell with it. The first cell takes the one after.
function removeCell(job, cells, column) {
  const cell = cells[column];
  if (column === 0) job.patches.remove(startOfCell(cell), startOfCell(cells[1]));
  // A cell of a row starts at its pipe. A cell of the row of dashes does not.
  else if (cell.isDashes) job.patches.remove(cells[column - 1].inside.to, cell.inside.to);
  else job.patches.remove(cell.from, cell.to);
}

const startOfCell = (cell) => (cell.isDashes ? cell.inside.from : cell.from);
