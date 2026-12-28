// What a paste puts in the text.

import { parserCtx } from '@milkdown/kit/core';
import { closeHistory } from '@milkdown/kit/prose/history';
import { DOMParser, DOMSerializer, Fragment, Slice } from '@milkdown/kit/prose/model';
import { Selection } from '@milkdown/kit/prose/state';

import { insert } from './blocks.js';
import { cleanHtml, isOnlyLines } from './clean-html.js';

const OWN = 'data-kairos-copy';
const LOOKS_LIKE_MARKDOWN = /^ {0,3}(#{1,6} \S|[-*+] \S|\d+[.)] \S|> |```|~~~|\|.*\|)|\*\*\S|\]\(\S+\)/m;

/** The copy of this editor keeps all that it has. */
export function copySerializer(schema) {
  const serializer = DOMSerializer.fromSchema(schema);
  return {
    serializeFragment(...args) {
      const copied = serializer.serializeFragment(...args);
      copied.firstElementChild?.setAttribute(OWN, '');
      return copied;
    },
    serializeNode: (...args) => serializer.serializeNode(...args),
  };
}

const isOwn = (html) => html.includes(`${OWN}=`);

// A copy of the editor knows where it starts and ends (see `withClosedEnds`).
let isOwnPaste = false;

export function transformPastedHTML(html) {
  isOwnPaste = isOwn(html);
  return isOwnPaste ? html : cleanHtml(html);
}

// ProseMirror joins the first and the last block to the text at the cursor,
// and a heading or a list then becomes a part of a paragraph. With more than
// one block, only a paragraph joins.
function withClosedEnds({ content, openStart, openEnd: end }) {
  const { childCount, firstChild, lastChild } = content;
  const isOne = childCount === 1 && (firstChild.isTextblock || firstChild.childCount === 1);
  if (!childCount || firstChild.isInline || isOne) return new Slice(content, openStart, end);
  return new Slice(content, Math.min(openStart, openEnd(firstChild)), Math.min(end, openEnd(lastChild)));
}

/**
 * What the schema adds to a paste on its own: the title of an image, from its
 * `alt`, and the alignment "left" of a cell.
 */
export function transformPasted(slice) {
  const change = (fragment) => {
    const nodes = [];
    fragment.forEach((node) => {
      if (node.isText) return nodes.push(node);
      const { attrs, type, marks } = node;
      const isTitled = type.name === 'image' && attrs.title && attrs.title === attrs.alt;
      const isLeft = attrs.alignment === 'left';
      const next = { ...attrs, ...(isTitled && { title: '' }), ...(isLeft && { alignment: null }) };
      return nodes.push(type.create(next, change(node.content), marks));
    });
    return Fragment.from(nodes);
  };
  const changed = new Slice(change(slice.content), slice.openStart, slice.openEnd);
  const isOwnCopy = isOwnPaste;
  isOwnPaste = false;
  return isOwnCopy ? changed : withClosedEnds(changed);
}

/** Paste, when the way of the editor is not good enough. Gives whether it did. */
export function handlePaste(ctx, view, event, isPlain) {
  const data = event.clipboardData;
  const { schema, selection: { $from } } = view.state;
  if (!data || $from.parent.type.spec.code) return false;
  const [text, html, vscode] = ['text/plain', 'text/html', 'vscode-editor-data'].map((type) => data.getData(type));
  if (!text && !html) return false;
  const dispatch = (tr) => {
    view.dispatch(closeHistory(tr).scrollIntoView().setMeta('paste', true).setMeta('uiEvent', 'paste'));
    return true;
  };
  const put = (slice) => dispatch(view.state.tr.replaceSelection(slice));

  if (isInCell($from)) {
    const content = isPlain || !html || vscode ? null : contentOfHtml(schema, html);
    if (isPlain || vscode) return put(oneLine(schema, text));
    const blocks = content ?? ctx.get(parserCtx)(text).content;
    if (blocks.childCount === 1 && blocks.firstChild.type.name === 'table') return dispatch(putTable(view.state, blocks.firstChild));
    return put(lineOf(schema, blocks));
  }
  if (isPlain) return text ? put(plainSlice(schema, text)) : false;

  const language = languageOf(vscode);
  if (text && language) {
    const code = schema.nodes.code_block.create({ language }, schema.text(text.replace(/\r\n?/g, '\n')));
    const tr = view.state.tr.deleteSelection();
    return insert(() => [code], 'end')(tr, view.state) && dispatch(tr);
  }
  // Words of one line can start or end with a space, which Markdown drops.
  if (!html && !/[\n\r*_`~[\]<>\\|&]/.test(text) && !LOOKS_LIKE_MARKDOWN.test(text)) return put(oneLine(schema, text));
  // A terminal gives lines of text with HTML around them.
  if (text && (!html || (!isOwn(html) && !vscode && LOOKS_LIKE_MARKDOWN.test(text) && isOnlyLines(html)))) {
    const { content } = ctx.get(parserCtx)(text);
    return put(new Slice(content, openEnd(content.firstChild), openEnd(content.lastChild)));
  }
  return false;
}

/** The language that VS Code gives with a copy of code, but not of prose. */
function languageOf(vscode) {
  try {
    const { mode } = JSON.parse(vscode);
    return ['markdown', 'plaintext'].includes(mode) ? null : mode;
  } catch {
    return null;
  }
}

function contentOfHtml(schema, html) {
  const { body } = new globalThis.DOMParser().parseFromString(transformPastedHTML(html), 'text/html');
  const { content } = DOMParser.fromSchema(schema).parse(body);
  const kept = [];
  content.forEach((node) => (node.content.size || node.isLeaf) && kept.push(node));
  return transformPasted(new Slice(Fragment.from(kept), 0, 0)).content;
}

const openEnd = (node) => (node?.type.name === 'paragraph' ? 1 : 0);
const isInCell = ($pos) => /^table_(cell|header)$/.test($pos.node(-1)?.type.name ?? '');

/**
 * Cells that go into the cells from the cursor on, with new rows below. A
 * table that is too wide goes after the table of the cursor: no cell is lost.
 */
function putTable(state, pasted) {
  const { tr, schema, selection: { $from } } = state;
  const [table, atRow, atColumn] = [$from.node(-3), $from.index(-3), $from.index(-2)];
  const width = table.firstChild.childCount;
  if (atColumn + pasted.firstChild.childCount > width) return tr.insert($from.after(-3), pasted);
  const rows = [];
  table.forEach((row) => rows.push(row));
  while (rows.length < atRow + pasted.childCount) {
    const cells = Array.from({ length: width }, (_, at) => schema.nodes.table_cell.createAndFill(table.firstChild.child(at).attrs));
    rows.push(schema.nodes.table_row.create(null, cells));
  }
  pasted.forEach((row, _, y) => {
    const old = rows[atRow + y];
    const cells = Array.from({ length: Math.max(old.childCount, width) }, (_unused, x) => {
      const cell = old.maybeChild(x) ?? schema.nodes.table_cell.createAndFill();
      const next = row.maybeChild(x - atColumn);
      return next ? cell.copy(next.content) : cell;
    });
    rows[atRow + y] = old.copy(Fragment.from(cells));
  });
  const from = $from.before(-3);
  tr.replaceWith(from, $from.after(-3), table.copy(Fragment.from(rows)));
  return tr.setSelection(Selection.near(tr.doc.resolve(from + 1)));
}

const oneLine = (schema, text) => new Slice(Fragment.from(schema.text(text.replace(/\s*[\r\n]\s*/g, ' '))), 0, 0);

/** The text as it is: a character of Markdown in it stays a character. */
function plainSlice(schema, text) {
  const { paragraph, hardbreak } = schema.nodes;
  const blocks = text.replace(/\r\n?/g, '\n').split(/\n[ \t]*\n\s*/).filter((block) => block.trim()).map((block) => {
    const parts = block.replace(/^\n+|\n+$/g, '').split('\n');
    return paragraph.create(null, parts.flatMap((part, at) => [
      ...(at ? [hardbreak.create({ isInline: true })] : []),
      ...(part ? [schema.text(part)] : []),
    ]));
  });
  return blocks.length ? new Slice(Fragment.from(blocks), 1, 1) : oneLine(schema, text);
}

/** One line for a cell of a table: the texts of the blocks, with their marks. */
function lineOf(schema, blocks) {
  const nodes = [];
  blocks.descendants((node) => {
    if (!node.isTextblock) return true;
    if (nodes.length) nodes.push(schema.text(' '));
    node.forEach((child) => nodes.push(child.type.name === 'hardbreak' ? schema.text(' ') : child));
    return false;
  });
  return new Slice(Fragment.from(nodes), 0, 0);
}
