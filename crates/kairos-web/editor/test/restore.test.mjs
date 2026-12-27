// One test for each rule of `restore`. The first text is what Kairos has, the
// second is what the editor wrote, the third is what Kairos must get.

import assert from 'node:assert/strict';
import { describe, test } from 'node:test';

import { restore } from '../src/restore/index.js';
import { findUntouchedChange } from '../src/restore/audit.js';
import { fragileBlocks } from '../src/restore/fragile.js';
import { withoutPlaceholders } from '../src/restore/placeholders.js';
import { parse } from '../src/restore/tree.js';

function gives(stored, written, expected) {
  assert.deepEqual(restore(stored, written), { text: expected, sure: true });
}

describe('nothing changed', () => {
  const same = {
    'bullets, table padding and emphasis': ['* a _b_\n\n|a|b|\n|-|-|\n|1|2|', '- a *b*\n\n| a | b |\n| - | - |\n| 1 | 2 |\n'],
    'escapes and entities': ['a_b &amp; [x]\n', 'a\\_b & \\[x]\n'],
    'a reference link and its definition': ['[a][r]\n\n[r]: /u\n', '[a](/u)\n'],
    'a loose list written tight': ['- a\n\n- b\n', '- a\n- b\n'],
    'line endings of Windows': ['a\r\nb\r\n\r\n- c\r\n', 'a\nb\n\n* c\n'],
    'spaces and blank lines at the end': ['a\n\n\n  \n', 'a\n'],
    'an empty text': ['', ''],
    'emphasis in emphasis': ['*a **b *c* d** e* f\n', '*a **b c d** e* f\n'],
  };
  for (const [name, [stored, written]] of Object.entries(same)) {
    test(name, () => gives(stored, written, stored));
  }
});

describe('one block changed', () => {
  test('a word in a soft-wrapped paragraph', () => {
    gives('one_a\ntwo *b* end\n\nnext_x\n', 'one\\_a\ntwo *b* new end\n\nnext\\_x\n', 'one_a\ntwo *b* new end\n\nnext_x\n');
  });
  test('no blank line comes between a paragraph and its list', () => {
    gives('Text:\n* a\n* b\n', 'Text: new\n\n- a\n- b\n', 'Text: new\n* a\n* b\n');
  });
  test('one item of a nested list', () => {
    gives('*   a\n    + b\n    + c\n', '- a\n  - b new\n  - c\n', '*   a\n    + b new\n    + c\n');
  });
  test('one cell, also with a pipe in the cell next to it', () => {
    gives('|a|b|\n|-|-|\n|1 \\| 2|x|\n', '| a | b |\n| - | - |\n| 1 \\| 2 | x new |\n', '|a|b|\n|-|-|\n|1 \\| 2|x new|\n');
  });
  test('an empty cell, and a cell that gets empty', () => {
    gives('| a |  |\n|---|---|\n| b | c |\n', '| a | n |\n| - | - |\n| b |   |\n', '| a | n |\n|---|---|\n| b |  |\n');
  });
  test('a checkbox', () => gives('* [ ] a\n* [X] b\n', '- [x] a\n- [x] b\n', '* [x] a\n* [X] b\n'));
  test('a code block keeps its fences and the line endings of the text', () => {
    gives('~~~\r\nx\r\n~~~\r\n\r\n* a\r\n', '```\nx\ny\n```\n\n- a\n', '~~~\r\nx\r\ny\r\n~~~\r\n\r\n* a\r\n');
  });
  test('a line in a quote', () => gives('> a\n> b\n>\n> * c\n', '> a\n> b new\n>\n> - c\n', '> a\n> b new\n>\n> * c\n'));
  test('a paragraph that becomes a heading', () => gives('a\n* b\n', '# a\n\n- b\n', '# a\n* b\n'));
});

