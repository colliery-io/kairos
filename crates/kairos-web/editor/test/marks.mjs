// The word MARK shows the place of an edit in a stored text.

import { cellContent } from '../src/restore/table.js';
import { parse } from '../src/restore/tree.js';

const TEXT_BLOCKS = ['paragraph', 'heading', 'tableCell'];
const startOf = (node) => node.position.start.offset;
const endOf = (node) => node.position.end.offset;

/** Put MARK after a word of a random text block. */
export function withMark(random, text) {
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

export function markedBlock(text) {
  let found = null;
  const visit = (node) => {
    if (TEXT_BLOCKS.includes(node.type) && text.slice(startOf(node), endOf(node)).includes('MARK')) found ??= node;
    for (const child of node.children ?? []) visit(child);
  };
  visit(parse(text));
  if (found?.type === 'tableCell') return cellContent(text, found);
  return found && { from: startOf(found), to: endOf(found) };
}
