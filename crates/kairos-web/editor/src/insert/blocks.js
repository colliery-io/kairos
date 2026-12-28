// What the "/" menu inserts.

import { closeHistory } from '@milkdown/kit/prose/history';
import { findWrapping } from '@milkdown/kit/prose/transform';
import { wrapRangeInList } from '@milkdown/kit/prose/schema-list';
import { Selection, TextSelection } from '@milkdown/kit/prose/state';

const DIAGRAM = 'graph TD\n  A[Start] --> B[End]';

const BLOCKS = [
  ...[1, 2, 3, 4].map((level) => ({
    label: `Heading ${level}`, words: `h${level} title`, change: heading(level),
  })),
  { label: 'Bulleted list', words: 'unordered items', change: list('bullet_list') },
  { label: 'Numbered list', words: 'ordered items', change: list('ordered_list') },
  { label: 'Task list', words: 'todo checkbox', change: taskList },
  { label: 'Table', words: 'rows columns', change: insert(table, 'start') },
  { label: 'Quote', words: 'blockquote', change: wrapInQuote },
  { label: 'Code block', words: 'fence', change: insert(({ nodes }) => [nodes.code_block.create()], 'start') },
  {
    label: 'Diagram',
    words: 'mermaid chart',
    change: insert((schema) => [schema.nodes.code_block.create({ language: 'mermaid' }, schema.text(DIAGRAM))], 'end'),
  },
  { label: 'Divider', words: 'rule line', change: insert(({ nodes }) => [nodes.hr.create()], 'after') },
];

/** The blocks that match the query and that fit at the cursor. */
export function blockOptions(state, query, range) {
  return BLOCKS.filter((block) => matches(block, query))
    .map((block) => optionOf(block.label, block.change))
    .filter(({ fits }) => fits(state, range));
}

/** An option of the menu from a change of a transaction. */
export function optionOf(label, change, hint) {
  const transaction = (state, { from, to }) => {
    // The space before "/" would stay at the end of the line, and Markdown
    // cannot say it.
    const { parent, parentOffset } = state.doc.resolve(from);
    const isAtEnd = state.doc.resolve(to).parentOffset === parent.content.size;
    const hasSpace = isAtEnd && parentOffset > 0 && /\s/.test(parent.textBetween(parentOffset - 1, parentOffset, '', '-'));
    const tr = state.tr.delete(hasSpace ? from - 1 : from, to);
    return change(tr, state) ? tr : null;
  };
  return {
    label,
    hint,
    fits: (state, range) => transaction(state, range) !== null,
    run: (view, range) => {
      const tr = transaction(view.state, range);
      // One undo takes the block away, and not the words before it.
      if (tr) view.dispatch(closeHistory(tr).scrollIntoView());
    },
  };
}

/** Whether each word of the query starts a word of the option. */
export function matches({ label, words = '' }, query) {
  const all = `${label} ${words}`.toLowerCase().split(/\s+/);
  return query.toLowerCase().split(/\s+/).filter(Boolean).every((word) => all.some((one) => one.startsWith(word)));
}

function heading(level) {
  return (tr, { schema }) => {
    const { $from } = tr.selection;
    const index = $from.index(-1);
    if (!$from.node(-1).canReplaceWith(index, index + 1, schema.nodes.heading)) return false;
    tr.setBlockType($from.pos, $from.pos, schema.nodes.heading, { level });
    return true;
  };
}

function list(name) {
  return (tr, { schema }) => wrapInList(tr, schema.nodes[name]);
}

function wrapInList(tr, type) {
  const range = tr.selection.$from.blockRange();
  return Boolean(range) && wrapRangeInList(tr, range, type);
}

// In an item of a list, the item gets a checkbox.
function taskList(tr, { schema }) {
  const isInItem = () => tr.selection.$from.node(-1).type === schema.nodes.list_item;
  if (!isInItem() && !wrapInList(tr, schema.nodes.bullet_list)) return false;
  if (!isInItem()) return false;
  tr.setNodeAttribute(tr.selection.$from.before(-1), 'checked', false);
  return true;
}

function wrapInQuote(tr, { schema }) {
  const range = tr.selection.$from.blockRange();
  const wrapping = range && findWrapping(range, schema.nodes.blockquote);
  if (!wrapping) return false;
  tr.wrap(range, wrapping);
  return true;
}

function table({ nodes }) {
  const row = (rowType, cellType) => rowType.create(null, [1, 2, 3].map(() => cellType.createAndFill({ alignment: null })));
  return [nodes.table.create(null, [
    row(nodes.table_header_row, nodes.table_header),
    row(nodes.table_row, nodes.table_cell),
    row(nodes.table_row, nodes.table_cell),
  ])];
}

/**
 * A change that puts blocks in the place of the empty paragraph at the
 * cursor, or after a paragraph with text. The cursor goes to the start or the
 * end of the new blocks, or after them.
 */
export function insert(nodesOf, cursor) {
  return (tr, { schema }) => {
    const nodes = nodesOf(schema);
    const { $from } = tr.selection;
    const [parent, index] = [$from.node(-1), $from.index(-1)];
    const fits = (from, to) => nodes.every(({ type }) => parent.canReplaceWith(from, to, type));
    const isEmpty = $from.parent.content.size === 0 && fits(index, index + 1);
    if (!isEmpty && !fits(index + 1, index + 1)) return false;
    const from = isEmpty ? $from.before() : $from.after();
    tr.replaceWith(from, $from.after(), nodes);
    const end = from + nodes.reduce((size, node) => size + node.nodeSize, 0);
    if (cursor === 'after') {
      const next = tr.doc.resolve(end);
      if (!next.nodeAfter?.isTextblock) tr.insert(end, schema.nodes.paragraph.create());
      tr.setSelection(TextSelection.create(tr.doc, end + 1));
    } else if (cursor === 'end') {
      tr.setSelection(Selection.near(tr.doc.resolve(end), -1));
    } else {
      tr.setSelection(Selection.near(tr.doc.resolve(from), 1));
    }
    return true;
  };
}
