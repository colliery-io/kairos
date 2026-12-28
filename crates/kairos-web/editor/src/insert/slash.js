// The source of the "/" list: the blocks, and the sections of the template.

import { blockOptions } from './blocks.js';
import { sectionOptions } from './sections.js';

const MOST_LENGTH = 30;

const isInCodeOrLink = ($pos) => $pos.marks().some(({ type }) => ['inlineCode', 'link'].includes(type.name));

/** `template` gives the template of the item, or `null`. */
export function slashSource(ctx, { template, addSnippet }) {
  let text = null; // of the template, after the first read
  let reading = null;
  const read = () => {
    reading ??= Promise.resolve(template?.()).then(
      (found) => { text = found || null; },
      // The next "/" asks again.
      () => { reading = null; },
    );
    return reading;
  };
  return {
    trigger: '/',
    label: 'Insert',
    opensAt(state, $pos) {
      const { parent, parentOffset } = $pos;
      if (parent.type.name !== 'paragraph' || /^table_/.test($pos.node(-1).type.name) || isInCodeOrLink($pos)) return false;
      const before = parent.textBetween(0, parentOffset, '\n', '\n');
      return before === '' || /\s$/.test(before);
    },
    accepts: (query) => query.length <= MOST_LENGTH && !/^\s|\/|￼|\s\s/.test(query),
    search(view, query, show) {
      const options = () => {
        const range = { from: view.state.selection.head - query.length - 1, to: view.state.selection.head };
        return [
          ...blockOptions(view.state, query, range),
          ...(text ? sectionOptions(ctx, view.state, text, query, range, addSnippet) : []),
        ];
      };
      show({ options: options() });
      if (template && !text) read().then(() => text && show({ options: options() }));
    },
  };
}
