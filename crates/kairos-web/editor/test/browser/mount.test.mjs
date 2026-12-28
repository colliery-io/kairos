// The interface of the bundle, with the keys that a person uses.

import assert from 'node:assert/strict';
import { after, before, beforeEach, describe, test } from 'node:test';

import { openPage } from './chromium.mjs';

const TEXT = 'First_one is soft\nwrapped.\n\n* one\n* two\n\n|a|b|\n|-|-|\n|1|2|\n\nLast.';

describe('mount', () => {
  let page;
  let errors;
  let close;
  before(async () => {
    ({ page, errors, close } = await openPage('src/index.js', 'KairosEditor'));
  });
  after(() => close());
  beforeEach(async () => {
    await page.evaluate(async (markdown) => {
      await window.handle?.destroy();
      window.changes = [];
      window.handle = await KairosEditor.mount(document.getElementById('editor'), {
        markdown, label: 'Content', onChange: (result) => window.changes.push(result),
      });
    }, TEXT);
  });

  const get = () => page.evaluate(() => window.handle.get());
  const changes = () => page.evaluate(() => window.changes);
  /** Click on a block, and go to the end of its last line. */
  async function putCursorAt(text) {
    await page.locator('.ProseMirror p', { hasText: text }).first().click();
    // ProseMirror reads the new selection a moment after the click.
    await page.waitForTimeout(50);
    await page.keyboard.press('End');
  }
  const gives = async (text) => assert.deepEqual(await get(), { text, sure: true });

  test('gives the stored text when nobody typed', async () => {
    await gives(TEXT);
    await page.waitForTimeout(400);
    assert.deepEqual(await changes(), []);
    assert.equal(await page.getByRole('textbox', { name: 'Content' }).count(), 1);
  });

  test('gives only the change after typing, and tells onChange', async () => {
    await putCursorAt('wrapped');
    await page.keyboard.type(' now');
    const text = TEXT.replace('wrapped.', 'wrapped. now');
    await gives(text);
    await page.waitForFunction(() => window.changes.length > 0);
    assert.deepEqual((await changes()).at(-1), { text, sure: true });
  });

  test('Enter makes an item, and undo takes it away', async () => {
    await putCursorAt('two');
    await page.keyboard.press('Enter');
    await page.keyboard.type('three');
    await gives(TEXT.replace('* two', '* two\n* three'));
    for (let step = 0; step < 4; step++) await page.keyboard.press('ControlOrMeta+z');
    await gives(TEXT);
  });

  test('Enter two times leaves the list, with no tag in the text', async () => {
    await putCursorAt('two');
    await page.keyboard.press('Enter');
    await page.keyboard.press('Enter');
    assert.ok(!(await get()).text.includes('<br'));
    await page.keyboard.type('out');
    await gives(TEXT.replace('* two', '* two\n\nout'));
  });

  test('typing in a cell leaves the other cells', async () => {
    await putCursorAt(/^1$/);
    await page.keyboard.type('0');
    await gives(TEXT.replace('|1|', '|10|'));
  });

  test('the first click in a cell puts the cursor in its text', async () => {
    await putCursorAt('Last');
    const cell = page.locator('.ProseMirror td p', { hasText: /^1$/ });
    const { width, height } = await cell.boundingBox();
    await cell.click({ position: { x: width - 1, y: height / 2 } });
    // The table would select the cell a moment after the click.
    await page.waitForTimeout(100);
    await page.keyboard.type('0');
    await gives(TEXT.replace('|1|', '|10|'));
  });

  test('Tab leaves the editor', async () => {
    await putCursorAt('Last');
    await page.keyboard.press('Tab');
    assert.equal(await page.evaluate(() => !!document.activeElement.closest('.ProseMirror')), false);
  });

  test('set after a save keeps the cursor and the undo steps', async () => {
    await putCursorAt('Last');
    await page.keyboard.type('X');
    const { text } = await get();
    await page.evaluate((saved) => window.handle.set(saved), text);
    await gives(text);
    await page.keyboard.type('Y');
    await gives(text.replace('Last.X', 'Last.XY'));
    for (let step = 0; step < 3; step++) await page.keyboard.press('ControlOrMeta+z');
    await gives(TEXT);
  });

  test('set takes a new version, and does not call onChange', async () => {
    await page.evaluate(() => window.handle.set('_other_\n\n+ x\n'));
    await gives('_other_\n\n+ x\n');
    await page.waitForTimeout(400);
    assert.deepEqual(await changes(), []);
  });

  test('says when it is not sure', async () => {
    await page.evaluate(() => window.handle.set('- a\n\nmiddle\n\n- b\n'));
    await putCursorAt('middle');
    for (let count = 0; count < 'middle'.length; count++) await page.keyboard.press('Backspace');
    const { text, sure, reason } = await get();
    assert.equal(sure, false);
    assert.ok(reason);
    assert.equal(text, '- a\n\n* b\n');
  });

  test('setReadonly stops and starts the typing', async () => {
    await page.evaluate(() => window.handle.setReadonly(true));
    assert.equal(await page.locator('.ProseMirror').getAttribute('contenteditable'), 'false');
    await page.evaluate(() => window.handle.setReadonly(false));
    assert.equal(await page.locator('.ProseMirror').getAttribute('contenteditable'), 'true');
  });

  test('destroy leaves nothing in the element', async () => {
    await page.evaluate(async () => {
      await window.handle.destroy();
      window.handle = null;
    });
    assert.equal(await page.locator('#editor').evaluate((element) => element.childElementCount), 0);
  });

  test('two editors, and no error in the page', async () => {
    await page.evaluate(async () => {
      const second = document.body.appendChild(document.createElement('div'));
      const other = await KairosEditor.mount(second, { markdown: '+ x', readonly: true });
      window.second = other.get();
      await other.destroy();
      second.remove();
    });
    assert.deepEqual(await page.evaluate(() => window.second), { text: '+ x', sure: true });
    await gives(TEXT);
    assert.deepEqual(errors, []);
  });
});
