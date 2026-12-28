// What the browser tests call in the page: an editor and edits by command.

import { documentSerializerCtx, editorViewCtx } from '@milkdown/kit/core';
import { toggleMark } from '@milkdown/kit/prose/commands';
import { undo } from '@milkdown/kit/prose/history';
import { splitListItem } from '@milkdown/kit/prose/schema-list';
import { TextSelection } from '@milkdown/kit/prose/state';
import { addColumnAfter, addRowAfter, deleteColumn, deleteRow } from '@milkdown/kit/prose/tables';

import { readsAs, writeMarkdown } from '../../src/document.js';
import { createEditor } from '../../src/editor.js';

/** Open the text, do one edit at the word `MARK`, and read the result. */
export async function edit(name, markdown) {
  const element = document.body.appendChild(document.createElement('div'));
  const { handle, editor } = await createEditor(element, { markdown });
  const view = editor.ctx.get(editorViewCtx);
  await settled();
  const opened = handle.get();
  // Commands of the editor can throw in a table whose rows are not equal.
  let done;
  try {
    done = EDITS[name](view, findMark(view)) !== false;
  } catch (error) {
    done = `error: ${error.message}`;
  }
  await settled();
  const result = handle.get();
  const written = editor.action(writeMarkdown(markdown));
  const shown = await reopened(result.text, editor);
  await handle.destroy();
  element.remove();
  return { opened, done, result, written, shown };
}

/** Type in an editor that cannot write its text: what `get` and `onChange` say. */
export async function typeWithFault(markdown) {
  const element = document.body.appendChild(document.createElement('div'));
  const changes = [];
  const { handle, editor } = await createEditor(element, { markdown, onChange: (result) => changes.push(result) });
  editor.ctx.set(documentSerializerCtx, () => { throw new Error('a fault'); });
  typeText(editor.ctx.get(editorViewCtx), 'new ');
  await new Promise((resolve) => setTimeout(resolve, 500));
  let thrown = null;
  try {
    handle.get();
  } catch (error) {
    thrown = error.message;
  }
  await handle.destroy();
  element.remove();
  return { changes, thrown };
}

// Whether a new editor shows the result as this editor shows its document.
async function reopened(text, editor) {
  const element = document.body.appendChild(document.createElement('div'));
  const other = await createEditor(element, { markdown: text });
  await settled();
  const written = other.editor.action((ctx) => ctx.get(editorViewCtx).state.doc);
  const same = readsAs(text)(editor.ctx) && written.textContent === editor.ctx.get(editorViewCtx).state.doc.textContent;
  await other.handle.destroy();
  element.remove();
  return same;
}

// Some plugins of the editor change the document after a step.
const settled = () => new Promise((resolve) => setTimeout(resolve, 0));

function findMark(view) {
  let found = null;
  view.state.doc.descendants((node, pos) => {
    const at = node.isText ? node.text.indexOf('MARK') : -1;
    if (at >= 0) found ??= pos + at;
  });
  return found;
}

function putCursor(view, pos) {
  view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, pos)));
}

const typeText = (view, text) => view.dispatch(view.state.tr.insertText(text));
const run = (view, command) => command(view.state, view.dispatch);

function parentOf(view, pos, typeName) {
  const $pos = view.state.doc.resolve(pos);
  for (let depth = $pos.depth; depth > 0; depth--) {
    if ($pos.node(depth).type.name === typeName) return { node: $pos.node(depth), pos: $pos.before(depth), depth, $pos };
  }
  return null;
}

function removeParent(view, mark, typeName) {
  const found = parentOf(view, mark, typeName);
  if (!found || found.$pos.node(found.depth - 1).childCount < 2) return false;
  view.dispatch(view.state.tr.delete(found.pos, found.pos + found.node.nodeSize));
  return true;
}

function inTable(view, mark, command) {
  if (!parentOf(view, mark, 'table')) return false;
  putCursor(view, mark);
  return run(view, command);
}

const EDITS = {
  type(view, mark) {
    putCursor(view, mark + 4);
    typeText(view, ' new');
  },
  bold(view, mark) {
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, mark, mark + 4)));
    return run(view, toggleMark(view.state.schema.marks.strong));
  },
  newItem(view, mark) {
    if (!parentOf(view, mark, 'list_item')) return false;
    putCursor(view, view.state.doc.resolve(mark).end());
    const split = run(view, splitListItem(view.state.schema.nodes.list_item));
    if (split) typeText(view, 'new');
    return split;
  },
  removeItem: (view, mark) => removeParent(view, mark, 'list_item'),
  removeBlock(view, mark) {
    const $mark = view.state.doc.resolve(mark);
    if (view.state.doc.childCount < 3) return false;
    view.dispatch(view.state.tr.delete($mark.before(1), $mark.after(1)));
    return true;
  },
  toggleTask(view, mark) {
    const item = parentOf(view, mark, 'list_item');
    if (item?.node.attrs.checked == null) return false;
    view.dispatch(view.state.tr.setNodeAttribute(item.pos, 'checked', !item.node.attrs.checked));
    return true;
  },
  addRow: (view, mark) => inTable(view, mark, addRowAfter),
  removeRow: (view, mark) => !parentOf(view, mark, 'table_header_row') && inTable(view, mark, deleteRow),
  addColumn: (view, mark) => inTable(view, mark, addColumnAfter),
  removeColumn: (view, mark) => inTable(view, mark, deleteColumn),
  undo(view, mark) {
    putCursor(view, mark + 4);
    typeText(view, ' new');
    return run(view, undo);
  },
};

export const editNames = Object.keys(EDITS);
