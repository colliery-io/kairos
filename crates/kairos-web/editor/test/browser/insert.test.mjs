// What a person can insert (KAIROS-T-0905), with the keys and the clipboard.

import assert from 'node:assert/strict';
import { after, before, beforeEach, describe, test } from 'node:test';

import { openPage } from './chromium.mjs';

const TEMPLATE = [
  '# Title of it', '', 'Intro.', '', '## Context', '*Why  now?* Say_it.', '', '* one', '* two', '',
  '## Decision', '', '_What_ do we do?', '', '### Detail', '', '| a |b|', '|-|:-:|', '|1|2|', '',
].join('\n');

let page;
let errors;
let close;
before(async () => {
  ({ page, errors, close } = await openPage('src/index.js', 'KairosEditor'));
  await page.evaluate((template) => {
    window.open = async (markdown, services) => {
      await window.handle?.destroy();
      window.log = { requests: [], aborted: 0, uploads: [], templates: 0 };
      window.answer = { people: [], results: {}, fail: false, wait: 0 };
      window.handle = await KairosEditor.mount(document.getElementById('editor'), {
        markdown,
        services: services === null ? undefined : {
          template: { itemType: 'task', taskType: 'bug' },
          people: (query) => window.answer.people?.filter((one) => one.user_name.startsWith(query)) ?? null,
          request: (path, body, signal) => new Promise((resolve, reject) => {
            if (path.startsWith('/api/templates')) {
              window.log.templates++;
              resolve({ total: 3, items: [
                { item_type: 'adr', content: '# No' }, { item_type: 'task', task_type: 'task', content: '# No' },
                { item_type: 'task', task_type: 'bug', content: template },
              ] });
              return;
            }
            window.log.requests.push({ path, body });
            signal.addEventListener('abort', () => { window.log.aborted++; reject(signal.reason); });
            const { fail, results, wait } = window.answer;
            setTimeout(() => (fail ? reject(new Error('no')) : resolve({ results })), wait);
          }),
          upload: (file) => new Promise((resolve, reject) => { window.finish = { ...window.finish, [file.name]: { resolve, reject } }; }),
          onUploads: (state) => window.log.uploads.push(state),
        },
      });
    };
  }, TEMPLATE);
});
after(() => close());
beforeEach(() => { errors.length = 0; });

const open = (markdown, services) => page.evaluate(([text, given]) => window.open(text, given), [markdown, services]);
const get = () => page.evaluate(() => window.handle.get());
const log = () => page.evaluate(() => window.log);
const type = (text) => page.keyboard.type(text);
const press = async (...keys) => { for (const key of keys) await page.keyboard.press(key); };
const options = () => page.locator('.kairos-suggest:not([hidden]) [role=option] .kairos-suggest__label').allTextContents();
const status = () => page.locator('.kairos-suggest:not([hidden]) [role=status]:not([hidden])').allTextContents();
async function gives(text) {
  const { text: found, sure, reason } = await get();
  assert.equal(found, text);
  assert.equal(sure, true, reason);
  assert.deepEqual(errors, []);
}
/** Click at the end of a block. */
async function cursorAfter(text) {
  const block = page.locator('.ProseMirror p, .ProseMirror h1, .ProseMirror h2', { hasText: text }).first();
  const { width, height } = await block.boundingBox();
  await block.click({ position: { x: width - 1, y: height - 4 } });
  await page.waitForTimeout(60);
}
/** A new empty paragraph at the end of the text. */
async function newLine(after) {
  await cursorAfter(after);
  await press('Enter');
}

