// The sections of the template of the item, in the "/" menu.

import { parserCtx } from '@milkdown/kit/core';

import { endOf, parse, startOf } from '../restore/tree.js';
import { insert, matches, optionOf } from './blocks.js';

const plain = (node) => node.value ?? (node.children ?? []).map(plain).join('');
const nameOf = (title) => title.replace(/\s+/g, ' ').trim().toLowerCase();

/** Each heading of a template with the text up to the next heading. */
export function sectionsOf(template) {
  const blocks = parse(template).siblings ?? [];
  const sections = [];
  for (const block of blocks) {
    if (block.type === 'heading') sections.push({ title: plain(block).trim(), from: startOf(block), to: endOf(block) });
    else if (sections.length) sections.at(-1).to = endOf(block);
  }
  return sections.filter(({ title }) => title).map(({ title, from, to }) => ({ title, text: template.slice(from, to) }));
}

/** The sections that the document does not have, for the "/" menu. */
export function sectionOptions(ctx, state, template, query, range, addSnippet) {
  const known = new Set();
  state.doc.descendants((node) => {
    if (node.type.name === 'heading') known.add(nameOf(node.textContent));
    return !node.isTextblock;
  });
  return sectionsOf(template)
    .filter(({ title }) => !known.has(nameOf(title)))
    .filter(({ title }) => matches({ label: title, words: 'section template' }, query))
    .map(({ title, text }) => {
      const change = insert(() => ctx.get(parserCtx)(text).content.content, 'end');
      const option = optionOf(title, (tr, now) => tr.selection.$from.depth === 1 && change(tr, now), 'Section of the template');
      const { run } = option;
      // The file gets the text of the template, not the editor's way to write it.
      return { ...option, run: (view, at) => { addSnippet(text); run(view, at); } };
    })
    .filter(({ fits }) => fits(state, range));
}
