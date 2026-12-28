// Makes an editor, and gives its text with the change of the person in it.
import { CrepeBuilder } from '@milkdown/crepe/builder';
import { cursor } from '@milkdown/crepe/feature/cursor';
import { linkTooltip } from '@milkdown/crepe/feature/link-tooltip';
import { listItem } from '@milkdown/crepe/feature/list-item';
import { table } from '@milkdown/crepe/feature/table';
import { tableBlockConfig } from '@milkdown/kit/component/table-block';
import { remarkStringifyOptionsCtx } from '@milkdown/kit/core';
import { setMarkdown } from '@milkdown/kit/utils';

import './editor.css';
import { docOf, readsAs, writeMarkdown, writeUnedited } from './document.js';
import { fragileBlocks } from './restore/fragile.js';
import { addInserts } from './insert/index.js';
import { restore } from './restore/index.js';

/**
 * See `mount` in `index.js` for the options and the handle. This gives the
 * editor of Milkdown too, for the tests.
 */
export async function createEditor(element, options) {
  const { markdown, onChange, readonly = false, label, tabIndent = false, services = {} } = options;
  let stored = markdown;
  let fragile = null; // of `stored`, when the first edit needs it
  let last = null;
  let snippets = []; // Markdown that went in as it is, since `stored`

  const builder = new CrepeBuilder({
    root: element,
    defaultValue: markdown,
    preserveSource: true,
    ariaLabel: label,
    tabIndent,
  });
  for (const feature of [cursor, linkTooltip, listItem, table]) builder.addFeature(feature);
  builder.editor.config((ctx) => {
    ctx.update(remarkStringifyOptionsCtx, (style) => ({ ...style, bullet: '-' }));
    // A click in a cell puts the cursor there. The default selects the cell,
    // and the next key then replaces its text (KAIROS-T-0904).
    ctx.update(tableBlockConfig.key, (config) => ({ ...config, selectCellOnClick: false }));
  });
  addInserts(builder.editor, services, (text) => { snippets = [...snippets, text]; });
  if (readonly) builder.setReadonly(true);
  // Not `markdownUpdated`: it writes the Markdown first, and a fault there
  // would stop it with no word to the page.
  builder.on((listener) => listener.updated(() => onChange?.(getOrFailure())));
  const editor = await builder.create();

  function get() {
    const doc = editor.action(docOf);
    // A save, the draft and `onChange` ask for the same document.
    if (last?.doc === doc) return last.result;
    last = { doc, result: resultOf(editor, stored, snippets, findFragile) };
    return last.result;
  }

  // A read that fails after an edit must reach the page: it has a text that
  // it cannot save.
  function getOrFailure() {
    try {
      return get();
    } catch (error) {
      console.error(error);
      return { sure: false, reason: `the read failed: ${error.message}` };
    }
  }

  function findFragile() {
    fragile ??= fragileBlocks(stored, editor.action(writeUnedited(stored)));
    return fragile;
  }

  /**
   * Take another stored text: a new version, or the text that was saved. With
   * the text that the editor already has, the cursor and the undo steps stay.
   */
  function set(text) {
    const applied = editor.action(setMarkdown(text, { addToHistory: false, deferWhileComposing: false }));
    if (!applied) throw new Error('The editor cannot show this text.');
    stored = text;
    fragile = null;
    snippets = [];
    last = null;
  }

  const handle = {
    get,
    set,
    setReadonly: (value) => void builder.setReadonly(value),
    destroy: async () => void (await builder.destroy()),
  };
  return { handle, editor };
}

function resultOf(editor, stored, snippets, findFragile) {
  const written = editor.action(writeMarkdown(stored));
  let result;
  try {
    result = restore(stored, written, snippets);
    if (result.text !== stored) result = checkFragile(result, findFragile());
  } catch (error) {
    // A fault in `restore` must not stop a person from saving.
    console.error(error);
    return { text: written, sure: false, reason: `the check failed: ${error.message}` };
  }
  // `restore` reads Markdown with its own parser. The editor has the last word.
  if (editor.action(readsAs(result.text))) return result;
  const text = editor.action(readsAs(written)) ? written : result.text;
  return { text, sure: false, reason: 'the editor reads the result in another way' };
}

function checkFragile(result, fragile) {
  if (!result.sure || fragile.every((block) => result.text.includes(block))) return result;
  return { ...result, sure: false, reason: 'the editor cannot show a part of the text as it was' };
}