describe('the "/" menu', () => {
  const ALL = [
    'Heading 1', 'Heading 2', 'Heading 3', 'Heading 4', 'Bulleted list', 'Numbered list', 'Task list', 'Table', 'Quote',
    'Code block', 'Diagram', 'Divider',
  ];
  test('has each block, with a name and a role', async () => {
    await open('a_b\n');
    await newLine('a_b');
    await type('/');
    assert.deepEqual((await options()).slice(0, 12), ALL);
    const editor = page.locator('.ProseMirror');
    assert.equal(await page.getByRole('listbox', { name: 'Insert' }).count(), 1);
    const active = await editor.getAttribute('aria-activedescendant');
    assert.equal(await page.locator(`#${active}`).getAttribute('aria-selected'), 'true');
    assert.equal(await editor.getAttribute('aria-controls'), await page.getByRole('listbox').getAttribute('id'));
    await press('Escape');
    assert.equal(await page.getByRole('listbox').count(), 0);
    assert.equal(await editor.getAttribute('aria-activedescendant'), null);
    await gives('a_b\n\n/\n');
  });

  const inserted = {
    'heading 1': 'x\n\n# Done\n',
    'h2': 'x\n\n## Done\n',
    'heading 4': 'x\n\n#### Done\n',
    'bul': 'x\n\n- Done\n',
    'num': 'x\n\n1. Done\n',
    'todo': 'x\n\n- [ ] Done\n',
    'quote': 'x\n\n> Done\n',
    'code': 'x\n\n```\nDone\n```\n',
    'mermaid': 'x\n\n```mermaid\ngraph TD\n  A[Start] --> B[End]Done\n```\n',
    'divider': 'x\n\n---\n\nDone\n',
  };
  for (const [query, expected] of Object.entries(inserted)) {
    test(`/${query} and Enter`, async () => {
      await open('x\n');
      await newLine('x');
      await type(`/${query}`);
      await press('Enter');
      await type('Done');
      const { text, sure } = await get();
      assert.equal(text.replace('***', '---').replace('* * *', '---'), expected);
      assert.equal(sure, true);
      assert.deepEqual(errors, []);
    });
  }

  test('a table, and the cursor is in its first cell', async () => {
    await open('x\n');
    await newLine('x');
    await type('/table');
    await press('Enter');
    await type('Name');
    await gives('x\n\n| Name |   |   |\n| ---- | - | - |\n|      |   |   |\n|      |   |   |\n');
  });

  test('the arrows go round, Tab takes the option, and the mouse too', async () => {
    await open('x\n');
    await newLine('x');
    await type('/head');
    await press('ArrowUp', 'ArrowUp', 'ArrowDown', 'Tab');
    await type('Four');
    await press('Enter');
    await type('/heading 2');
    await page.getByRole('option', { name: 'Heading 2' }).click();
    await type('Two');
    await gives('x\n\n#### Four\n\n## Two\n');
  });

  test('after a paragraph with text, the block goes after it, and one undo takes it away', async () => {
    await open('* a_b\n\nText *here* \nand more.\n\n+ c\n');
    await cursorAfter('Text');
    await type(' /div');
    await press('Enter');
    const { text, sure } = await get();
    assert.match(text, /^\* a_b\n\nText \*here\* \nand more\.\n\n(---|\*\*\*)\n\n\+ c\n$/);
    assert.equal(sure, true);
    await press('ControlOrMeta+z');
    assert.match((await get()).text, /and more\. ?\/div\n\n\+ c\n$/);
  });

  test('a slash in a word, in a path, in code, in a cell or in a heading opens nothing', async () => {
    await open('x\n\n`code`\n\n|a|\n|-|\n|1|\n\n# h\n\n```\nfence\n```\n');
    for (const [where, text] of [['x', 'and/or'], ['x', ' 1/2'], ['x', ' https://a'], ['1', ' /'], ['h', ' /']]) {
      await cursorAfter(new RegExp(`^${where}`));
      await type(text);
      assert.deepEqual(await options(), [], `${where} ${text}`);
    }
    await page.locator('.ProseMirror pre').click();
    await type(' /');
    assert.deepEqual(await options(), []);
    await cursorAfter(/^x/);
    await type(' /usr');
    assert.deepEqual(await options(), []);
    await type('/bin');
    assert.deepEqual(await options(), []);
  });

  test('a "/" that is there already opens nothing when the cursor goes to it', async () => {
    await open('x /\n\ny\n');
    await cursorAfter(/^y/);
    await cursorAfter(/^x/);
    assert.deepEqual(await options(), []);
  });

  test('in an item, a task list gives it a checkbox', async () => {
    await open('* a\n* b\n');
    await cursorAfter(/^b/);
    await type(' /task');
    await press('Enter');
    await gives('* a\n* [ ] b\n');
  });

  test('with no services, the menu has the blocks alone', async () => {
    await open('x\n', null);
    await newLine('x');
    await type('/');
    assert.deepEqual(await options(), ALL);
  });
});

