// The parser finds some links late: `[see https://example.com]`. It cuts a text
// in parts for them, and the parts have no position. This gives them one.

import { readCharacter } from './characters.js';

/** Give a position to each inline node of the tree that has none. */
export function placeLostNodes(text, node) {
  const children = node.children ?? [];
  for (let at = 0; at < children.length; at++) {
    if (children[at].position) continue;
    let end = at;
    while (end < children.length && !children[end].position) end++;
    const from = children[at - 1]?.position.end.offset ?? contentStart(text, node);
    const to = children[end]?.position.start.offset ?? contentEnd(text, node);
    placeParts(text, children.slice(at, end), from, to);
    at = end;
  }
  for (const child of children) placeLostNodes(text, child);
}

function placeParts(text, parts, from, to) {
  let at = from;
  for (const part of parts) {
    const [start, value] = [at, valueOf(part)];
    let read = '';
    while (read.length < value.length && at < to) {
      const { char, length } = readCharacter(text.slice(at, to));
      read += char;
      at += length;
    }
    setPosition(part, start, at);
  }
}

const valueOf = (node) => node.value ?? node.children.map(valueOf).join('');

function setPosition(node, start, end) {
  node.position = { start: { offset: start }, end: { offset: end } };
  for (const child of node.children ?? []) setPosition(child, start, end);
}

// What each kind of node has before and after its content.
const OPENS = { emphasis: /^./, strong: /^../, delete: /^~+/, heading: /^#+[ \t]+/, tableCell: /^\|?[ \t]*/ };
const CLOSES = {
  emphasis: /.$/,
  strong: /..$/,
  delete: /~+$/,
  heading: /[ \t]*(?:\r?\n[ \t>]*(?:=+|-+)|[ \t]#+)?[ \t]*$/,
  tableCell: /[ \t]*\|?[ \t]*$/,
};

function contentStart(text, node) {
  const { start, end } = node.position;
  return start.offset + lengthOf(OPENS[node.type], text.slice(start.offset, end.offset));
}

function contentEnd(text, node) {
  const { start, end } = node.position;
  return end.offset - lengthOf(CLOSES[node.type], text.slice(start.offset, end.offset));
}

const lengthOf = (pattern, raw) => pattern?.exec(raw)?.[0].length ?? 0;
