// The parts of a table that the Markdown tree does not have.

import { endOf, startOf } from './tree.js';
import { lineEnd, lineStart } from './lines.js';

/**
 * The row of dashes, and one part for each column. A part has the range of
 * its dashes, and `inside`: the dashes with the spaces around them.
 */
export function delimiterRow(text, table) {
  const from = lineStart(text, lineEnd(text, endOf(table.children[0])) + 2);
  const to = lineEnd(text, from);
  const cells = [];
  for (const match of text.slice(from, to).matchAll(/([ \t]*)(:?-+:?)[ \t]*/g)) {
    const [padded, space, line] = match;
    const inside = { from: from + match.index, to: from + match.index + padded.length };
    cells.push({ from: inside.from + space.length, to: inside.from + space.length + line.length, inside, isDashes: true });
  }
  return { from, to, cells };
}

export function dashes(alignment) {
  return { left: ':--', right: '--:', center: ':-:' }[alignment] ?? '---';
}

/**
 * The parts of a cell. `from` is its first pipe. `to` is the next pipe, also
 * for the last cell of a row, whose node includes the pipe that closes the
 * row. `inside` is the text between them.
 */
export function cellRange(text, cell) {
  const from = startOf(cell);
  const raw = text.slice(from, endOf(cell));
  const opens = raw.startsWith('|');
  const closing = /(?<!\\)(?:\\\\)*(\|[ \t]*)$/.exec(raw.slice(1));
  const to = endOf(cell) - (closing ? closing[1].length : 0);
  return { from, to, inside: { from: from + (opens ? 1 : 0), to } };
}

/** The range of the content of a cell. In an empty cell it is one place. */
export function cellContent(text, cell) {
  if (cell.children.length) {
    return { from: startOf(cell.children[0]), to: endOf(cell.children.at(-1)) };
  }
  const { from } = cellRange(text, cell).inside;
  return { from, to: from };
}
