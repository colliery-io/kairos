// The editor writes `a\_b`. The underscore in a word is no Markdown, and
// Kairos reads a user name such as `@robin_x` from the text (KAIROS-T-0905).

import { endOf, meaning, parse, startOf } from './tree.js';

/** The edited text with no backslash before `_` and `@` inside a word. */
export function withPlainUnderscores(edited) {
  let text = '';
  let done = 0;
  const visit = (node) => {
    if (node.type === 'text') {
      const raw = edited.text.slice(startOf(node), endOf(node));
      text += edited.text.slice(done, startOf(node)) + raw.replace(/(?<=[A-Za-z0-9])\\([_@])(?=[A-Za-z0-9])/g, '$1');
      done = endOf(node);
    }
    for (const child of node.children ?? []) visit(child);
  };
  visit(edited.tree);
  text += edited.text.slice(done);
  if (text === edited.text) return edited;
  const plain = { text, tree: parse(text) };
  return meaning(plain.tree) === meaning(edited.tree) ? plain : edited;
}
