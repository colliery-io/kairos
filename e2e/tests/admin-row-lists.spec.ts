// KAIROS-T-0888 — the admin lists of streams, metadata definitions and
// members: one line for each entry, a filter box, and the actions in the
// "More" menu.
//
//   1. streams: a closed line reads no teams; a click opens the stream, a
//      save keeps it open, a new team keeps the text of the form, a refused
//      save keeps it too, and the filter finds the stream;
//   2. metadata: a click opens the form, and the filter finds a definition by
//      one of its values;
//   3. members: the filter; the line is a link; an admin has a menu, and
//      "Make admin" does not ask;
//   4. a person who is not an admin sees the members with no menu;
//   5. no list, and no open entry, scrolls the page to the side at 390 px.
//
// The spec makes a stream of its own and deletes it. carol is a member again
// at the end.

import { test, expect, type Page } from '@playwright/test';
import { openRow, rowAction } from '../helpers/admin';
import { mintToken } from '../helpers/auth';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
const RUN = Date.now().toString(36);

async function login(page: Page, email = 'alice@kairos.test', password = 'alice-password') {
  await page.goto('/');
  await page.waitForSelector('#login', { timeout: 30_000 });
  await page.fill('#login', email);
  await page.fill('#password', password);
  await page.click('#submit-login');
  await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
    timeout: 30_000,
  });
}

async function noScroll(page: Page): Promise<void> {
  await page.setViewportSize({ width: 390, height: 844 });
  const wide = () =>
    page.evaluate(() => {
      const box = document.querySelector('.kairos-page') as HTMLElement;
      return Math.max(
        document.documentElement.scrollWidth - window.innerWidth,
        box.scrollWidth - box.clientWidth,
      );
    });
  await expect.poll(wide).toBeLessThanOrEqual(0);
  await page.setViewportSize({ width: 1440, height: 900 });
}

const row = (page: Page, text: string) =>
  page.locator('.kairos-row', { has: page.getByText(text, { exact: true }) });