describe('typing leaves the other words of the block', () => {
  // The editor writes the block in its own style, and here with " new".
  const typed = {
    'a soft line break after an emphasis': [
      'Read *the plan* first and\nthen `the code` and the MARK list.\n',
      'Read *the plan* first and\nthen `the code` and the MARK new list.\n',
    ],
    'a break inside an emphasis, in an item': [
      '- Read *the plan, and\n  the* next `step` of\n  the MARK list\n',
      '* Read *the plan, and\n  the* next `step` of\n  the MARK new list\n',
    ],
    'a break in an item of an item': [
      '1. a\n   - Read **the plan** MARK and\n     the _code_ of it\n     again\n',
      '1. a\n   * Read **the plan** MARK new and\n     the *code* of it\n     again\n',
    ],
    'a break in an item in a quote': [
      '> - Read `the plan` and\n>   the *code* MARK of\n>   it\n',
      '> * Read `the plan` and\n>   the *code* MARK new of\n>   it\n',
    ],
    'a break in a task': [
      '- [ ] Read _the plan_ and\n  the MARK code\n',
      '* [ ] Read *the plan* and\n  the MARK new code\n',
    ],
    'a heading of two lines': [
      'The *plan* and\nthe MARK code\n===\n',
      '# The *plan* and&#xA;the MARK new code\n',
    ],
    'an odd indent of the next line': [
      'Read *the plan*\n    and the MARK code\n',
      'Read *the plan*\nand the MARK new code\n',
    ],
    'an asterisk alone': ['Plan vs *name MARK\n', 'Plan vs \\*name MARK new\n'],
    'a bracket alone': ['Text. [Word] MARK one\n', 'Text. \\[Word] MARK new one\n'],
    'an underscore, a tick and a less-than sign': ['_a `b <c MARK d\n', '\\_a \\`b \\<c MARK new d\n'],
    'marks that do not match': [
      '**Take what *name did MARK** and more\n',
      '\\**Take what name did MARK new* and more\n',
    ],
    'code with a line break': ['- Read `the\n  plan` and MARK\n', '* Read `the plan` and MARK new\n'],
    'an entity and an escape': ['a &amp; b \\* c MARK\n', 'a & b \\* c MARK new\n'],
    'a cell': ['|a_b *c MARK|_d_|\n|-|-|\n', '| a\\_b \\*c MARK new | *d* |\n| - | - |\n'],
    'a link that has no end': ['[see https://example.com/a_b MARK\n', '\\[see <https://example.com/a_b> MARK new\n'],
  };
  for (const [name, [stored, written]] of Object.entries(typed)) {
    test(name, () => gives(stored, written, stored.replace('MARK', 'MARK new')));
  }
  test('two words at two places', () => {
    gives('*a and b_c\nand *d or e\n', '\\*a new and b\\_c\nand \\*d or new e\n', '*a new and b_c\nand *d or new e\n');
  });
  test('a word that goes, and a word that changes', () => {
    gives('*a big [plan] of _it_\n', '\\*a \\[plans] of *it*\n', '*a [plans] of _it_\n');
  });
  test('text that looks like Markdown gets an escape, and only that text', () => {
    gives('*a MARK b_c\n', '\\*a MARK \\*x\\* b\\_c\n', '*a MARK \\*x\\* b_c\n');
  });
  test('a word gets bold, or is not bold any more', () => {
    gives('*a word b_c\n', '\\*a **word** b\\_c\n', '*a **word** b_c\n');
    gives('*a __word__ b_c\n', '\\*a word b\\_c\n', '*a word b_c\n');
  });
});

describe('a new part', () => {
  test('an item gets the marker of its list', () => gives('* a\n* b\n', '- a\n- n\n- b\n', '* a\n* n\n* b\n'));
  test('an item of an ordered list gets the next number', () => gives('3) a\n4) b\n', '3. a\n4. b\n5. n\n', '3) a\n4) b\n5) n\n'));
  test('a list with the same number everywhere keeps it', () => gives('1. a\n1. b\n', '1. a\n2. b\n3. n\n', '1. a\n1. b\n1. n\n'));
  test('the halves of an item keep the text below them', () => {
    gives('* a\n  * b_c\n', '- a\n- n\n  - b\\_c\n', '* a\n* n\n  * b_c\n');
  });
  test('a new item has the spaces of its list', () => {
    gives('-   a\n\n    b\n    c\n', '- a\n\n- n\n\n  b\n  c\n', '-   a\n\n-   n\n\n    b\n    c\n');
  });
  test('the text under a checkbox keeps its place', () => {
    gives('- [ ] a\n  b\n  - c\n', '- [ ] a\n  b\n- [ ] n\n  - c\n', '- [ ] a\n  b\n- [ ] n\n  - c\n');
  });
  test('a row after the header', () => gives('|a|\n|-|\n|1|\n', '| a |\n| - |\n| n |\n| 1 |\n', '|a|\n|-|\n| n |\n|1|\n'));
  test('a column', () => gives('|a|b|\n|-|-|\n|1|2|\n', '| a | n | b |\n| - | - | - |\n| 1 |   | 2 |\n', '|a| n |b|\n|-|---|-|\n|1|  |2|\n'));
  test('a block before the first and after the last', () => {
    gives('* a', 'first\n\n- a\n\nlast\n', 'first\n\n* a\n\nlast');
  });
});

