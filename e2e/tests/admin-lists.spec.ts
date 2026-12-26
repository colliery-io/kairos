// KAIROS-T-0864 — the admin lists of teams, templates and boards: one line
// for each entry, a filter box, and the actions in the "More" menu.
//
//   1. teams: a closed line reads no members; a click opens the team, a save
//      keeps it open, the filter finds it, and Delete asks;
//   2. boards: a click opens the page of the board, the filter finds a board
//      by its team, and Delete asks;
//   3. templates: the filter, and a closed line reads nothing;
//   4. no list, and no open entry, scrolls the page to the side at 390 px.
//
// The spec makes its own team, and deletes it in the page.

import { test, expect, type Page } from '@playwright/test';
import { openRow, rowAction } from '../helpers/admin';
import { mintToken } from '../helpers/auth';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
const RUN = Date.now().toString(36);

test('admin lists: teams, boards and templates are lines with a menu', async ({ page }) => {
  test.setTimeout(180_000);
  const token = await mintToken();
  const name = `Lists ${RUN}`;
  const slug = `lists-${RUN}`;
  const call = (method: string, path: string, body?: unknown) =>
    fetch(GUI + path, {
      method,
      headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  const made = await call('POST', '/api/teams', {
    name,
    slug,
    team_type: 'enabling',
    code_prefix: `L${RUN.slice(-6).toUpperCase()}`,
  });
  expect(made.ok, await made.clone().text()).toBeTruthy();
  const team = await made.json();
  const row = (text: string) =>
    page.locator('.kairos-row', { has: page.getByText(text, { exact: true }) });
  const noScroll = async (at: Page) => {
    await at.setViewportSize({ width: 390, height: 844 });
    expect(
      await at.evaluate(() => document.documentElement.scrollWidth - window.innerWidth),
    ).toBeLessThanOrEqual(0);
    await at.setViewportSize({ width: 1440, height: 900 });
  };

  try {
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

    await test.step('teams: open in place, save, filter', async () => {
      const reads: string[] = [];
      page.on('request', (req) => {
        if (req.url().includes('/members')) reads.push(req.url());
      });
      await page.goto('/admin/teams');
      const line = row(name);
      await expect(line).toBeVisible({ timeout: 30_000 });
      expect(reads.filter((url) => url.includes('/api/teams/'))).toEqual([]);
      await noScroll(page);
      await openRow(line);
      await expect(line.getByText('This team has no members. Add one below.')).toBeVisible();
      await expect(line.getByRole('link', { name: 'Delivery board settings' })).toHaveAttribute(
        'href',
        `/admin/boards/${team.delivery_board_id}`,
      );
      await line.getByRole('button', { name: 'Edit', exact: true }).click();
      await line.getByLabel('Name', { exact: true }).fill(`${name} Crew`);
      await line.getByRole('button', { name: 'Save', exact: true }).click();
      const renamed = row(`${name} Crew`);
      await expect(renamed.locator('.kairos-row__body')).toBeVisible();

      // A new member keeps the form and what is in it.
      await renamed.getByRole('button', { name: 'Edit', exact: true }).click();
      await renamed.getByLabel('Name', { exact: true }).fill('Not saved');
      await renamed.getByLabel('Add member').selectOption('alice@kairos.test');
      await renamed.getByRole('button', { name: 'Add', exact: true }).click();
      await expect(renamed.getByRole('button', { name: 'Remove', exact: true })).toBeVisible();
      await expect(renamed.getByLabel('Name', { exact: true })).toHaveValue('Not saved');
      await noScroll(page);

      const filter = page.getByLabel('Find a team by its name or its type');
      await filter.fill(`enabling ${slug}`);
      await expect(renamed).toBeVisible();
      await expect(page.locator('.kairos-row:visible')).toHaveCount(1);
      await filter.fill('no such team');
      await expect(page.getByText('Nothing agrees with the filter.')).toBeVisible();
    });

    await test.step('boards: a line opens the page of the board', async () => {
      await page.goto('/admin/boards');
      const filter = page.getByLabel('Find a board by its name, its level or its team');
      await expect(filter).toBeVisible({ timeout: 30_000 });
      await noScroll(page);
      // Only the team has the word Crew: the board kept its first name.
      await filter.fill(`crew ${RUN}`);
      await expect(page.locator('.kairos-row:visible')).toHaveCount(1);
      await page.locator('.kairos-row:visible .kairos-row__toggle').click();
      await expect(page).toHaveURL(new RegExp(`/admin/boards/${team.delivery_board_id}$`));
      await expect(page.locator('.cl-panel__title', { hasText: 'Columns' })).toBeVisible();
    });

    await test.step('boards: Delete asks, and Cancel deletes nothing', async () => {
      await page.goto('/admin/boards');
      const line = page.locator('.kairos-row').filter({ hasText: '· initiative' }).first();
      await (await rowAction(line, 'Delete')).click();
      const dialog = page.getByRole('dialog');
      await expect(dialog).toContainText('Delete the board');
      let deletes = 0;
      page.on('request', (req) => {
        if (req.method() === 'DELETE') deletes += 1;
      });
      await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
      await expect(dialog).toBeHidden();
      expect(deletes).toBe(0);
    });

    await test.step('templates: a closed line reads nothing, and the filter', async () => {
      const reads: string[] = [];
      page.on('request', (req) => {
        if (/\/api\/templates\/[^?]/.test(req.url())) reads.push(req.url());
      });
      await page.goto('/admin/templates');
      const lines = page.locator('.kairos-row:visible');
      await expect(lines.first()).toBeVisible({ timeout: 30_000 });
      await noScroll(page);
      expect(reads).toEqual([]);
      await openRow(lines.first());
      await expect(lines.first().getByLabel('Content (markdown)')).toBeVisible();
      await noScroll(page);
      await page.getByLabel('Find a template by its name').fill('no such template');
      await expect(lines).toHaveCount(0);
      await expect(page.getByText('Nothing agrees with the filter.')).toBeVisible();
    });

    await test.step('teams: Delete asks, then the team is gone', async () => {
      await page.goto('/admin/teams');
      const line = row(`${name} Crew`);
      await (await rowAction(line, 'Delete')).click();
      const dialog = page.getByRole('dialog', { name: `Delete the team ${name} Crew?` });
      await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
      await expect(dialog).toBeHidden();
      await expect(line).toBeVisible();
      await (await rowAction(line, 'Delete')).click();
      await dialog.getByRole('button', { name: 'Delete', exact: true }).click();
      await expect(page.getByText(`Kairos deleted the team "${name} Crew".`)).toBeVisible();
      await expect(line).toHaveCount(0);
    });
  } finally {
    await call('DELETE', `/api/teams/${team.id}`);
  }
});
