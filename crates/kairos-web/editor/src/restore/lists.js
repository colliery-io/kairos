// The markers of list items.

import { endOf, startOf } from './tree.js';

/** A bullet, or a number (1) and what comes after it (2), then the spaces. */
export const LIST_MARKER = /^(?:[-*+]|(\d+)([.)]))([ \t]+|(?=[\r\n])|$)/;

const OTHER_MARKER = { '-': '*', '*': '-', '+': '-', '.': ')', ')': '.' };

/**
 * Two lists next to each other are one list when they have the same marker.
 * Give the items of the second list another one.
 */
export function keepApart(patches, text, left, right) {
  if (left.type !== 'list' || right.type !== 'list') return;
  if (text[markerEnd(text, left.children[0])] !== text[markerEnd(text, right.children[0])]) return;
  for (const item of right.children) {
    const at = markerEnd(text, item);
    patches.replace(at, at + 1, OTHER_MARKER[text[at]]);
  }
}

// The place of the bullet, or of the dot or the bracket after the number.
function markerEnd(text, item) {
  const marker = LIST_MARKER.exec(text.slice(startOf(item), endOf(item)));
  return startOf(item) + marker[0].trimEnd().length - 1;
}
