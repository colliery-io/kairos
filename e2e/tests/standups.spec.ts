// KAIROS-T-0839 — the Stand-ups page is the one place that starts a
// stand-up, and For me has no stand-up section.
//
//   1. the nav entry "Stand-ups" opens the page; each team of the person
//      has a row with Start;
//   2. "New group" opens a dialog; the new group opens on its page with
//      the edit form;
//   3. the page of a group shows no edit form until "Edit group";
//   4. the group has a row with Start, and a menu with Edit and Delete;
//   5. Delete asks first, then the row goes;
//   6. For me has no stand-up section.
//
// The group is new for each run (a timestamped name), so a retry starts
// clean.

import { test, expect, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';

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

async function groupsNamed(token: string, name: string): Promise<any[]> {
  const res = await fetch(`${GUI}/api/standup-groups`, {
    headers: { authorization: `Bearer ${token}` },
  });
  if (!res.ok) throw new Error(`GET /api/standup-groups -> ${res.status}`);
  const list = await res.json();
  return list.items.filter((group: any) => group.name === name);
}

const row = (page: Page, name: string) =>
  page.locator(`[data-testid="standup-group-row"][data-group="${name}"]`);
const editForm = (page: Page) => page.locator('[data-testid="standup-group-edit"]');

test('the Stand-ups page starts a stand-up and holds the groups', async ({ page }) => {
  const token = await mintToken();
  const name = `E2E crew ${Date.now()}`;

  try {
    await login(page);

    await test.step('the nav entry opens the page; each team has a row with Start', async () => {
      await page
        .locator('.cl-appshell__navbar')
        .getByRole('link', { name: 'Stand-ups', exact: true })
        .click();
      await expect(page).toHaveURL(/\/standups$/);
      const team = page.locator('[data-testid="standups-team"]').first();
      await expect(team).toBeVisible({ timeout: 30_000 });
      const slug = await team.getAttribute('data-team');
      await expect(team.getByRole('link', { name: 'Start', exact: true })).toHaveAttribute(
        'href',
        `/teams/${slug}/standup`,
      );
    });

    await test.step('New group opens a dialog; the group opens with its edit form', async () => {
      await page.locator('[data-testid="standup-new-group"] button').click();
      const modal = page.locator('.cl-modal');
      await expect(modal.locator('.cl-modal__title')).toHaveText('New group');
      // A name is necessary.
      await modal.getByRole('button', { name: 'Make group', exact: true }).click();
      await expect(modal).toBeVisible();
      await modal.getByLabel('Name of the group').fill(name);
      await modal.getByRole('button', { name: 'Make group', exact: true }).click();
      await expect(page).toHaveURL(/\/standup-groups\/[^/?]+\?edit=1$/, { timeout: 30_000 });
      await expect(editForm(page)).toBeVisible({ timeout: 30_000 });
    });

    const [group] = await groupsNamed(token, name);
    expect(group).toBeTruthy();

    await test.step('the page of a group shows no edit form until Edit group', async () => {
      await page.goto(`/standup-groups/${group.id}`);
      await expect(page.locator('[data-testid="standup-group"]')).toBeVisible({ timeout: 30_000 });
      await expect(editForm(page)).toHaveCount(0);
      await page.locator('[data-testid="standup-group-edit-open"] button').click();
      await expect(editForm(page)).toBeVisible();
    });

    await test.step('the group has a row with Start and a menu with Edit and Delete', async () => {
      await page.goto('/standups');
      await expect(row(page, name)).toBeVisible({ timeout: 30_000 });
      await expect(
        row(page, name).locator('[data-testid="standup-group-link"] a'),
      ).toHaveAttribute('href', `/standup-groups/${group.id}`);
      await row(page, name).locator('[data-testid="standup-group-menu"] button[aria-haspopup="menu"]').click();
      const menu = row(page, name).locator('[role="menu"]');
      await expect(menu.getByRole('menuitem', { name: 'Edit', exact: true })).toHaveAttribute(
        'href',
        `/standup-groups/${group.id}?edit=1`,
      );
      await expect(menu.getByRole('menuitem', { name: 'Delete', exact: true })).toBeVisible();
    });

    await test.step('Delete asks first, then the row goes', async () => {
      await row(page, name).getByRole('menuitem', { name: 'Delete', exact: true }).click();
      const dialog = page.locator('.cl-modal');
      await expect(dialog).toContainText(`Delete the group ${name}?`);
      await dialog.getByRole('button', { name: 'Delete', exact: true }).click();
      await expect(row(page, name)).toHaveCount(0, { timeout: 30_000 });
      expect(await groupsNamed(token, name)).toHaveLength(0);
    });

    await test.step('For me has no stand-up section', async () => {
      await page.goto('/');
      await expect(page.locator('[data-testid="for-me"]')).toBeVisible({ timeout: 30_000 });
      await expect(page.locator('[data-testid="standup-groups"]')).toHaveCount(0);
    });
  } finally {
    for (const group of await groupsNamed(token, name)) {
      await fetch(`${GUI}/api/standup-groups/${group.id}`, {
        method: 'DELETE',
        headers: { authorization: `Bearer ${token}` },
      });
    }
  }
});
