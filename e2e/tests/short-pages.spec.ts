// KAIROS-T-0868 — the short admin pages, agent keys and the editor follow the
// rules of the design.
//
//   1. no panel of these pages has a caption, and a form shows on request;
//   2. the delete of a stream asks, and Cancel deletes nothing;
//   3. the removal of a person and "Make member" ask, and say what goes;
//   4. while a person edits an item, "Save" is the one filled button of the
//      header and the editor;
//   5. the archive warns of a cascade when something is below, and also when
//      the list of it does not load;
//   6. nothing scrolls to the side at 390 px.
//
// The spec makes a stream and a task of its own, and removes them. It
// removes no person.

import { test, expect } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createTask, loadBoard, tryArchiveTask } from '../helpers/api';
import { editItem, itemMoreItem } from '../helpers/shell';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
const RUN = Date.now().toString(36);

test('the short pages: no captions, forms on request, and deletes that ask', async ({ page }) => {
  test.setTimeout(180_000);
  const token = await mintToken();
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  const deletes: string[] = [];
  page.on('request', (req) => {
    if (req.method() === 'DELETE') deletes.push(req.url());
  });
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  const wide = () =>
    page.evaluate(() => {
      const box = document.querySelector('.kairos-page') as HTMLElement;
      return Math.max(
        document.documentElement.scrollWidth - window.innerWidth,
        box.scrollWidth - box.clientWidth,
      );
    });

  await test.step('login', async () => {
    await page.goto('/');
    await page.waitForSelector('#login', { timeout: 30_000 });
    await page.fill('#login', 'alice@kairos.test');
    await page.fill('#password', 'alice-password');
    await page.click('#submit-login');
    await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
      timeout: 30_000,
    });
  });

  await test.step('no captions, and each form opens on request', async () => {
    for (const [path, open, send] of [
      ['/agent-keys', 'New key', 'Make key'],
      ['/admin/streams', 'New stream', 'Create stream'],
      ['/admin/metadata', 'New definition', 'Create definition'],
      ['/admin/members', 'New member', 'Add member'],
      ['/admin/members', 'New service account', 'Make service account'],
      ['/admin/code-index', '', ''],
    ]) {
      await page.goto(path);
      await expect(page.locator('.cl-panel').last()).toBeVisible({ timeout: 30_000 });
      await expect(page.locator('.cl-panel__caption')).toHaveCount(0);
      if (!open) continue;
      await expect(button(open)).toBeVisible();
      await expect(button(send)).toBeHidden();
      await button(open).click();
      await expect(button(send)).toBeVisible();
    }
  });

  await test.step('the delete of a stream asks', async () => {
    const name = `Stream ${RUN}`;
    await page.goto('/admin/streams');
    await button('New stream').click();
    await page.getByLabel('Name', { exact: true }).fill(name);
    await page.getByLabel('Slug', { exact: true }).fill(`stream-${RUN}`);
    await button('Create stream').click();
    const row = page
      .locator('.cl-stack', { has: page.getByText(name, { exact: true }) })
      .last();
    await row.getByRole('button', { name: 'Delete', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: `Delete the stream ${name}?` });
    await expect(dialog).toContainText('The teams of the stream stay.');
    await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
    await expect(dialog).toBeHidden();
    expect(deletes).toEqual([]);
    await row.getByRole('button', { name: 'Delete', exact: true }).click();
    await dialog.getByRole('button', { name: 'Delete', exact: true }).click();
    await expect(page.getByText(`Kairos deleted the stream "${name}".`)).toBeVisible();
    expect(deletes).toHaveLength(1);
  });

  await test.step('the removal of a person asks, and says what goes', async () => {
    await page.goto('/admin/members');
    // The panel of the agent keys can name the person too.
    const row = page
      .locator('.cl-panel', { has: page.locator('.cl-panel__title', { hasText: /^Members$/ }) })
      .locator('.cl-stack', { has: page.getByText('bob@kairos.test') })
      .last();
    await row.getByRole('button', { name: 'Remove', exact: true }).click();
    const dialog = page.getByRole('dialog', { name: 'Remove bob@kairos.test?' });
    await expect(dialog).toContainText('Kairos revokes each agent key of the person.');
    await expect(dialog).toContainText('the claims of the person end');
    await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
    await expect(dialog).toBeHidden();
    expect(deletes).toHaveLength(1);
    await expect(row).toBeVisible();
    // alice is the only admin: the dialog asks before her role goes.
    await page.getByRole('button', { name: 'Make member', exact: true }).click();
    const demote = page.getByRole('dialog', { name: 'Make alice@kairos.test a member?' });
    await expect(demote).toContainText('must have one admin or more');
    await demote.getByRole('button', { name: 'Cancel', exact: true }).click();
    await expect(demote).toBeHidden();
    await expect(page.getByRole('button', { name: 'Make member', exact: true })).toBeVisible();
  });

  await test.step('the editor has one filled button', async () => {
    const board = await loadBoard(GUI, token, (b) => b.slug === 'platform-delivery');
    const task = await createTask(GUI, token, { title: `E2E short ${RUN}`, boardId: board.id });
    try {
      await page.goto(`/items/${task.short_code}`);
      const move = page.getByTestId('item-primary-move').getByRole('button').first();
      await expect(move).toBeVisible({ timeout: 30_000 });
      const colour = () => move.evaluate((el) => getComputedStyle(el).backgroundColor);
      const filled = await colour();
      await editItem(page);
      const save = page.locator('.kairos-editor').getByRole('button', { name: 'Save', exact: true });
      await expect(save).toBeVisible();
      const filledNow = page.locator(
        '.kairos-item__actions .cl-btn--filled:visible, .kairos-editor .cl-btn--filled:visible',
      );
      // The button also holds its hidden text "Saving…".
      await expect(filledNow).toHaveCount(1);
      await expect(filledNow).toContainText('Save');
      await expect.poll(colour).not.toBe(filled);
      await page.locator('.kairos-editor').getByRole('button', { name: 'Cancel', exact: true }).click();
      await expect.poll(colour).toBe(filled);
    } finally {
      await tryArchiveTask(GUI, token, task.short_code);
    }
  });

  await test.step('the archive warns of a cascade, also when the list fails', async () => {
    const warning = page.getByRole('dialog').getByText('This cascades');
    await page.goto('/items/DEMO-I-0001');
    await (await itemMoreItem(page, 'Archive')).click();
    await expect(page.getByRole('dialog').getByText('PLATFORM-T-0001')).toBeVisible();
    await expect(warning).toBeVisible();
    await page.route('**/cascade-preview', (route) =>
      route.fulfill({ status: 500, json: { error: { code: 'X', message: 'No answer.' } } }),
    );
    await page.reload();
    await (await itemMoreItem(page, 'Archive')).click();
    await expect(page.getByRole('dialog').getByText('No answer.')).toBeVisible();
    await expect(warning).toBeVisible();
    await page.keyboard.press('Escape');
    await page.unroute('**/cascade-preview');
    expect(deletes.filter((url) => url.includes('/api/initiatives/'))).toEqual([]);
  });

  await test.step('390 px: nothing scrolls to the side', async () => {
    await page.setViewportSize({ width: 390, height: 844 });
    for (const path of ['/agent-keys', '/admin/streams', '/admin/metadata', '/admin/members']) {
      await page.goto(path);
      await expect(page.locator('.cl-panel').last()).toBeVisible({ timeout: 30_000 });
      await expect.poll(wide, { message: path }).toBeLessThanOrEqual(0);
    }
  });
  expect(errors).toEqual([]);
});
