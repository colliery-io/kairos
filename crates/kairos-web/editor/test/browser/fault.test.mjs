// KAIROS-T-0904: an editor that cannot give its text says so. With silence,
// the page takes its last text for the text of the person.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { openPage } from './chromium.mjs';

test('a read that fails reaches the page', async (context) => {
  const { page, close } = await openPage('test/browser/page.js', 'TestEditor');
  context.after(close);
  const { changes, thrown } = await page.evaluate(() => TestEditor.typeWithFault('a\n'));
  assert.equal(thrown, 'a fault');
  assert.equal(changes.length, 1);
  assert.equal(changes[0].text, undefined);
  assert.equal(changes[0].sure, false);
});
