// The editor writes a whole document in its own style. `restore` gives the
// stored text back, with only the change of the person in it.

import { findUntouchedChange } from './audit.js';
import { DETAIL, rewrite } from './rewrite.js';
import { withPlainUnderscores } from './escapes.js';
import { meaning, parse } from './tree.js';

/**
 * @param {string} storedText  the Markdown that the person opened
 * @param {string} editedText  the Markdown that the editor wrote
 * @param {string[]} [snippets]  Markdown that the person put in as it is
 * @returns {{ text: string, sure: boolean, reason?: string }}
 *   `text` always means what `editedText` means. `sure` is true only when a
 *   check found that no text changed outside of the edited blocks. When it is
 *   false, `reason` says why, and a person must see the changes before a save.
 */
export function restore(storedText, editedText, snippets = []) {
  if (storedText === editedText) return { text: storedText, sure: true };
  const stored = { text: storedText, tree: parse(storedText) };
  const edited = withPlainUnderscores({ text: editedText, tree: parse(editedText) });
  const known = snippets.map((text) => ({ text, tree: parse(text) }));
  if (meaning(stored.tree) === meaning(edited.tree)) return { text: storedText, sure: true };

  let best = null;
  for (const detail of Object.values(DETAIL)) {
    const text = rewrite(stored, edited, detail, known);
    if (text === null) continue;
    const result = { text, tree: parse(text) };
    if (meaning(result.tree) !== meaning(edited.tree)) continue;
    const reason = findUntouchedChange(stored, result);
    if (reason === null) return { text, sure: true };
    best ??= { text, sure: false, reason };
  }
  if (best) return best;

  // No small change means the same. What the editor wrote can still be good.
  const reason = findUntouchedChange(stored, edited);
  if (reason === null) return { text: edited.text, sure: true };
  return { text: edited.text, sure: false, reason };
}
