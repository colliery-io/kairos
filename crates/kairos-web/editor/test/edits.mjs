// Random edits of a Markdown tree, as an editor does them, and what each edit
// may change. The tree is written with remark, which writes the whole
// document in its own style, as an editor does.

import remarkGfm from 'remark-gfm';
import remarkParse from 'remark-parse';
import remarkStringify from 'remark-stringify';
import { unified } from 'unified';

import { placeLostNodes } from '../src/restore/places.js';

const markdown = unified().use(remarkParse).use(remarkGfm).use(remarkStringify, { bullet: '*', rule: '-' });

const start = (node) => node.position.start.offset;
const end = (node) => node.position.end.offset;
const text = (value) => ({ type: 'text', value });
const paragraph = (value) => ({ type: 'paragraph', children: [text(value)] });
const NEW_TEXT = ['new', 'new words', 'a_b', '2*3', '[x] y', '<T>', 'a | b', '1. one', '# no', 'end\\'];

/**
 * Do one random edit. Returns `null` when the document has no place for it,
 * else `{ name, edited, allowed }`. `allowed` is what the edit may change:
 * - `{ kind: 'change', from, to }`: only this range of the stored text;
 * - `{ kind: 'insert' }` or `{ kind: 'remove' }`: one insert or one removal;
 * - `{ kind: 'same' }`: nothing;
 * - `{ kind: 'blocks', kept }`: each of these texts of a block or a cell stays.
 */
export function randomEdit(random, stored) {
  const tree = markdown.parse(stored);
  placeLostNodes(stored, tree);
  const nodes = [];
  const visit = (node, parent) => {
    nodes.push({ node, parent });
    for (const child of node.children ?? []) visit(child, node);
  };
  visit(tree, null);
  const name = random.pick(Object.keys(EDITS));
  const allowed = EDITS[name]({ random, stored, tree, nodes });
  if (!allowed) return null;
  return { name, edited: markdown.stringify(tree), allowed };
}

const change = (from, to) => ({ kind: 'change', from, to });

function pickNode({ random, nodes }, fits) {
  const found = nodes.filter(({ node, parent }) => fits(node, parent));
  return found.length ? random.pick(found) : null;
}

const hasText = (node) => ['paragraph', 'heading', 'tableCell'].includes(node.type) && node.children.length > 0;
const contentOf = (node) => change(start(node.children[0]), end(node.children.at(-1)));

/** What remark writes for a text that nobody edited. */
export const writeUnedited = (stored) => markdown.stringify(markdown.parse(stored));

/** Type " new" after MARK, and write the document as an editor does. */
export function typeAfterMark(stored) {
  const tree = markdown.parse(stored);
  const visit = (node) => {
    if (node.type === 'text') node.value = node.value.replace('MARK', 'MARK new');
    for (const child of node.children ?? []) visit(child);
  };
  visit(tree);
  return markdown.stringify(tree);
}