test('admin lists: streams, metadata and members are lines with a menu', async ({ page }) => {
  test.setTimeout(180_000);
  const token = await mintToken();
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  const name = `Lists ${RUN}`;
  const call = async (method: string, path: string, body?: unknown) => {
    const res = await fetch(GUI + path, {
      method,
      headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await res.text();
    expect(res.ok, `${method} ${path}: ${text}`).toBeTruthy();
    return text ? JSON.parse(text) : null;
  };
  const stream = await call('POST', '/api/delivery-streams', {
    name,
    slug: `lists-${RUN}`,
    description: 'A stream of the list spec',
  });
  const carol = (await call('GET', '/api/members?limit=200')).items.find(
    (m: any) => m.email === 'carol@kairos.test',
  );

  try {
    await test.step('streams: open in place, save, teams, a refusal, filter', async () => {
      const reads: string[] = [];
      page.on('request', (req) => {
        if (/\/api\/delivery-streams\/[^?]+\/teams/.test(req.url())) reads.push(req.url());
      });
      await login(page);
      await page.goto('/admin/streams');
      const line = row(page, name);
      await expect(line).toBeVisible({ timeout: 30_000 });
      await expect(line).toContainText('A stream of the list spec');
      expect(reads).toEqual([]);
      await noScroll(page);
      await openRow(line);
      await expect(line.getByText('This stream has no teams. Add one below.')).toBeVisible();
      await line.getByRole('button', { name: 'Edit', exact: true }).click();
      await line.getByLabel('Name', { exact: true }).fill(`${name} Flow`);
      await line.getByRole('button', { name: 'Save', exact: true }).click();
      const renamed = row(page, `${name} Flow`);
      await expect(renamed.locator('.kairos-row__body')).toBeVisible();

      // A new team keeps the form and what is in it.
      await renamed.getByRole('button', { name: 'Edit', exact: true }).click();
      await renamed.getByLabel('Name', { exact: true }).fill('Not saved');
      await renamed.getByLabel('Add team').selectOption('platform');
      await renamed.getByRole('button', { name: 'Add', exact: true }).click();
      await expect(renamed.getByRole('button', { name: 'Remove', exact: true })).toBeVisible();
      await expect(renamed.getByLabel('Name', { exact: true })).toHaveValue('Not saved');
      // A closed line keeps it as well.
      await renamed.locator('.kairos-row__toggle').click();
      await expect(renamed.locator('.kairos-row__body')).toBeHidden();
      await openRow(renamed);
      await expect(renamed.getByLabel('Name', { exact: true })).toHaveValue('Not saved');
      // So does a save that the server refuses.
      await renamed.getByLabel('Slug', { exact: true }).fill('9lives');
      await renamed.getByRole('button', { name: 'Save', exact: true }).click();
      await expect(renamed.locator('.cl-field__error')).toBeVisible();
      await expect(renamed.getByLabel('Name', { exact: true })).toHaveValue('Not saved');
      await noScroll(page);

      const filter = page.getByLabel('Find a stream by its name or its description');
      await filter.fill(`flow ${RUN}`);
      await expect(page.locator('.kairos-row:visible')).toHaveCount(1);
      await filter.fill('no such stream');
      await expect(page.getByText('Nothing agrees with the filter.')).toBeVisible();
    });

    await test.step('metadata: a click opens the form, and the filter reads the values', async () => {
      await page.goto('/admin/metadata');
      const lines = page.locator('.kairos-row:visible');
      await expect(lines.first()).toBeVisible({ timeout: 30_000 });
      await expect(page.getByRole('button', { name: 'Delete', exact: true })).toHaveCount(0);
      await noScroll(page);
      const list = (await call('GET', '/api/metadata-definitions?limit=200')).items;
      const one = list.find((d: any) => d.field_type === 'enum');
      await page
        .getByLabel('Find a definition by its name, its type or a value')
        .fill(`${one.slug} ${one.enum_options[0]}`);
      const line = row(page, one.name);
      await expect(line).toBeVisible();
      await openRow(line);
      await expect(line.getByLabel('Slug', { exact: true })).toHaveValue(one.slug);
      await expect(line.getByRole('button', { name: 'Save', exact: true })).toBeVisible();
      await noScroll(page);
      // The slug of another definition: the server refuses it, and the form
      // keeps the text.
      const other = list.find((d: any) => d.id !== one.id);
      await line.getByLabel('Name', { exact: true }).fill('Not saved');
      await line.getByLabel('Slug', { exact: true }).fill(other.slug);
      await line.getByRole('button', { name: 'Save', exact: true }).click();
      await expect(page.locator('.cl-alert[role="alert"]').first()).toBeVisible();
      await expect(line.getByLabel('Name', { exact: true })).toHaveValue('Not saved');
      await expect(line.getByLabel('Slug', { exact: true })).toHaveValue(other.slug);
    });

    await test.step('members: a link, a menu, and "Make admin" does not ask', async () => {
      await page.goto('/admin/members');
      const line = row(page, 'carol@kairos.test');
      await expect(line).toBeVisible({ timeout: 30_000 });
      await expect(line.getByRole('link')).toHaveAttribute('href', `/admin/members/${carol.user_id}`);
      await noScroll(page);
      await (await rowAction(line, 'Make admin')).click();
      await expect(page.getByText('The role of carol@kairos.test is admin.')).toBeVisible();
      await expect(line.locator('.kairos-row__facts')).toHaveText('admin');
      await (await rowAction(line, 'Make member')).click();
      const dialog = page.getByRole('dialog', { name: 'Make carol@kairos.test a member?' });
      await dialog.getByRole('button', { name: 'Make member', exact: true }).click();
      await expect(line.locator('.kairos-row__facts')).toHaveText('member');
      await page.getByLabel('Find a person by name, email or role').fill('carol member');
      await expect(page.locator('.kairos-row:visible')).toHaveCount(1);
    });
  } finally {
    try {
      await call('PATCH', `/api/members/${carol.user_id}`, { role: 'member' });
    } finally {
      await call('DELETE', `/api/delivery-streams/${stream.id}`);
    }
  }
  expect(errors).toEqual([]);
});

test('admin members: a person who is not an admin has no menu', async ({ page }) => {
  await login(page, 'bob@kairos.test', 'bob-password');
  // The page is open to a holder of administer_members. Give bob that answer:
  // the server still refuses his writes.
  await page.route('**/api/whoami', async (route) => {
    const response = await route.fetch();
    const me = await response.json();
    expect(me.organization.role).toBe('member');
    me.capabilities = [
      {
        board_id: '00000000-0000-7000-8000-000000000001',
        board_slug: 'platform-delivery',
        grants: ['administer_members'],
      },
    ];
    await route.fulfill({ response, json: me });
  });
  await page.goto('/admin/members');
  const line = row(page, 'alice@kairos.test');
  await expect(line).toBeVisible({ timeout: 30_000 });
  await expect(line.getByRole('link')).toBeVisible();
  await expect(page.locator('.kairos-row button[aria-haspopup="menu"]')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'New member', exact: true })).toHaveCount(0);
});
