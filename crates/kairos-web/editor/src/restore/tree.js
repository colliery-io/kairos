// The Markdown tree, and what a node means without the way it was written.
//
// "Meaning" leaves out the choices that Markdown gives a writer: the bullet
// character, the padding of a table, the place of a soft line break, a tight
// or a loose list, a reference link or an inline link. Two nodes with the
// same meaning look the same in the editor, so the stored text can stay.

import remarkGfm from 'remark-gfm';
import remarkParse from 'remark-parse';
import { unified } from 'unified';

import { placeLostNodes } from './places.js';

const parser = unified().use(remarkParse).use(remarkGfm);

export const startOf = (node) => node.position.start.offset;
export const endOf = (node) => node.position.end.offset;

/**
 * Parse Markdown. Definitions have no place in the editor, so they leave
 * `children`; `siblings` keeps each node in its order, and `definitions`
 * lists them at the root. A reference link becomes the link that it means.
 */
export function parse(text) {
  const root = parser.parse(text);
  placeLostNodes(text, root);
  const targets = new Map();
  const definitions = [];
  visit(root, (node) => {
    if (node.type !== 'definition') return;
    definitions.push(node);
    // The first definition of a label wins, as CommonMark says.
    if (!targets.has(node.identifier)) targets.set(node.identifier, node);
  });
  visit(root, (node) => {
    if (node.type === 'linkReference') pointAt(node, 'link', targets);
    if (node.type === 'imageReference') pointAt(node, 'image', targets);
    if (!node.children) return;
    if (node.type === 'listItem') startAfterCheckbox(node);
    node.siblings = node.children;
    node.children = node.children.filter((child) => child.type !== 'definition');
  });
  root.definitions = definitions;
  markRepeated(root, []);
  return root;
}

function pointAt(node, type, targets) {
  const target = targets.get(node.identifier);
  if (!target) return;
  node.type = type;
  node.url = target.url;
  node.title = target.title;
}

function markRepeated(node, marks) {
  const isMark = ['emphasis', 'strong', 'delete'].includes(node.type);
  if (isMark && marks.includes(node.type)) node.isRepeated = true;
  const inside = isMark ? [...marks, node.type] : marks;
  for (const child of node.children ?? []) markRepeated(child, inside);
}

// After "[x] ", the parser counts the space as a part of the paragraph when
// the text starts with a bold word, but not when it starts with a plain one.
function startAfterCheckbox(item) {
  const [first] = item.children;
  if (item.checked == null || first?.type !== 'paragraph' || !first.children.length) return;
  first.position.start = first.children[0].position.start;
}

function visit(node, enter) {
  enter(node);
  for (const child of node.children ?? []) visit(child, enter);
}

const NOT_MEANING = new Set([
  'type', 'position', 'children', 'siblings', 'definitions', 'data',
  'spread', 'label', 'referenceType', 'isRepeated',
]);

/** The meaning of the node itself, without its children. */
export function ownMeaning(node) {
  const own = { type: node.type };
  for (const name of Object.keys(node).sort()) {
    if (!NOT_MEANING.has(name)) own[name] = meaningOfAttribute(node, name);
  }
  if (node.type === 'link' || node.type === 'image') delete own.identifier;
  return JSON.stringify(own);
}

function meaningOfAttribute(node, name) {
  const value = node[name] ?? null;
  if (name === 'align') return usedAlignments(value);
  if (name !== 'value') return value;
  const text = value.replace(/\r\n?/g, '\n');
  if (node.type === 'inlineCode') return codeValue(node);
  if (node.type === 'text') return text.replace(/[ \t]*\n[ \t]*/g, '\n');
  return text;
}

/** The value of inline code. A line break in it is a space. */
export const codeValue = (node) => node.value.replace(/[ \t]*(?:\r\n|\n|\r)[ \t]*/g, ' ');

// The editor shows a column with no alignment as a left column. It also
// widens a table that has a row with too many cells.
function usedAlignments(align) {
  const used = align.map((side) => (side === 'left' ? null : side));
  return withoutTail(used, (side) => side == null);
}

const meanings = new WeakMap();

/** The meaning of a node and all that is in it. */
export function meaning(node) {
  let known = meanings.get(node);
  if (known === undefined) {
    known = ownMeaning(node);
    if (node.children) known += `[${contentMeaning(node)}]`;
    meanings.set(node, known);
  }
  return known;
}

/** The meaning of what is in a node, without the node itself. */
export const contentMeaning = (node) => childMeanings(node).join();

function childMeanings(node) {
  if (node.type === 'tableRow') {
    return withoutTail(node.children, (cell) => cell.children.length === 0).map(meaning);
  }
  if (!node.children.some((child) => child.isRepeated)) return node.children.map(meaning);
  return joinedTexts(node.children.flatMap(withoutRepeated)).map(meaning);
}

// Bold in bold is bold: the editor cannot say it two times, and nobody can
// see it. So the inner one means only what is in it.
function withoutRepeated(node) {
  return node.isRepeated ? node.children.flatMap(withoutRepeated) : [node];
}

function joinedTexts(nodes) {
  const joined = [];
  for (const node of nodes) {
    const last = joined.at(-1);
    if (node.type === 'text' && last?.type === 'text') {
      joined[joined.length - 1] = { type: 'text', value: last.value + node.value };
    } else {
      joined.push(node);
    }
  }
  return joined;
}

function withoutTail(list, isBlank) {
  let end = list.length;
  while (end > 0 && isBlank(list[end - 1])) end--;
  return list.slice(0, end);
}

/** Whether two texts mean the same document. */
export const sameMeaning = (a, b) => meaning(parse(a)) === meaning(parse(b));
