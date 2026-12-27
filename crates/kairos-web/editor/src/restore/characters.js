// How Markdown writes the characters of a text.

import { decodeString } from 'micromark-util-decode-string';

const ESCAPE = /^\\[!-/:-@[-`{-~]/;
const ENTITY = /^&(?:#\d{1,7}|#[xX][\da-fA-F]{1,6}|[A-Za-z][A-Za-z\d]{0,30});/;
// The spaces around a soft line break and the prefix of the next line belong
// to the break. Only the marks of a quote can be in that prefix.
const LINE_BREAK = /^[ \t]*(?:\r\n|\n|\r)[ \t>]*/;

/** The first visible character of `raw`, and the length of its text. */
export function readCharacter(raw) {
  const lineBreak = LINE_BREAK.exec(raw);
  if (lineBreak) return { char: '\n', length: lineBreak[0].length };
  if (ESCAPE.test(raw)) return { char: raw[1], length: 2 };
  const entity = ENTITY.exec(raw)?.[0];
  if (entity && decodeString(entity) !== entity) return { char: decodeString(entity), length: entity.length };
  const char = String.fromCodePoint(raw.codePointAt(0));
  return { char, length: char.length };
}

/** The same in inline code, which has no escapes. A line break is a space. */
export function readCodeCharacter(raw) {
  const lineBreak = LINE_BREAK.exec(raw);
  if (lineBreak) return { char: ' ', length: lineBreak[0].length };
  const char = String.fromCodePoint(raw.codePointAt(0));
  return { char, length: char.length };
}
