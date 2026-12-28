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
 * @param {object} [options.services]  what the page does for the editor; without
 *   one of them, the editor does not offer that part
 * @param {(path: string, body?: object, signal?: AbortSignal) => Promise<object>} [options.services.request]
 *   a request to the API: the search of "@"
 * @param {(query: string) => { user_name: string, display_name: string }[] | null} [options.services.people]
 *   the people that a text can mention, or `null` while the page reads them
 * @param {{ id?: string, itemType: string, taskType?: string }} [options.services.template]
 *   where the template of the item is, for its sections in the "/" menu
 * @param {(file: File) => Promise<string>} [options.services.upload]
 *   gives the Markdown of an uploaded image, or rejects with the reason
 * @param {(state: { running: number, refused: string[], started: boolean }) => void} [options.services.onUploads]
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
