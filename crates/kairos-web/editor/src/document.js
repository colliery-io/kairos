// The document of the editor, and how it goes to and from Markdown.

import { documentSerializerCtx, editorViewCtx, markdownSourceKey, parserCtx, serializerCtx } from '@milkdown/kit/core';

import { withoutPlaceholders } from './restore/placeholders.js';

export const docOf = (ctx) => ctx.get(editorViewCtx).state.doc;

/** Write the document as Markdown, in the style of the editor. */
export const writeMarkdown = (stored) => (ctx) => {
  const { state } = ctx.get(editorViewCtx);
  const written = ctx.get(documentSerializerCtx)(state.doc, markdownSourceKey.getState(state));
  return withoutPlaceholders(written, stored);
};

/** What the editor writes for a text that nobody edited. */
export const writeUnedited = (stored) => (ctx) =>
  withoutPlaceholders(ctx.get(serializerCtx)(ctx.get(parserCtx)(stored)), stored);

/** Whether the editor shows this Markdown as the document that it has. */
export const readsAs = (markdown) => (ctx) =>
  describe(docOf(ctx)) === describe(ctx.get(parserCtx)(markdown));

const describe = (doc) => JSON.stringify(describeNode(doc.toJSON()));

// These say how a node was written, or repeat what other nodes say.
const NOT_CONTENT = new Set(['id', 'label', 'listType', 'spread', 'marker', 'delimiter']);

function describeNode({ type, attrs, content = [] }) {
  const kept = Object.entries(attrs ?? {}).filter(([name, value]) =>
    !NOT_CONTENT.has(name) && !(name === 'alignment' && (value ?? 'left') === 'left'));
  if (type === 'table' && content.length === 2 && isEmptyRow(content[1])) content = content.slice(0, 1);
  if (type.startsWith('table_') && type.endsWith('row')) content = withoutEmptyEnd(content);
  const children = content.some((child) => child.type === 'text')
    ? describeInline(content)
    : content.filter((child) => !isEmptyParagraph(child)).map(describeNode);
  return [type, kept, children];
}

// Markdown cannot say an empty paragraph.
const isEmptyParagraph = (node) => node.type === 'paragraph' && !node.content?.length;

// The editor adds an empty row to a table that has only a header, and empty
// cells to a short row.
const isEmptyCell = (cell) => (cell.content ?? []).every(isEmptyParagraph);
const isEmptyRow = (row) => (row.content ?? []).every(isEmptyCell);
const withoutEmptyEnd = (cells) => cells.slice(0, cells.findLastIndex((cell) => !isEmptyCell(cell)) + 1);

// A typed address is text, and the parser makes a link of it. Kairos shows the
// two in the same way.
const isBareAddress = ({ type, attrs }, text) =>
  type === 'link' && !attrs.title && ['', 'mailto:', 'http://'].some((start) => attrs.href === start + text);

// Markdown cannot say a bold space at the end of a bold word, and nobody can
// see it. So a space has no marks, and equal neighbours are one text.
function describeInline(content) {
  const runs = [];
  const add = (marks, text) => {
    if (!text) return;
    if (runs.at(-1)?.[0] === marks) runs.at(-1)[1] += text;
    else runs.push([marks, text]);
  };
  for (const node of content) {
    if (node.type !== 'text') {
      runs.push([node.type, JSON.stringify(describeNode(node))]);
      continue;
    }
    const marks = (node.marks ?? []).filter((mark) => !isBareAddress(mark, node.text)).map(({ type, attrs = {} }) => [type, attrs.href, attrs.title]);
    if (marks.some(([type]) => type === 'inlineCode')) {
      add(JSON.stringify(marks), node.text);
      continue;
    }
    const [, before, text, after] = /^(\s*)(.*?)(\s*)$/s.exec(node.text);
    add('[]', before);
    add(JSON.stringify(marks.sort()), text);
    add('[]', after);
  }
  return withoutOuterSpaces(runs);
}

// Markdown cannot say a space at the start or the end of a line of text. A
// person who types leaves one there often.
function withoutOuterSpaces(runs) {
  const isSpace = (run) => run?.[0] === '[]' && !run[1].trim();
  let [from, to] = [0, runs.length];
  while (from < to && isSpace(runs[from])) from++;
  while (to > from && isSpace(runs[to - 1])) to--;
  return runs.slice(from, to).map(([marks, text], at, { length }) => {
    if (marks !== '[]') return [marks, text];
    const start = at === 0 ? text.trimStart() : text;
    return [marks, at === length - 1 ? start.trimEnd() : start];
  });
}