describe('a removed part', () => {
  test('a block goes with one gap', () => gives('* a\n\nb\n\n\n* * *\n', '- a\n\n---\n', '* a\n\n\n* * *\n'));
  test('the next item takes the first number', () => gives('1. a\n2. b\n3. c\n', '1. b\n2. c\n', '1. b\n3. c\n'));
  test('a row, and not the row of dashes', () => gives('|a|\n|-|\n|1|\n|2|\n', '| a |\n| - |\n| 2 |\n', '|a|\n|-|\n|2|\n'));
  test('the first column', () => gives('| a |b|\n|---|-|\n| 1 |2|\n', '| b |\n| - |\n| 2 |\n', '|b|\n|-|\n|2|\n'));
  test('a definition stays when its link goes', () => {
    gives('[a][r]\n\nb\n\n[r]: /u\n', 'b\n', 'b\n\n[r]: /u\n');
  });
  test('all of the text', () => gives('* a\n', '', '\n'));
});

test('a block that moved keeps its text', () => {
  gives('* a_b\n\nc\n\nd\n', 'c\n\nd\n\n- a\\_b\n', 'c\n\nd\n\n* a_b\n');
});

describe('not sure', () => {
  test('two lists that would become one get another marker, and it says so', () => {
    const { text, sure, reason } = restore('- a\n\nb\n\n- c\n', '- a\n\n* c\n');
    assert.deepEqual({ text, sure }, { text: '- a\n\n* c\n', sure: false });
    assert.ok(reason);
  });
  test('a row with too many cells: the table is written again', () => {
    const { sure, text } = restore('x_y\n\n|a|\n|-|\n|1|2|\n', 'x\\_y\n\n| a | n |   |\n| - | - | - |\n| 1 |   | 2 |\n');
    assert.equal(sure, false);
    assert.ok(text.startsWith('x_y\n\n|'), 'the rest of the document stays');
  });
});

describe('the check finds a change that nobody made', () => {
  const read = (text) => ({ text, tree: parse(text) });
  const found = (stored, result) => findUntouchedChange(read(stored), read(result));
  const wrong = {
    'another bullet': ['- a\n\nb\n', '* a\n\nb new\n'],
    'a new blank line': ['a\n- b\n', 'a new\n\n- b\n'],
    'another padding of a cell': ['|a|b|\n|-|-|\n', '| a |n|\n|-|-|\n'],
    'another row of dashes': ['|a|b|\n|-|-|\n', '|a|n|\n|---|-|\n'],
    'a definition that is gone': ['a\n\n[r]: /u\n', 'a new\n'],
    'another emphasis in a block that moved': ['_a_\n\nb\n\nc\n', 'b\n\nc\n\n*a*\n'],
    'another bullet of a list that moved': ['- a\n\nb\n\nc\n', 'b\n\nc\n\n* a\n'],
    'an escape in an edited block': ['*a b\n', '\\*a b new\n'],
    'an indent in an edited block': ['a *b*\nc\n', 'a *b*\n      c new\n'],
    'another emphasis in an edited block': ['_a_ b\n', '*a* b new\n'],
    'another end of a heading': ['# a #\n', '# a new\n'],
    'other fences': ['~~~\na\n~~~\n', '```\na\nb\n```\n'],
    'spaces at the end': ['a\n\nb  \n', 'a new\n\nb\n'],
  };
  for (const [name, [stored, result]] of Object.entries(wrong)) {
    test(name, () => assert.ok(found(stored, result)));
  }
  test('and nothing in a good result', () => assert.equal(found('- a\n- b\n', '- a new\n- b\n'), null));
});

test('finds the blocks that the editor reads as something else', () => {
  assert.deepEqual(fragileBlocks('_a_\n\nb\n\nb\n\nx <u>y</u>\n', '*a*\n\nb\n\nb\n\nx y\n'), ['x <u>y</u>']);
});

describe('what the editor adds on its own', () => {
  test('the tag for an empty paragraph', () => {
    assert.equal(withoutPlaceholders('a\n\n<br />\n\nb\n\n<br />\n', 'a\n\nb\n'), 'a\n\nb\n');
    assert.equal(withoutPlaceholders('- <br />\n- b\n', '-\n- b\n'), '- \n- b\n');
  });
  test('the tag between two lists, which stay two lists', () => {
    assert.equal(withoutPlaceholders('- a\n\n<br />\n\n- b\n', '- a\n\nx\n\n- b\n'), '- a\n\n* b\n');
  });
  test('the tag stays when the stored text has it', () => {
    assert.equal(withoutPlaceholders('a<br />b\n\n<br />\n', 'a<br />b\n'), 'a<br />b\n\n<br />\n');
  });
  test('the empty row of a table with only a header', () => {
    assert.equal(withoutPlaceholders('| a |\n| - |\n|   |\n', '|a|\n|-|\n'), '| a |\n| - |\n');
    const two = '| b |\n| - |\n|   |\n\n| a |\n| - |\n';
    assert.equal(withoutPlaceholders(`${two}|   |\n`, two), two);
    assert.equal(withoutPlaceholders('| a |\n| - |\n|   |\n', '|a|\n|-|\n||\n'), '| a |\n| - |\n|   |\n');
  });
});
