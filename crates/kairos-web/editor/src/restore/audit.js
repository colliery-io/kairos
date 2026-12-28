// Checks a result against the stored text, without knowing how the result was
// made. It answers one question: did text change that the person did not
// touch? The two texts are read as a row of blocks (a paragraph, a table
// cell, a block of code) with the text between them.

import { matchKeys } from './align.js';
import { changedSpans, codeAtoms, inlineAtoms } from './atoms.js';
import { changePrefix, continuationPrefix, dropPrefix, lineStart } from './lines.js';
import { cellRange, delimiterRow } from './table.js';
import { endOf, meaning, ownMeaning, startOf } from './tree.js';

const CONTAINERS = new Set([
  'root', 'list', 'listItem', 'blockquote', 'footnoteDefinition', 'table', 'tableRow',
]);

/** `null` when only edited blocks changed, or the reason why it is not sure. */
export function findUntouchedChange(stored, result) {
  const before = blocksOf(stored);
  const after = blocksOf(result);
  const matches = matchKeys(before.map(placeKey), after.map(placeKey));

  if (losesText(before, after)) return 'an untouched block has another text';
  let left = [-1, -1];
  for (const right of [...matches, [before.length, after.length]]) {
    const reason = checkRegion(region(stored.text, before, left[0], right[0]), region(result.text, after, left[1], right[1]));
    if (reason) return reason;
    left = right;
  }
  return null;
}

function blocksOf({ text, tree }) {
  const blocks = [];
  const add = (from, to, key, path, node = null) => {
    const raw = text.slice(from, to);
    const plain = changePrefix(raw, continuationPrefix(text, from), '', '\n');
    blocks.push({ from, to, key, path, raw, plain, marker: markerBefore(text, from), node });
  };
  const visit = (node, path) => {
    if (node.type === 'definition') {
      add(startOf(node), endOf(node), `definition ${text.slice(startOf(node), endOf(node))}`, '');
      return;
    }
    if (node.type === 'tableCell') {
      // The spaces around the content are a part of the cell.
      const { from, to } = cellRange(text, node).inside;
      add(from, to, meaning(node), path, node);
      return;
    }
    if (!CONTAINERS.has(node.type) || (node.type !== 'root' && !node.siblings.length)) {
      add(startOf(node), endOf(node), meaning(node), path, node);
      return;
    }
    node.siblings.forEach((child, at) => {
      visit(child, `${path}/${containerKey(node, at)}`);
      if (node.type === 'table' && at === 0) {
        for (const { inside: { from, to } } of delimiterRow(text, node).cells) {
          // The key has the alignment, and not the number of dashes.
          add(from, to, `dashes ${text.slice(from, to).trim().replace(/-+/, '-')}`, path);
        }
      }
    });
  };
  visit(tree, '');
  return blocks;
}

// The checkbox and the first number belong to the first block of a list, so
// a change of them does not count as a change of each block below.
function containerKey(node, at) {
  if (node.type === 'list') return node.ordered ? `ordered ${at === 0 ? node.start : ''}` : 'bullets';
  if (node.type === 'listItem' && at > 0) return 'listItem';
  if (node.type === 'table') return 'table';
  return ownMeaning(node);
}

// With the text in the key, the new one of two equal blocks is not taken for
// the old one. `losesText` finds the blocks whose text changed.
const placeKey = (block) => `${block.path} ${block.key} ${block.raw}`;

/** The blocks between two matched blocks, and each text around them. */
function region(text, blocks, left, right) {
  const inside = blocks.slice(left + 1, right);
  const from = left < 0 ? 0 : blocks[left].to;
  const to = right >= blocks.length ? text.length : blocks[right].from;
  const edges = [from, ...inside.flatMap((block) => [block.from, block.to]), to];
  const gaps = [];
  for (let at = 0; at < edges.length; at += 2) gaps.push(text.slice(edges[at], edges[at + 1]));
  return { blocks: inside, gaps, text: text.slice(from, to), source: text };
}

function checkRegion(before, after) {
  const isDefinition = (block) => block.key.startsWith('definition ');
  if (before.blocks.some(isDefinition) || after.blocks.some(isDefinition)) return 'a link definition changed';
  if (!before.blocks.length && !after.blocks.length) {
    return before.text === after.text ? null : 'the text between two untouched blocks changed';
  }
  if (!before.blocks.length) return isOneInsert(before.text, after.text) ? null : 'more changed around a new block';
  if (!after.blocks.length) return isOneInsert(after.text, before.text) ? null : 'more changed around a removed block';
  return checkGaps(before, after) ?? checkWords(before, after);
}

// A block that means the same as before keeps its text, also when it moved.
// Two blocks can mean the same and be written in different ways, so compare
// all the texts of one meaning.
function losesText(before, after) {
  const inPlace = ({ path, key }) => `${path} ${key}`;
  const withMarker = ({ marker, plain }) => marker + plain;
  return losesTextOf(before, after, ({ key }) => key, ({ plain }) => plain)
    || losesTextOf(before, after, inPlace, withMarker);
}

function losesTextOf(before, after, keyOf, textOf) {
  const textsBefore = textsByKey(before, keyOf, textOf);
  for (const [key, texts] of textsByKey(after, keyOf, textOf)) {
    const known = textsBefore.get(key) ?? [];
    const [fewer, more] = texts.length < known.length ? [texts, [...known]] : [known, [...texts]];
    for (const text of fewer) {
      const at = more.indexOf(text);
      if (at < 0) return true;
      more.splice(at, 1);
    }
  }
  return false;
}

