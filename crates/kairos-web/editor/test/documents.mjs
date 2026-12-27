// Random Markdown documents in the styles that people and agents write.

const WORDS = [
  'plan', 'review', 'server', 'the', 'a', 'release', 'draft', 'and', 'person', 'board', 'reads', 'writes',
  'Robin', 'Sam', 'Jamie', 'snake_case', '2*3', 'a<b', '#7', '&amp;', '\\*star\\*', 'https://example.com/a_b',
  '1.5', 'robin@example.com', 'x--y', '"quoted"', '[note]', '~5', 'é', '日本',
];

export function randomDocument(random) {
  const blocks = random.times(random.between(1, 9), () => block(random, 0));
  const definitions = random.chance(0.2) ? ['[ref]: https://example.com/ref "Title"'] : [];
  const notes = random.chance(0.15) ? ['Text with a note[^1].', '[^1]: The note.'] : [];
  let text = [...blocks, ...notes, ...definitions].reduce((all, next) => all + gap(random, all, next) + next);
  text += random.pick(['\n', '\n', '\n', '', '\n\n', '  \n']);
  return random.chance(0.12) ? text.replace(/\n/g, '\r\n') : text;
}

// Most blocks have one blank line between them. Some writers leave it out.
function gap(random, before, after) {
  if (random.chance(0.12) && /^(#|- |```|\|)/.test(after)) return '\n';
  return random.chance(0.08) ? '\n\n\n' : '\n\n';
}

function block(random, depth) {
  const makers = [paragraph, paragraph, heading, list, list, taskList, orderedList, table, table, fence];
  if (depth === 0) makers.push(quote, html, image, rule, indentedCode, setextHeading);
  return random.pick(makers)(random, depth);
}

// Marks that open and do not close, or close and do not open. They are
// literal text, or they pair with marks far away.
const LONE_MARKS = [
  '*name', 'vs *', 'end*', '_name', 'end_', '**open', 'close**', '[Word]', '[', ']', '`tick', '<', '<name', '~~',
  '**Take what *name did well** more', '*a **b* c**', '__a _b__',
];

const words = (random, low, high) => random.times(random.between(low, high), () => random.pick(WORDS)).join(' ');

function inline(random) {
  const parts = random.times(random.between(1, 4), () => {
    const text = words(random, 1, 4);
    const plain = random.pick(['one', 'two words', 'three']);
    return random.pick([
      text, text, text, `**${plain}**`, `*${plain}*`, `_${plain}_`, `__${plain}__`, `~~${plain}~~`, `\`${plain}\``,
      `[${plain}](https://example.com)`, `[${plain}][ref]`, `<https://example.com>`, `**bold *both* end**`,
      `![${plain}](/p.png)`, '`` a`b ``', '`code of\ntwo lines`', random.pick(LONE_MARKS), `${text} ${random.pick(LONE_MARKS)} ${plain}`,
    ]);
  });
  return parts.join(' ');
}

function paragraph(random) {
  const lines = random.times(random.pick([1, 1, 2, 3]), () => inline(random));
  return lines.join(random.pick(['\n', '\n', '  \n', '\\\n', ' \n']));
}

const heading = (random) => `${'#'.repeat(random.between(1, 4))} ${inline(random)}${random.pick(['', '', ' ##'])}`;
const setextHeading = (random) => `${words(random, 1, 3)}\n${random.pick(['===', '---'])}`;
const rule = (random) => random.pick(['---', '***', '* * *']);
const html = (random) => random.pick(['<div>\n<b>raw</b>\n</div>', '<!-- a comment -->']);
const image = () => '![a picture](/p.png "Title")';
const indentedCode = () => '    indented\n      code';

function fence(random) {
  const mark = random.pick(['```', '```', '~~~', '````']);
  const lines = random.pick([['let a = 1;', '', '  b();'], ['graph TD', '  A --> B'], ['| not | a table |'], ['']]);
  return [mark + random.pick(['', 'rust', 'mermaid']), ...lines, mark].join('\n');
}

const quote = (random) => prefixed(random.times(random.between(1, 2), () => block(random, 2)).join('\n\n'), '> ', '> ');

function prefixed(text, first, rest) {
  return text.split('\n').map((line, at) => (at ? (rest + line).trimEnd() : first + line)).join('\n');
}

function listOf(random, depth, markerOf) {
  const loose = random.chance(0.25);
  const items = random.times(random.between(1, 5), (at) => {
    const marker = markerOf(at);
    const indent = ' '.repeat(/^\S+ */.exec(marker)[0].length);
    let text = random.chance(0.05) ? '' : inline(random);
    if (random.chance(0.25)) text += `\n${inline(random)}`;
    if (depth < 2 && random.chance(0.2)) text += `\n${random.pick([list, orderedList, taskList])(random, depth + 1)}`;
    if (depth < 2 && random.chance(0.08)) text += `\n\n${random.pick([paragraph, fence, table])(random, 2)}`;
    return prefixed(text, marker, indent).trimEnd();
  });
  return items.join(loose ? '\n\n' : '\n');
}

function list(random, depth) {
  const marker = random.pick(['- ', '- ', '- ', '* ', '+ ', '-   ']);
  return listOf(random, depth, () => marker);
}

function orderedList(random, depth) {
  const [start, step] = random.pick([[1, 1], [1, 1], [1, 0], [3, 1], [9, 1]]);
  const end = random.pick(['.', '.', ')']);
  return listOf(random, depth, (at) => `${start + at * step}${end} `);
}

function taskList(random, depth) {
  return listOf(random, depth, () => `- ${random.pick(['[ ]', '[x]', '[X]'])} `);
}

function table(random) {
  const width = random.between(1, 4);
  const closed = width === 1 || random.chance(0.85);
  const pad = () => ' '.repeat(random.pick([0, 1, 1, 1, 3]));
  const line = (cells) => {
    const text = cells.join('|');
    return closed ? `|${text}|` : text.trim();
  };
  const cell = () => {
    if (closed && random.chance(0.12)) return pad();
    return pad() + random.pick([words(random, 1, 3), '`code`', '**bold**', 'a \\| b', '[l](/u)']) + pad();
  };
  const dashes = () => pad() + random.pick(['---', '---', ':--', ':-:', '--:', '------']) + pad();
  const count = random.between(0, 4);
  const rows = random.times(count, () => {
    // Some rows have fewer or more cells than the header.
    const cells = closed && random.chance(0.05) ? random.between(1, width + 1) : width;
    return line(random.times(cells, cell));
  });
  return [line(random.times(width, () => ` ${words(random, 1, 2)} `)), line(random.times(width, dashes)), ...rows].join('\n');
}