describe('a section of the template', () => {
  test('the menu has the headings that the document does not have', async () => {
    await open('# title  OF it\n\nx\n');
    await newLine(/^x/);
    assert.equal((await log()).templates, 0);
    await type('/section');
    await page.waitForFunction(() => document.querySelectorAll('.kairos-suggest [role=option]').length === 3);
    assert.deepEqual(await options(), ['Context', 'Decision', 'Detail']);
    assert.equal((await log()).templates, 1);
  });

  test('its text goes in byte for byte', async () => {
    await open('* a_b\n\nx\n\n+ c\n');
    await newLine(/^x/);
    await type('/context');
    await page.getByRole('option', { name: 'Context' }).waitFor();
    await press('Enter');
    await gives('* a_b\n\nx\n\n## Context\n*Why  now?* Say_it.\n\n* one\n* two\n\n+ c\n');
  });

  test('also a table, also in an empty document', async () => {
    await open('');
    await page.locator('.ProseMirror').click();
    await type('/detail');
    await page.getByRole('option', { name: 'Detail' }).waitFor();
    await press('Enter');
    await gives('### Detail\n\n| a |b|\n|-|:-:|\n|1|2|');
  });

  test('a list has no section', async () => {
    await open('* x\n');
    await cursorAfter(/^x/);
    await type(' /sect');
    await page.waitForTimeout(100);
    assert.deepEqual(await options(), []);
  });
});

describe('"@"', () => {
  const answer = (change) => page.evaluate((next) => Object.assign(window.answer, next), change);
  const PEOPLE = [{ user_name: 'robin_x', display_name: 'Robin <b>' }, { user_name: 'sam', display_name: 'Sam' }];
  const RESULTS = {
    tasks: Array.from({ length: 9 }, (_, at) => ({ short_code: `DEMO-T-000${at}`, title: `Task ${at}` })),
    documents: [{ short_code: 'DEMO-D-0001', title: 'Robin writes' }],
  };

  test('no request before a character, one after a pause, 8 results', async () => {
    await open('x\n');
    await answer({ people: PEOPLE, results: RESULTS });
    await cursorAfter(/^x/);
    await type(' @');
    await page.waitForTimeout(300);
    assert.deepEqual((await log()).requests, []);
    await page.keyboard.type('rob', { delay: 40 });
    assert.deepEqual(await options(), ['Robin <b>']);
    await page.getByRole('option', { name: 'Robin writes' }).waitFor();
    assert.deepEqual((await log()).requests, [{ path: '/api/search', body: { q: 'rob', limit: 8 } }]);
    const shown = await page.getByRole('option').allTextContents();
    assert.equal(shown.length, 8);
    assert.deepEqual(shown.slice(0, 3), ['Person Robin <b> @robin_x', 'Document Robin writes DEMO-D-0001', 'Task Task 0 DEMO-T-0000']);
  });

  test('a new character cancels the request before it', async () => {
    await open('x\n');
    await answer({ results: RESULTS, wait: 400 });
    await cursorAfter(/^x/);
    await type(' @r');
    await page.waitForFunction(() => window.log.requests.length === 1);
    await type('o');
    await page.waitForFunction(() => window.log.requests.length === 2);
    assert.equal((await log()).aborted, 1);
  });

  test('a person gives the mention that the server reads', async () => {
    await open('* a_b\n\nAsk me.\n');
    await answer({ people: PEOPLE });
    await cursorAfter('Ask');
    await type(' @rob');
    await press('Enter');
    await type('please.');
    await gives('* a_b\n\nAsk me. @robin_x please.\n');
  });

  test('also in a new paragraph, in a new item and in a cell', async () => {
    await open('* a_b\n\n|a|b|\n|-|-|\n|1|2|\n\nx\n');
    await answer({ people: PEOPLE });
    await newLine(/^x/);
    await type('@rob');
    await press('Enter');
    await cursorAfter(/^1/);
    await type(' @rob');
    await press('Enter');
    await newLine(/^a_b/);
    await type('@rob');
    await press('Enter');
    await gives('* a_b\n* @robin_x\n\n|a|b|\n|-|-|\n|1 @robin_x|2|\n\nx\n\n@robin_x \n');
  });

  test('the space after a mention at the end of a text is no problem', async () => {
    await open('* a_b\n\nAsk me.\n\n_x_\n');
    await answer({ people: PEOPLE });
    await cursorAfter('Ask');
    await type(' @rob');
    await press('Enter');
    const { text, sure, reason } = await get();
    assert.equal(sure, true, reason);
    assert.match(text, /^\* a_b\n\nAsk me\. @robin_x ?\n\n_x_\n$/);
  });

  test('an item gives its short code', async () => {
    await open('See x.\n');
    await answer({ results: { documents: RESULTS.documents } });
    await cursorAfter('See');
    await type(' @writes');
    await page.getByRole('option').first().waitFor();
    await press('Enter');
    await type('now');
    await gives('See x. DEMO-D-0001 now\n');
  });

  test('an error is one line, and the text stays', async () => {
    await open('x\n');
    await answer({ fail: true });
    await cursorAfter(/^x/);
    await type(' @rob');
    await page.waitForFunction(() => /failed/.test(document.querySelector('.kairos-suggest').textContent));
    assert.deepEqual(await status(), ['The search failed. You can type the short code.']);
    await press('Escape');
    await gives('x @rob\n');
  });

  test('an address and code open nothing; a sentence closes the list', async () => {
    await open('x\n');
    await answer({ people: PEOPLE });
    await cursorAfter(/^x/);
    await type(' robin@example.com ');
    assert.deepEqual((await log()).requests, []);
    await type('@sam ');
    await type('and more');
    await page.waitForTimeout(300);
    assert.deepEqual(await options(), []);
    await press('Enter');
    await type('y');
    await gives('x robin@example.com @sam and more\n\ny\n');
  });

  test('the people can come late', async () => {
    await open('x\n');
    await answer({ people: null });
    await cursorAfter(/^x/);
    await type(' @sam');
    await page.waitForTimeout(400);
    await answer({ people: PEOPLE });
    await page.getByRole('option', { name: 'Sam' }).waitFor();
  });
});

