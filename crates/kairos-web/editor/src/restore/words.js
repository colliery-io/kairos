// Changes words inside one block, and leaves the text around them.

import { changedSpans, codeAtoms, contentRange, inlineAtoms } from './atoms.js';
import { changePrefix, continuationPrefix } from './lines.js';
import { Patches } from './patches.js';
import { contentMeaning, endOf, meaning, parse, startOf } from './tree.js';

// Each changed place has a few ways to write it. More places than this at one
// time are tried only with the same way for each of them.
const MOST_ATTEMPTS = 300;

/**
 * Add the patches for the changed words of a paragraph, a heading or a cell.
 * Returns whether that is possible.
 */
export function changeWords(job, was, now) {
  const [before, after] = [inlineAtoms(job.stored, was), inlineAtoms(job.edited, now)];
  if (!before || !after) return false;
  const texts = {
    stored: { atoms: before, ...contentRange(job.stored, was) },
    edited: { atoms: after, ...contentRange(job.edited, now) },
    // A line in a block starts as the block does, not as the changed word.
    oldPrefix: continuationPrefix(job.edited, startOf(now)),
    newPrefix: continuationPrefix(job.stored, startOf(was)),
  };
  const places = changedSpans(before, after).map((span) => waysToWrite(job, texts, span));
  const between = places.length === 1 ? newNodes(job, was, now, texts) : null;
  if (between) {
    // The way that takes less of the stored text goes first.
    const wide = places[0].at(-1);
    const isSmaller = between.to - between.from < wide.to - wide.from;
    places[0].splice(isSmaller ? -1 : places[0].length, 0, between);
  }
  const wanted = contentMeaning(now);
  const read = readerFor(job, was, texts);
  for (const patches of attempts(places)) {
    const content = patched(job.stored, texts.stored, patches);
    if (content === null || read(content) !== wanted) continue;
    for (const { from, to, text: next } of patches) job.patches.replace(from, to, next);
    return true;
  }
  return false;
}

function patched(source, { from, to }, list) {
  const patches = new Patches();
  for (const patch of list) patches.replace(patch.from - from, patch.to - from, patch.text);
  return patches.applyTo(source.slice(from, to));
}

/** The ways to write one changed place, the best one first. */
function waysToWrite(job, { stored, edited, oldPrefix, newPrefix }, { a: [a1, a2], b: [b1, b2] }) {
  const left = stored.atoms[a1 - 1]?.to ?? stored.from;
  const right = stored.atoms[a2]?.from ?? stored.to;
  const old = stored.atoms.slice(a1, a2);
  const next = edited.atoms.slice(b1, b2);
  const move = (text) => changePrefix(text, oldPrefix, newPrefix, job.lineEnding);

  // As the person typed it, or as the editor wrote it, with its escapes.
  const texts = [];
  if (next.every(({ char }) => char !== null)) {
    texts.push(next.map(({ char }) => char).join('').replace(/\n/g, job.lineEnding + newPrefix));
  }
  if (next.length) texts.push(move(job.edited.slice(next[0].from, next.at(-1).to)));
  // New text goes before or after the marks at its place.
  const ranges = old.length ? [[old[0].from, old.at(-1).to]] : [[left, left], [right, right]];
  const ways = texts.flatMap((text) => ranges.map(([from, to]) => ({ from, to, text })));

  // With the marks around it, for text that got bold or a link.
  const wide = [edited.atoms[b1 - 1]?.to ?? edited.from, edited.atoms[b2]?.from ?? edited.to];
  ways.push({ from: left, to: right, text: move(job.edited.slice(...wide)) });
  return ways;
}

/**
 * New nodes between two old ones, such as a bold word after a link. The old
 * nodes keep their text: a reference link stays one.
 */
