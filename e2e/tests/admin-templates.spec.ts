// KAIROS-T-0586 — Admin → Templates: the first content and the metadata
// fields of a new document.
//
//   1. Create template: a name, a slug, the starter content and a metadata
//      field (the seeded definition `priority`, default `high`); the page
//      lists it, and the server has each part;
//   2. a click on the line opens the form with the content and the field; a
//      refused save keeps the text; a new content and Remove field, then
//      Save template; the server has the change;
//   3. Delete asks; then the page and the server lose the template.
//
// The slug is new for each run. The spec deletes the template at the end
// if a step fails.

import { test, expect, type Page } from '@playwright/test';
import { openRow, rowAction } from '../helpers/admin';
import { mintToken } from '../helpers/auth';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
const RUN = Date.now().toString(36);

async function login(page: Page): Promise<void> {
  await page.goto('/');
  await page.waitForSelector('#login', { timeout: 30_000 });
  await page.fill('#login', 'alice@kairos.test');
  await page.fill('#password', 'alice-password');
  await page.click('#submit-login');
  await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
    timeout: 30_000,
  });
}

async function api(token: string, path: string): Promise<any> {
  const res = await fetch(GUI + path, { headers: { authorization: `Bearer ${token}` } });
  expect(res.ok, `GET ${path} -> ${res.status}`).toBeTruthy();
  return res.json();
}

async function templateOf(token: string, slug: string): Promise<any | undefined> {
  const list = await api(token, '/api/templates?limit=200');
  const found = (list.items as any[]).find((t) => t.slug === slug);
  return found ? api(token, `/api/templates/${found.id}`) : undefined;
}

const panel = (page: Page, title: string) =>
  page.locator('.cl-panel', { has: page.locator('.cl-panel__title', { hasText: title }) });

test('admin templates: create with a metadata field, edit, delete', async ({ page }) => {
  // Each page load compiles the wasm bundle of the app again.
  test.setTimeout(180_000);
  const token = await mintToken();
  const name = `E2E Review ${RUN}`;
  const slug = `e2e-review-${RUN}`;
  const notice = page.locator('.cl-alert', { hasText: 'Done' });
  const row = page
    .locator('.kairos-row', { has: page.getByText(slug, { exact: true }) });

  try {
    await test.step('login, open Templates, create the template', async () => {
      await login(page);
      await page.goto('/admin/templates');
      await page.getByRole('button', { name: 'New template', exact: true }).click();
      const form = panel(page, 'Create template');
      await expect(form).toBeVisible({ timeout: 30_000 });
      await form.getByLabel('Name').fill(name);
      await form.getByLabel('Slug').fill(slug);
      await form.getByLabel('Starter content (markdown)').fill('## Goal\n\n## Risks\n');
      await form.getByRole('button', { name: 'Add metadata field', exact: true }).click();
      await form.getByLabel('Definition').selectOption('priority');
      await form.getByLabel('Default (optional)').fill('high');
      await form.getByRole('button', { name: 'Create template', exact: true }).click();
      await expect(notice).toContainText(`Kairos made the template "${name}".`);
      await expect(row).toContainText(name);
      const made = await templateOf(token, slug);
      expect(made, 'the template').toBeTruthy();
      expect(made.name).toBe(name);
      expect(made.content).toBe('## Goal\n\n## Risks\n');
      expect(
        (made.metadata as any[]).map((m) => `${m.slug}=${m.default_value}`),
      ).toEqual(['priority=high']);
    });

    await test.step('the open line has the form; a refusal keeps the text; Save', async () => {
      await openRow(row);
      const content = row.getByLabel('Content (markdown)');
      await expect(content).toHaveValue('## Goal\n\n## Risks\n');
      await expect(row.getByLabel('Definition')).toHaveValue('priority');
      await content.fill('## Goal\n\n## Risks\n\n## Rollback\n');
      const slugInput = row.getByLabel('Slug');
      // The seeded template of the ADRs has this slug.
      await slugInput.fill('adr');
      const refused = page.waitForResponse(
        (res) => res.url().includes('/api/templates/') && res.request().method() !== 'GET',
      );
      await row.getByRole('button', { name: 'Save template', exact: true }).click();
      expect((await refused).ok(), 'the server refuses a slug that is taken').toBe(false);
      await expect(content).toHaveValue('## Goal\n\n## Risks\n\n## Rollback\n');
      await slugInput.fill(slug);
      await row.getByRole('button', { name: 'Remove field', exact: true }).click();
      await row.getByRole('button', { name: 'Save template', exact: true }).click();
      await expect(notice).toContainText(`Kairos changed the template "${name}".`);
      const changed = await templateOf(token, slug);
      expect(changed.content).toBe('## Goal\n\n## Risks\n\n## Rollback\n');
      expect(changed.metadata).toEqual([]);
    });

    await test.step('a slug that breaks the rule saves, with a warning', async () => {
      // KAIROS-T-0884: until 0.30.0 it is a warning, and then a refusal.
      const slugInput = row.getByLabel('Slug');
      await expect(slugInput).toHaveValue(slug);
      await expect(row.getByTestId('slug-rule')).toContainText('2 to 63 characters');
      await slugInput.fill(`Bad ${RUN}`);
      await row.getByRole('button', { name: 'Save template', exact: true }).click();
      const warning = page.locator('.cl-toast', { hasText: 'Kairos refuses it from 0.30.0.' });
      await expect(warning).toBeVisible();
      const renamed = page.locator('.kairos-row', {
        has: page.getByText(`Bad ${RUN}`, { exact: true }),
      });
      await expect(renamed.getByLabel('Slug')).toHaveValue(`Bad ${RUN}`);
      await renamed.getByLabel('Slug').fill(slug);
      await renamed.getByRole('button', { name: 'Save template', exact: true }).click();
      await expect(row.getByLabel('Slug')).toHaveValue(slug);
    });

    await test.step('Delete: the template is gone', async () => {
      await (await rowAction(row, 'Delete')).click();
      const dialog = page.getByRole('dialog', { name: `Delete the template ${name}?` });
      await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
      await expect(dialog).toBeHidden();
      expect(await templateOf(token, slug), 'Cancel deletes nothing').toBeTruthy();
      await (await rowAction(row, 'Delete')).click();
      await dialog.getByRole('button', { name: 'Delete', exact: true }).click();
      await expect(notice).toContainText(`Kairos deleted the template "${name}".`);
      await expect(row).toHaveCount(0);
      expect(await templateOf(token, slug)).toBeUndefined();
    });
  } finally {
    const left = (await api(token, '/api/templates?limit=200')).items.find(
      (t: any) => t.slug === slug || t.slug === `Bad ${RUN}`,
    );
    if (left) {
      await fetch(`${GUI}/api/templates/${left.id}`, {
        method: 'DELETE',
        headers: { authorization: `Bearer ${token}` },
      });
    }
  }
});