describe('images', () => {
  const send = (kind, files) => page.evaluate(([name, list]) => {
    const data = new DataTransfer();
    for (const { name: file, size = 1 } of list) data.items.add(new File([new Uint8Array(size)], file, { type: 'image/png' }));
    const target = document.querySelector('.ProseMirror p');
    const { right, top } = target.getBoundingClientRect();
    const init = { bubbles: true, cancelable: true, clientX: right - 2, clientY: top + 4 };
    const event = name === 'paste'
      ? new ClipboardEvent('paste', { ...init, clipboardData: data })
      : new DragEvent('drop', { ...init, dataTransfer: data });
    return !target.dispatchEvent(event);
  }, [kind, files]);
  const settle = (name, how, value) => page.evaluate(([file, method, result]) => window.finish[file][method](result), [name, how, value]);
  const running = async () => (await log()).uploads.at(-1)?.running;

  test('a mark shows the place, and the text has no trace of it', async () => {
    await open('* a_b\n\nx_y\n');
    await cursorAfter('x_y');
    await type(' ');
    assert.equal(await send('paste', [{ name: 'one_a.png' }, { name: 'two.png' }]), true);
    assert.deepEqual(await page.locator('.kairos-upload').allTextContents(), ['Uploading one_a.png…', 'Uploading two.png…']);
    assert.equal(await running(), 2);
    await type('more');
    await gives('* a_b\n\nx_y more\n');
    await settle('one_a.png', 'resolve', '![one_a.png](/images/6f1c2f4e-58a0-4c6e-9d1f-0a8a3c1d2e3f)');
    await page.waitForFunction(() => window.finish['two.png']);
    await settle('two.png', 'resolve', '![two.png](/images/7f1c2f4e-58a0-4c6e-9d1f-0a8a3c1d2e3f)');
    await page.waitForFunction(() => window.log.uploads.at(-1).running === 0);
    assert.equal(await page.locator('.kairos-upload').count(), 0);
    assert.equal(await page.locator('.ProseMirror img[src^="/images/"]').count(), 2);
    const { text, sure } = await get();
    assert.equal(sure, true);
    assert.equal(text.replace(/\/images\/[0-9a-f-]+/g, 'U').replace('one\\_a', 'one_a'), '* a_b\n\nx_y more![one_a.png](U)![two.png](U)\n'.replace('more![', text.includes('more!') ? 'more![' : '!['));
  });

  test('a refused file leaves no trace, and the page gets the reason', async () => {
    await open('x\n');
    await cursorAfter(/^x/);
    assert.equal(await send('drop', [{ name: 'large.png', size: 512 * 1024 + 1 }, { name: 'bad.png' }]), true);
    await page.waitForFunction(() => window.finish?.['bad.png']);
    await settle('bad.png', 'reject', 'IMAGE_TYPE (422): no image');
    await page.waitForFunction(() => window.log.uploads.at(-1).running === 0);
    assert.deepEqual((await log()).uploads.flatMap(({ refused }) => refused), [
      'large.png: The image is larger than 512 KB. Make the image smaller, then add it again.',
      'bad.png: IMAGE_TYPE (422): no image',
    ]);
    assert.equal(await page.locator('.kairos-upload').count(), 0);
    await gives('x\n');
  });
});
