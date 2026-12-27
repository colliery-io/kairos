// KAIROS-T-0863 — the admin repositories page is a list of lines.
//
//   1. each repository is one closed line, and a closed line reads nothing:
//      no request for an import, a document or an index;
//   2. the filter finds a repository by its name and by its team;
//   3. a click opens the repository in place; a save keeps it open, also when
//      the save changes the slug, and keeps the filter;
//   4. a save that the server refuses after the row closed opens the row
//      again, with the text, and a person who leaves during an import breaks
//      nothing;
//   5. "Delete" is in the menu. It asks first, and Cancel deletes nothing.

import { test, expect } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createRepository } from '../helpers/api';
import { openRow, rowAction } from '../helpers/admin';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';

test('admin repositories: closed lines, a filter, open in place, and a delete that asks', async ({ page }) => {
  const alice = await mintToken();
  const run = Date.now().toString(36);
  const one = `rows-one-${run}`;
  const two = `rows-two-${run}`;
  const renamed = `rows-new-${run}`;
  await createRepository(GUI, alice, { slug: one, repoFullName: `acme/${one}`, team: 'platform' });
  await createRepository(GUI, alice, { slug: two, repoFullName: `acme/${two}`, team: 'web' });
  const row = (slug: string) => page.locator(`[data-repo="${slug}"]`).first();

  try {
    await page.goto('/');
    await page.waitForSelector('#login', { timeout: 30_000 });
    await page.fill('#login', 'alice@kairos.test');
    await page.fill('#password', 'alice-password');
    await page.click('#submit-login');
    await expect(page.locator('.kairos-nav__section')).toBeVisible({ timeout: 30_000 });

    const reads: string[] = [];
    page.on('request', (req) => {
      const path = new URL(req.url()).pathname;
      if (/^\/api\/repositories\/[^/]+/.test(path)) reads.push(path);
    });

    await test.step('each repository is a closed line that reads nothing', async () => {
      await page.goto('/admin/repositories');
      await expect(row(one)).toBeVisible({ timeout: 30_000 });
      await expect(row(one)).toContainText(`github · acme/${one} · owner: platform`);
      await expect(row(one)).toContainText('0 open · no webhooks · index on');
      await expect(page.locator('.kairos-row__body')).toHaveCount(0);
      await expect(page.locator('.cl-panel__caption')).toHaveCount(0);
      const box = await row(one).boundingBox();
      expect(box!.height).toBeLessThan(60);
      expect(reads).toEqual([]);
    });

    const filter = page.getByLabel('Find a repository by its name or its team');
    await test.step('the filter finds by name and by team', async () => {
      await filter.fill(`WEB ${run}`);
      await expect(row(two)).toBeVisible();
      await expect(row(one)).toBeHidden();
      await filter.fill(`rows ${run}`);
      await expect(row(one)).toBeVisible();
      await expect(row('payments-api')).toBeHidden();
      await filter.fill('no such repository');
      await expect(page.getByText('Nothing agrees with the filter.')).toBeVisible();
      await filter.fill(`rows ${run}`);
      await expect(page.getByText('Nothing agrees with the filter.')).toHaveCount(0);
    });

    await test.step('a save keeps the row open and the filter', async () => {
      await openRow(row(one));
      await row(one).getByRole('button', { name: 'Edit', exact: true }).click();
      await row(one).getByLabel('Slug', { exact: true }).fill(renamed);
      await row(one).getByRole('button', { name: 'Save', exact: true }).click();
      await expect(row(renamed)).toBeVisible({ timeout: 10_000 });
      await expect(row(renamed).locator('.kairos-row__body')).toBeVisible();
      await expect(filter).toHaveValue(`rows ${run}`);
      await expect(row(two).locator('.kairos-row__body')).toHaveCount(0);
    });

    await test.step('a refusal after the row closed opens it again, with the text', async () => {
      const target = row(renamed);
      await target.getByRole('button', { name: 'Edit', exact: true }).click();
      await target.getByLabel('Slug', { exact: true }).fill('under_score');
      let go = () => {};
      const wait = new Promise<void>((resolve) => (go = resolve));
      await page.route(`**/api/repositories/${renamed}`, async (route) => {
        await wait;
        await route.continue();
      });
      await target.getByRole('button', { name: 'Save', exact: true }).click();
      await target.locator('.kairos-row__toggle').click();
      await expect(target.locator('.kairos-row__body')).toBeHidden();
      go();
      await expect(target.getByText('The repository slug "under_score" is not correct.')).toBeVisible();
      await expect(target.getByLabel('Slug', { exact: true })).toHaveValue('under_score');
      await page.unroute(`**/api/repositories/${renamed}`);
    });

    await test.step('a person who leaves during an import breaks nothing', async () => {
      const errors: string[] = [];
      page.on('pageerror', (error) => errors.push(error.message));
      let go = () => {};
      const wait = new Promise<void>((resolve) => (go = resolve));
      await page.route('**/import-issues*', async (route) => {
        await wait;
        await route.continue();
      });
      await (await rowAction(row(renamed), 'Import open issues')).click();
      await page.locator('.cl-appshell__navbar').getByRole('link', { name: 'For me' }).click();
      await expect(page).toHaveURL(/\/$/);
      go();
      await page.locator('[data-testid="notification-bell"]').getByRole('button').click();
      await expect(page.locator('[data-testid="notification-drawer"]')).toBeVisible();
      expect(errors).toEqual([]);
      await page.unroute('**/import-issues*');
      await page.goto('/admin/repositories');
    });

    await test.step('Delete asks, and Cancel deletes nothing', async () => {
      await (await rowAction(row(two), 'Delete')).click();
      const dialog = page.getByRole('dialog', { name: `Delete the repository ${two}?` });
      await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
      await expect(dialog).toBeHidden();
      await expect(row(two)).toBeVisible();
      await (await rowAction(row(two), 'Delete')).click();
      await dialog.getByRole('button', { name: 'Delete', exact: true }).click();
      await expect(page.getByText(`Kairos deleted the repository "${two}".`)).toBeVisible();
      await expect(row(two)).toHaveCount(0);
    });
  } finally {
    for (const slug of [one, renamed, two]) {
      await fetch(`${GUI}/api/repositories/${slug}`, {
        method: 'DELETE',
        headers: { authorization: `Bearer ${alice}` },
      });
    }
  }
});