const EDITS = {
  addWord(doc) {
    const found = pickNode(doc, hasText);
    if (!found) return null;
    const allowed = contentOf(found.node);
    found.node.children.push(text(` ${doc.random.pick(NEW_TEXT)}`));
    return allowed;
  },

  changeText(doc) {
    const found = pickNode(doc, (node, parent) => node.type === 'text' && hasText(parent) && node.value.length > 2);
    if (!found) return null;
    const { value } = found.node;
    const from = doc.random.between(1, value.length - 1);
    const to = Math.min(from + doc.random.below(4), value.length - 1);
    const allowed = contentOf(found.parent);
    found.node.value = value.slice(0, from) + doc.random.pick(NEW_TEXT) + value.slice(to);
    return allowed;
  },

  makeBold(doc) {
    const plain = (node, parent) => node.type === 'text' && hasText(parent) && /^[a-z]{2,} /.test(node.value);
    const found = pickNode(doc, plain);
    if (!found) return null;
    const allowed = contentOf(found.parent);
    const { node, parent } = found;
    const word = /^[a-z]+/.exec(node.value)[0];
    const bold = { type: 'strong', children: [text(word)] };
    parent.children.splice(parent.children.indexOf(node), 1, bold, text(node.value.slice(word.length)));
    return allowed;
  },

  fillOrClearCell(doc) {
    const found = pickNode(doc, (node) => node.type === 'tableCell');
    if (!found) return null;
    const { node } = found;
    const cell = change(start(node), end(node));
    const allowed = node.children.length ? contentOf(node) : cell;
    node.children = node.children.length ? [] : [text('filled')];
    return allowed;
  },

  toggleTask(doc) {
    const found = pickNode(doc, (node) => node.type === 'listItem' && node.checked != null);
    if (!found) return null;
    const at = doc.stored.indexOf('[', start(found.node)) + 1;
    found.node.checked = !found.node.checked;
    return change(at, at + 1);
  },

  changeCode(doc) {
    const found = pickNode(doc, (node) => node.type === 'code');
    if (!found) return null;
    found.node.value += '\nnew line';
    return change(start(found.node), end(found.node));
  },

  addBlock(doc) {
    const { tree, random } = doc;
    const block = random.pick([
      () => paragraph('New block.'),
      () => ({ type: 'heading', depth: 2, children: [text('New')] }),
      () => ({ type: 'code', lang: 'js', value: 'new();' }),
    ])();
    tree.children.splice(random.between(0, tree.children.length), 0, block);
    return { kind: 'insert' };
  },

  removeBlock(doc) {
    const found = pickNode(doc, (node, parent) => parent?.type === 'root' && node.type !== 'definition');
    if (!found) return null;
    remove(found);
    return { kind: 'remove' };
  },

  addItem(doc) {
    const found = pickNode(doc, (node) => node.type === 'list');
    if (!found) return null;
    const { node } = found;
    const checked = node.children[0].checked == null ? null : false;
    const item = { type: 'listItem', checked, children: [paragraph('New item')] };
    node.children.splice(doc.random.between(0, node.children.length), 0, item);
    return { kind: 'insert' };
  },

  removeItem(doc) {
    const found = pickNode(doc, (node, parent) => node.type === 'listItem' && parent.children.length > 1);
    if (!found) return null;
    remove(found);
    return { kind: 'remove' };
  },

  addRow(doc) {
    const found = pickNode(doc, (node) => node.type === 'table');
    if (!found) return null;
    const { node } = found;
    const cells = node.children[0].children.map(() => ({ type: 'tableCell', children: doc.random.chance(0.5) ? [text('n')] : [] }));
    node.children.splice(doc.random.between(1, node.children.length), 0, { type: 'tableRow', children: cells });
    return { kind: 'insert' };
  },

  removeRow(doc) {
    const found = pickNode(doc, (node, parent) => node.type === 'tableRow' && parent.children.indexOf(node) > 0);
    if (!found) return null;
    remove(found);
    return { kind: 'remove' };
  },

  addColumn(doc) {
    const found = pickNode(doc, isEven);
    if (!found) return null;
    const { node } = found;
    const at = doc.random.between(1, node.children[0].children.length);
    const kept = cellTexts(doc.stored, node);
    for (const row of node.children) row.children.splice(at, 0, { type: 'tableCell', children: [text('n')] });
    node.align.splice(at, 0, null);
    return { kind: 'blocks', kept };
  },

  removeColumn(doc) {
    const found = pickNode(doc, (node) => isEven(node) && node.children[0].children.length > 1);
    if (!found) return null;
    const { node } = found;
    const at = doc.random.below(node.children[0].children.length);
    for (const row of node.children) row.children.splice(at, 1);
    node.align.splice(at, 1);
    return { kind: 'blocks', kept: cellTexts(doc.stored, node) };
  },

  moveBlock(doc) {
    const { tree, random, stored } = doc;
    // The editor does not show a link definition, so nobody can move one.
    const blocks = tree.children.filter((node) => node.type !== 'definition');
    if (blocks.length < 2) return null;
    const moved = random.pick(blocks);
    tree.children.splice(tree.children.indexOf(moved), 1);
    const kept = blocks.filter((node) => node !== moved).map((node) => stored.slice(start(node), end(node)));
    tree.children.splice(random.between(0, tree.children.length), 0, moved);
    return { kind: 'blocks', kept };
  },

  undo: () => ({ kind: 'same' }),
};

const isEven = (node) =>
  node.type === 'table' && node.children.every((row) => row.children.length === node.children[0].children.length);

const tablesIn = (node) => (node.type === 'table' ? [node] : (node.children ?? []).flatMap(tablesIn));

function cellTexts(stored, table) {
  const cells = table.children.flatMap((row) => row.children).filter((cell) => cell.children.length);
  return cells.map((cell) => stored.slice(start(cell.children[0]), end(cell.children.at(-1))));
}

function remove({ node, parent }) {
  parent.children.splice(parent.children.indexOf(node), 1);
}

/** The text of each block of the document, without the link definitions. */
export function textsOfBlocks(text) {
  const blocks = markdown.parse(text).children.filter((node) => node.type !== 'definition');
  return blocks.map((node) => text.slice(start(node), end(node)));
}

/** Why the result changes more than the edit may change, or `null`. */
export function findForbiddenChange(stored, result, allowed) {
  if (allowed.kind === 'same') return stored === result ? null : 'the text changed';
  if (allowed.kind === 'insert') return isOneInsert(stored, result) ? null : 'it is not one insert';
  if (allowed.kind === 'remove') return isOneInsert(result, stored) ? null : 'it is not one removal';
  if (allowed.kind === 'blocks') {
    const tree = markdown.parse(result);
    placeLostNodes(result, tree);
    const texts = textsOfBlocks(result);
    for (const node of tree.children.flatMap(tablesIn)) texts.push(...cellTexts(result, node));
    for (const block of allowed.kept) {
      const found = texts.indexOf(block);
      if (found < 0) return `this block changed: ${JSON.stringify(block)}`;
      texts.splice(found, 1);
    }
    return null;
  }
  const before = stored.slice(0, allowed.from);
  const after = stored.slice(allowed.to);
  const inside = result.slice(before.length, result.length - after.length);
  if (result.length < before.length + after.length) return 'text outside the block is gone';
  if (!result.startsWith(before) || !result.endsWith(after)) return 'text outside the block changed';
  const touchesLineEnd = (block) => /^[\r\n]|[\r\n]$/.test(block);
  const wasInside = stored.slice(allowed.from, allowed.to);
  return touchesLineEnd(inside) && !touchesLineEnd(wasInside) ? 'there is a new line next to the block' : null;
}

function isOneInsert(short, long) {
  let head = 0;
  while (head < short.length && short[head] === long[head]) head++;
  return short.length <= long.length && long.endsWith(short.slice(head));
}
