// The editor of the web app. The bundle gives one global, `KairosEditor`.

import { createEditor } from './editor.js';

/**
 * Put an editor in `element`.
 *
 * @param {HTMLElement} element  an empty element that nothing else draws in
 * @param {object} options
 * @param {string} options.markdown  the stored text
 * @param {(result: Result) => void} [options.onChange]
 *   runs a short time after an edit of the person, not after `set`
 * @param {boolean} [options.readonly]
 * @param {string} [options.label]  the name of the field for a screen reader
 * @param {boolean} [options.tabIndent]
 *   whether Tab indents. Off: Tab leaves the editor, as in a form field.
 * @returns {Promise<{ get, set, setReadonly, destroy }>}
 *   It rejects when the editor cannot show the text.
 *
 * `get` throws, and `onChange` gives a result with no `text`, when the editor
 * cannot give its text. `set` throws when it cannot show the text.
 *
 * @typedef {{ text: string, sure: boolean, reason?: string }} Result
 *   `text` is the Markdown to store. When `sure` is false, text can have
 *   changed that the person did not touch: show the changes before a save.
 */
export async function mount(element, options) {
  const { handle } = await createEditor(element, options);
  return handle;
}