function textsByKey(blocks, keyOf, textOf) {
  const texts = new Map();
  for (const block of blocks) {
    const key = keyOf(block);
    texts.set(key, [...(texts.get(key) ?? []), textOf(block)]);
  }
  return texts;
}

// The bullet, or what comes after the number: a list can get other numbers.
function markerBefore(text, offset) {
  return /([-*+.)])[ \t]+(?:\[[ xX]\][ \t]+)?$/.exec(text.slice(lineStart(text, offset), offset))?.[1] ?? '';
}

/** Whether `long` is `short` with text added in one place. */
function isOneInsert(short, long) {
  let head = 0;
  while (head < short.length && short[head] === long[head]) head++;
  let tail = 0;
  while (tail < short.length - head && short[short.length - 1 - tail] === long[long.length - 1 - tail]) tail++;
  return head + tail >= short.length && long.length >= short.length;
}

// With as many blocks as before, each block took the place of one block, and
// each gap must stay. Else only the first and the last gap can be compared.
function checkGaps(before, after) {
  const count = before.gaps.length;
  const places = count === after.gaps.length
    ? before.gaps.map((_, at) => [at, at])
    : [[0, 0], [count - 1, after.gaps.length - 1]];
  const changed = places.some(([at, to]) => !isSameGap(before, at, after, to));
  return changed ? 'the text next to an edited block changed' : null;
}

// `gaps[at]` is between `blocks[at - 1]` and `blocks[at]`. A block that went
// into a list has a marker before it now, and a block that took the place of
// a table has no pipe after it.
function isSameGap(before, at, after, to) {
  let [old, next] = [before.gaps[at], after.gaps[to]];
  if (isNewPlace(before.blocks[at - 1], after.blocks[to - 1])) {
    [old, next] = [old, next].map((gap) => gap.replace(/^[^\r\n]*/, ''));
  }
  if (isNewPlace(before.blocks[at], after.blocks[to])) {
    [old, next] = [old, next].map((gap) => gap.replace(/[^\r\n]*$/, ''));
  }
  return old === next;
}

const isNewPlace = (old, next) => Boolean(old && next) && old.path !== next.path;

// Inside the edited blocks, only the changed words may have another text.
// All the blocks of the region are read as one row of characters, because a
// person can split a paragraph or join two.
function checkWords(before, after) {
  const [a, b] = [charactersIn(before), charactersIn(after)];
  if (!a || !b) return 'an edited block cannot be compared';
  let [doneA, doneB] = [0, 0];
  const end = { a: [a.length, a.length], b: [b.length, b.length] };
  for (const { a: [a1, a2], b: [b1, b2] } of [...changedSpans(a, b), end]) {
    if (!isSameText(a.slice(doneA, a1), b.slice(doneB, b1))) return 'an untouched word has another text';
    if (!isOnlyTheEdit(a, a1, a2, b, b1, b2)) return 'more changed next to an edited word';
    [doneA, doneB] = [a2, b2];
  }
  return null;
}

const isSameText = (a, b) => a.every((atom, at) =>
  atom.raw === b[at].raw && (at === 0 || atom.block !== a[at - 1].block || atom.before === b[at].before));

// The marks (`**`, `[`) around the changed characters must stay, unless the
// edit made text bold or a link, or took that away.
function isOnlyTheEdit(a, a1, a2, b, b1, b2) {
  const [old, next] = [a.slice(a1, a2), b.slice(b1, b2)];
  if ([...old, ...next].some(({ isEdge }) => isEdge) || !a[a2]) return true;
  if (marksChanged(old, next, [a[a1 - 1].marks, a[a2].marks])) return true;

  const [oldText, newText] = [textBetween(a, a1, a2), textBetween(b, b1, b2)];
  if (!old.length) return isOneInsert(oldText, newText);
  if (!next.length) return isOneInsert(newText, oldText);
  return old[0].before === next[0].before && a[a2].before === b[b2].before;
}

function marksChanged(old, next, around) {
  const marksOf = (atoms) => [...new Set(atoms.map(({ marks }) => marks))].sort().join('\n');
  if (old.length && next.length) return marksOf(old) !== marksOf(next);
  return [...old, ...next].some(({ marks }) => !around.includes(marks));
}

/** All the text between two characters that did not change. */
const textBetween = (atoms, from, to) =>
  atoms.slice(from, to).map(({ before, raw }) => before + raw).join('') + atoms[to].before;

// The characters with their text (`raw`) and the marks before it (`before`).
// Each block has an edge at its start and its end, so the text before the
// first word, such as the marks of a heading, is compared too.
function charactersIn({ blocks, source }) {
  const all = [];
  for (const [block, { from, to, node }] of blocks.entries()) {
    const atoms = atomsOf(source, node);
    if (!atoms) return null;
    const prefix = continuationPrefix(source, node && node.type !== 'tableCell' ? startOf(node) : from);
    const textIn = (start, end) => dropPrefix(source.slice(start, end), prefix);
    const edge = (at) => ({ key: `edge ${node?.type}`, isEdge: true, char: null, marks: '', from: at, to: at });
    let done = from;
    for (const atom of [edge(from), ...atoms, edge(to)]) {
      all.push({ ...atom, block, before: textIn(done, atom.from), raw: textIn(atom.from, atom.to) });
      done = atom.to;
    }
  }
  return all;
}

function atomsOf(source, node) {
  if (!node) return []; // the dashes of a table: `losesText` compares them
  if (['paragraph', 'heading', 'tableCell'].includes(node.type)) return inlineAtoms(source, node);
  if (node.type === 'code') return codeAtoms(source, node);
  return [{ key: meaning(node), char: null, marks: '', from: startOf(node), to: endOf(node) }];
}
