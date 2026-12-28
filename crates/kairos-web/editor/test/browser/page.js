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
  const { handle, editor } = await createEditor(element, { markdown, services: SERVICES });
  const view = editor.ctx.get(editorViewCtx);
  await settled();
  const opened = handle.get();
  // Commands of the editor can throw in a table whose rows are not equal.
  let done;
  try {
    done = (await EDITS[name](view, findMark(view))) !== false;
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
  // Nobody sees a space at the end of a line, and Markdown cannot say it.
  const wordsOf = (doc) => doc.textBetween(0, doc.content.size, '\n', ' ').replace(/\s+/g, ' ').trim();
  const same = readsAs(text)(editor.ctx) && wordsOf(written) === wordsOf(editor.ctx.get(editorViewCtx).state.doc);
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

// ---- What the menus, an upload and a paste put in (KAIROS-T-0905) ------------

const SECTION = '## New_part\n*Why  so?* a_b\n\n+ one\n+ two';
const IMAGE = '![p_q.png](/images/6f1c2f4e-58a0-4c6e-9d1f-0a8a3c1d2e3f)';
const SERVICES = {
  template: { id: '1' },
  people: () => [{ user_name: 'robin_x', display_name: 'Robin' }],
  request: async (path) => (path === '/api/templates/1' ? { content: `${SECTION}\n\n## Other\n` } : { results: {} }),
  upload: async () => IMAGE,
};

/** Put the cursor after the word, with a space before it. */
function cursorAfterSpace(view, mark) {
  const $end = view.state.doc.resolve(mark + 4);
  const next = $end.nodeAfter;
  if (next && !/^ /.test(next.text ?? '')) return false;
  putCursor(view, next ? mark + 5 : mark + 4);
  if (!next) typeText(view, ' ');
  return true;
}

/** Type a trigger and the words, wait for the option, and press Enter. */
async function choose(view, mark, words, label) {
  if (!cursorAfterSpace(view, mark)) return false;
  const { from } = view.state.selection;
  if (!view.someProp('handleTextInput', (handle) => handle(view, from, from, words[0]))) return false;
  typeText(view, words.slice(1));
  await settled();
  const option = [...document.querySelectorAll('.kairos-suggest:not([hidden]) [role=option]')]
    .find((one) => one.querySelector('.kairos-suggest__label').textContent === label);
  if (!option) return false;
  option.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true }));
  return true;
}

function paste(view, data, files = []) {
  const clipboardData = new DataTransfer();
  for (const [type, text] of Object.entries(data)) clipboardData.setData(type, text);
  for (const file of files) clipboardData.items.add(file);
  view.dom.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
}

const isAtEnd = (view) => view.state.selection.$from.parentOffset === view.state.selection.$from.parent.content.size;

const EDITS = {
  menuHeading: (view, mark) => choose(view, mark, '/heading 3', 'Heading 3'),
  menuTable: (view, mark) => choose(view, mark, '/table', 'Table'),
  menuCode: (view, mark) => choose(view, mark, '/diagram', 'Diagram'),
  menuDivider: (view, mark) => choose(view, mark, '/divider', 'Divider'),
  menuSection: (view, mark) => choose(view, mark, '/new', 'New_part'),
  mention: (view, mark) => choose(view, mark, '@rob', 'Robin'),
  async image(view, mark) {
    putCursor(view, mark + 4);
    paste(view, {}, [new File(['x'], 'p_q.png', { type: 'image/png' })]);
    await settled();
    return true;
  },
  pasteWords(view, mark) {
    putCursor(view, mark + 4);
    // Plain words in a bold text take the bold text apart: more than one place.
    if (view.state.selection.$from.marks().length) return false;
    paste(view, { 'text/html': '<span> </span><b style="color:red">bold</b> a_b', 'text/plain': 'x' });
    return true;
  },
  pasteBlocks(view, mark) {
    putCursor(view, mark + 4);
    if (!isAtEnd(view)) return false;
    paste(view, { 'text/html': '<h2>Pasted</h2><ul><li>one</li></ul><p>end</p>', 'text/plain': 'x' });
    return true;
  },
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