function newNodes(job, was, now, { oldPrefix, newPrefix }) {
  const [old, next] = [was.children.map(meaning), now.children.map(meaning)];
  let head = 0;
  while (head < old.length && head < next.length && old[head] === next[head]) head++;
  let tail = 0;
  while (tail < Math.min(old.length, next.length) - head && old.at(-1 - tail) === next.at(-1 - tail)) tail++;
  const [left, right] = [was.children.slice(head, old.length - tail), now.children.slice(head, next.length - tail)];
  if (left.length > 1 || !right.length || (left[0] && left[0].type !== 'text')) return null;
  let from = left[0] ? startOf(left[0]) : head ? endOf(was.children[head - 1]) : startOf(was.children[0]);
  let to = left[0] ? endOf(left[0]) : from;
  let [start, end] = [startOf(right[0]), endOf(right.at(-1))];
  // The words of a text that the new nodes took apart stay too.
  while (from < to && start < end && job.stored[from] === job.edited[start]) [from, start] = [from + 1, start + 1];
  while (from < to && start < end && job.stored[to - 1] === job.edited[end - 1]) [to, end] = [to - 1, end - 1];
  return { from, to, text: changePrefix(job.edited.slice(start, end), oldPrefix, newPrefix, job.lineEnding) };
}

function* attempts(places) {
  const most = Math.max(...places.map((ways) => ways.length));
  for (let way = 0; way < most; way++) yield places.map((ways) => ways[Math.min(way, ways.length - 1)]);
  const count = places.reduce((all, ways) => all * ways.length, 1);
  if (places.length < 2 || count > MOST_ATTEMPTS) return;
  for (let number = 0; number < count; number++) {
    let rest = number;
    yield places.map((ways) => {
      const way = ways[rest % ways.length];
      rest = Math.floor(rest / ways.length);
      return way;
    });
  }
}

/**
 * A function that tells what the block means with another content. It reads
 * the block alone, which is fast. Some blocks mean something else alone, such
 * as a paragraph that is a table without the list around it. For these it
 * reads the whole document.
 */
function readerFor(job, block, { stored: { from, to }, newPrefix }) {
  const readAlone = (content) => {
    const tree = parse(`${frame(changePrefix(content, newPrefix, '', '\n'), block)}\n\n${job.definitions}`);
    const [first] = tree.children;
    if (tree.children.length !== 1) return null;
    if (block.type !== 'tableCell') return first.type === block.type ? contentMeaning(first) : null;
    const cells = first.children?.[1]?.children;
    return cells?.length === 1 ? contentMeaning(cells[0]) : null;
  };
  if (readAlone(job.stored.slice(from, to)) === contentMeaning(block)) return readAlone;

  const path = pathTo(job.storedTree, block);
  return (content) => {
    let found = parse(job.stored.slice(0, from) + content + job.stored.slice(to));
    for (const index of path) found = found?.children?.[index];
    return found?.type === block.type ? contentMeaning(found) : null;
  };
}

function pathTo(node, wanted) {
  for (const [index, child] of (node.children ?? []).entries()) {
    if (child === wanted) return [index];
    const path = pathTo(child, wanted);
    if (path) return [index, ...path];
  }
  return null;
}

function frame(content, { type }) {
  if (type === 'tableCell') return `| a |\n| - |\n| ${content} |`;
  if (type === 'heading') return content.includes('\n') ? `${content}\n===` : `# ${content}`;
  return content;
}

/** Add the patches for the changed lines of a block of code. */
export function changeCodeLines(job, was, now) {
  const [before, after] = [codeAtoms(job.stored, was), codeAtoms(job.edited, now)];
  if (!before || !after) return false;
  const lines = now.value.split(/\r\n|\n/);
  // What the lines of this block start with, also in an indented block.
  const start = job.stored.lastIndexOf('\n', before[0].from - 1) + 1;
  const isFirstLine = startOf(was) >= start;
  const newLine = job.lineEnding + (isFirstLine
    ? continuationPrefix(job.stored, before[0].from)
    : continuationPrefix(job.stored, startOf(was)));
  for (const { a: [a1, a2], b: [b1, b2] } of changedSpans(before, after)) {
    const text = lines.slice(b1, b2).join(newLine);
    if (a1 < a2 && b1 < b2) job.patches.replace(before[a1].from, before[a2 - 1].to, text);
    else if (a1 === a2 && a1 > 0) job.patches.insert(before[a1 - 1].to, newLine + text);
    else if (a1 === a2) job.patches.insert(before[0].from, text + newLine);
    else if (a1 > 0) job.patches.remove(before[a1 - 1].to, before[a2 - 1].to);
    else job.patches.remove(before[a1].from, before[a2]?.from ?? before[a2 - 1].to);
  }
  return true;
}
