// The characters of a block, each with its marks and its place in the text.
//
// `\*`, `&amp;` and `*` can each stand for one visible character. With the
// place of every character, an edit can change some of them and leave the way
// that the others are written.

import { matchKeys } from './align.js';
import { readCharacter, readCodeCharacter } from './characters.js';
import { cellContent } from './table.js';
import { codeValue, endOf, meaning, startOf } from './tree.js';

const MARKS = new Set(['emphasis', 'strong', 'delete', 'link']);

/**
 * The atoms of a paragraph, a heading or a table cell. An atom is
 * `{ key, char, marks, from, to }`. `char` is `null` for an image or another
 * node that has no characters. Returns `null` when a place is not known.
 */
export function inlineAtoms(text, block) {
  const atoms = [];
  const visit = (node, marks) => {
    if (MARKS.has(node.type)) {
      const mark = node.type === 'link' ? `link ${node.url} ${node.title ?? ''}` : node.type;
      // Bold in bold is bold.
      const inside = marks.includes(mark) ? marks : [...marks, mark].sort();
      return node.children.every((child) => visit(child, inside));
    }
    const found = charactersOf(text, node);
    if (!found) return false;
    for (const { char, from, to } of found) {
      const key = `${marks.join()} ${node.type === 'inlineCode' ? 'code ' : ''}${char ?? meaning(node)}`;
      atoms.push({ key, char: node.type === 'text' ? char : null, marks: marks.join(), from, to });
    }
    return true;
  };
  return block.children.every((child) => visit(child, [])) ? atoms : null;
}

function charactersOf(text, node) {
  if (node.type === 'text') return charactersOfText(text, node);
  if (node.type === 'inlineCode') return charactersOfCode(text, node);
  return [{ char: null, from: startOf(node), to: endOf(node) }];
}

function charactersOfText(text, node) {
  const value = node.value.replace(/[ \t]*(?:\r\n|\n|\r)[ \t]*/g, '\n');
  let from = startOf(node);
  // Under a checkbox with no text, the first text starts with its indent.
  if (/^\S/.test(value)) from += /^[ \t]*/.exec(text.slice(from, endOf(node)))[0].length;
  const characters = readAll(text, from, endOf(node), readCharacter);
  return textOf(characters) === value ? characters : null;
}

function charactersOfCode(text, node) {
  const raw = text.slice(startOf(node), endOf(node));
  const fence = /^`+/.exec(raw)[0].length;
  const value = codeValue(node);
  const inside = readAll(text, startOf(node) + fence, endOf(node) - fence, readCodeCharacter);
  if (textOf(inside) === value) return inside;
  // One space at each end can keep a backtick away from the fence.
  const unpadded = inside.slice(1, -1);
  return textOf(unpadded) === value ? unpadded : null;
}

const textOf = (characters) => characters.map(({ char }) => char).join('');

function readAll(text, from, to, read) {
  const characters = [];
  for (let at = from; at < to; at = characters.at(-1).to) {
    const { char, length } = read(text.slice(at, to));
    characters.push({ char, from: at, to: at + length });
  }
  return characters;
}

/** The lines of a block of code as atoms, without its fences. */
export function codeAtoms(text, node) {
  const raw = text.slice(startOf(node), endOf(node));
  const isFenced = /^(?:`{3}|~{3})/.test(raw);
  const values = node.value.split(/\r\n|\n/);
  const atoms = [];
  let at = startOf(node);
  for (const [index, line] of raw.split('\n').entries()) {
    const end = at + line.replace(/\r$/, '').length;
    const value = values[index - (isFenced ? 1 : 0)];
    if (value !== undefined && index >= (isFenced ? 1 : 0)) {
      if (!text.slice(at, end).endsWith(value)) return null;
      atoms.push({ key: `line ${value}`, char: null, marks: '', from: end - value.length, to: end });
    }
    at += line.length + 1;
  }
  return atoms.length === values.length && (!isFenced || atoms.at(-1).to < endOf(node)) ? atoms : null;
}

/** The range of the content of a block that has inline nodes. */
export function contentRange(text, block) {
  if (block.type === 'tableCell') return cellContent(text, block);
  return { from: startOf(block.children[0]), to: endOf(block.children.at(-1)) };
}

/**
 * The parts that are different, as ranges of indexes: `{ a: [from, to],
 * b: [from, to] }`. Whole words match first: else an edit of a word would
 * match its letters with letters of other words.
 */
export function changedSpans(a, b) {
  const [wordsA, wordsB] = [wordsOf(a), wordsOf(b)];
  const same = matchKeys(wordsA.map(({ key }) => key), wordsB.map(({ key }) => key));
  const spans = [];
  let [fromA, fromB] = [0, 0];
  for (const [i, j] of [...same, [wordsA.length, wordsB.length]]) {
    const [toA, toB] = [wordsA[i]?.from ?? a.length, wordsB[j]?.from ?? b.length];
    if (toA > fromA || toB > fromB) spans.push(withoutEqualEnds(a, b, [fromA, toA], [fromB, toB]));
    [fromA, fromB] = [wordsA[i]?.to, wordsB[j]?.to];
  }
  return spans;
}

function wordsOf(atoms) {
  const words = [];
  atoms.forEach((atom, at) => {
    const last = words.at(-1);
    const joins = isInWord(atom) && last && isInWord(atoms[at - 1]) && atoms[at - 1].marks === atom.marks;
    if (joins) {
      last.key += atom.key;
      last.to = at + 1;
    } else {
      words.push({ key: atom.key, from: at, to: at + 1 });
    }
  });
  return words;
}

const isInWord = (atom) => atom.char !== null && /\S/.test(atom.char);

function withoutEqualEnds(a, b, [fromA, toA], [fromB, toB]) {
  while (fromA < toA && fromB < toB && a[fromA].key === b[fromB].key) [fromA, fromB] = [fromA + 1, fromB + 1];
  while (fromA < toA && fromB < toB && a[toA - 1].key === b[toB - 1].key) [toA, toB] = [toA - 1, toB - 1];
  return moveLeft(a, b, [fromA, toA], [fromB, toB]);
}

// " new" after a word and "new " before the next word give the same text.
// Take the first: a person types at the end of a word more often, and that is
// before the `**` that can come after the word.
function moveLeft(a, b, [fromA, toA], [fromB, toB]) {
  const [list, from, to] = fromA === toA ? [b, fromB, toB] : [a, fromA, toA];
  if (fromA !== toA && fromB !== toB) return { a: [fromA, toA], b: [fromB, toB] };
  let by = 0;
  while (by < Math.min(fromA, fromB) && list[from - 1 - by].key === list[to - 1 - by].key) by++;
  return { a: [fromA - by, toA - by], b: [fromB - by, toB - by] };
}
