// KAIROS-T-0904: does the editor show a document as the renderer of Kairos
// shows it? The documents and the HTML of the renderer are in
// `crates/kairos-markdown/tests/documents`; its test writes the HTML.

import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { after, before, describe, test } from 'node:test';

import { openPage } from './chromium.mjs';

const FOLDER = new URL('../../../../kairos-markdown/tests/documents/', import.meta.url);
const read = (name) => readFileSync(new URL(name, FOLDER), 'utf8');

// Each document that the two read in different ways: the lines that only one
// of them shows. A difference that goes away fails too, so the list is true.
// None of them changes the stored text.
const DIFFERENCES = {
  footnotes: {
    why: 'The renderer numbers the footnotes. The editor shows the name of each one.',
    editor: ['p Text[^1] and [^name].'],
    renderer: ['p Text[^1] and [^2].'],
  },
  'html-block': {
    why: 'Both show raw HTML as text. The renderer puts blocks that follow each other in one line.',
    editor: ['p <div class="note"> <b>raw</b> </div>', 'p <!-- a comment -->'],
    renderer: ['p <div class="note"> <b>raw</b> </div> <!-- a comment -->'],
  },
  'links-bare': {
    why: 'The editor shows a bare address as a link. The renderer shows it as text.',
    editor: [
      'p See [https://example.com/a_b](https://example.com/a_b) and [www.example.com](http://www.example.com), or write to [robin@example.com](mailto:robin@example.com).',
    ],
    renderer: ['p See https://example.com/a_b and www.example.com, or write to robin@example.com.'],
  },
  'links-unsafe': {
    why: 'The renderer drops an address that can run a script. The editor keeps it as a link; the CSP of the page stops the script.',
    editor: ['p [bad](javascript:alert) and ![bad](data:text/html,x).'],
    renderer: ['p bad and bad.'],
  },
  'smart-text': {
    why: 'One tilde inside a word: the editor strikes the text out. The renderer shows the tildes.',
    editor: ['p "Quotes" -- dashes... and \'more\' :smile: $x$ ==mark== H<s>2</>O'],
    renderer: ['p "Quotes" -- dashes... and \'more\' :smile: $x$ ==mark== H~2~O'],
  },
  'table-long-row': {
    why: 'A row with more cells than the header: the renderer hides the last cells. The editor shows them.',
    editor: ['  row left: 1 | left: 2 | left: 3'],
    renderer: ['  row left: 1 | left: 2'],
  },
  'table-only-header': {
    why: 'The editor adds an empty row to a table with only a header, to type in.',
    editor: ['  row '],
    renderer: [],
  },
  tables: {
    why: 'A row with fewer cells than the header: the renderer adds the empty cells. The editor shows a short row.',
    editor: ['  row left: short'],
    renderer: ['  row left: short | center:  | right:  | left: '],
  },
};

describe('the editor shows what the renderer of Kairos shows', () => {
  let page;
  let close;
  before(async () => {
    ({ page, close } = await openPage('test/browser/reader.js', 'Reader'));
  });
  after(() => close());

  const names = readdirSync(FOLDER).filter((name) => name.endsWith('.md')).map((name) => name.slice(0, -3));

  test('the list names only documents that exist', () => {
    assert.deepEqual(Object.keys(DIFFERENCES).filter((name) => !names.includes(name)), []);
  });

  for (const name of names) {
    const known = DIFFERENCES[name];
    test(known ? `${name}: ${known.why}` : name, async () => {
      const [editor, renderer] = await page.evaluate(
        async ([markdown, html]) => [await Reader.shownByEditor(markdown), Reader.shownByRenderer(html)],
        [read(`${name}.md`), read(`${name}.html`)],
      );
      assert.ok(editor.length, 'the editor shows something');
      if (!known) return assert.deepEqual(editor, renderer);
      const without = (lines, others) => lines.filter((line) => !others.includes(line));
      assert.deepEqual(without(editor, renderer), known.editor);
      assert.deepEqual(without(renderer, editor), known.renderer);
    });
  }
});
