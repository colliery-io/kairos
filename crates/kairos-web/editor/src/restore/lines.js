// Line endings, and the prefix that a container puts before each line.

/** The line ending that the text uses most. */
export function lineEndingOf(text) {
  const crlf = text.split('\r\n').length - 1;
  const lf = text.split('\n').length - 1 - crlf;
  return crlf > lf ? '\r\n' : '\n';
}

export const splitLines = (text) => text.split(/\r\n|\n/);

export function lineStart(text, offset) {
  return text.lastIndexOf('\n', offset - 1) + 1;
}

/** The offset of the end of the line, before its line ending. */
export function lineEnd(text, offset) {
  const at = text.indexOf('\n', offset);
  if (at < 0) return text.length;
  return text[at - 1] === '\r' ? at - 1 : at;
}

const CHECKBOX_AT_END = /([-*+]|\d+[.)])([ \t]+)\[[ xX]\][ \t]+$/;

/**
 * What the second and later lines of a node at `offset` start with. The
 * quote marks repeat on each line. A list marker leaves spaces of its width,
 * and a checkbox leaves nothing.
 */
export function continuationPrefix(text, offset) {
  const before = text.slice(lineStart(text, offset), offset).replace(CHECKBOX_AT_END, '$1$2');
  return before.replace(/[^\s>]/g, ' ');
}

/** Take a node out of its container, and give its lines another prefix. */
export function changePrefix(text, oldPrefix, newPrefix, lineEnding) {
  const [first, ...rest] = splitLines(text);
  const moved = rest.map((line) => {
    const content = withoutPrefix(line, oldPrefix);
    return content.trim() ? newPrefix + content : newPrefix.trimEnd();
  });
  return [first, ...moved].join(lineEnding);
}

/** The text with the prefix taken from its second and later lines. */
export function dropPrefix(text, prefix) {
  const [first, ...rest] = splitLines(text);
  return [first, ...rest.map((line) => withoutPrefix(line, prefix))].join('\n');
}

// A lazy line can have less than the full prefix, and a line of code can
// start with more spaces. Take only what the prefix has.
function withoutPrefix(line, prefix) {
  let at = 0;
  while (at < prefix.length && line[at] === prefix[at]) at++;
  return line.slice(at);
}
