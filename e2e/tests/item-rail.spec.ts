// KAIROS-T-0837 — the rail of the item page is a list of facts, then one
// closed section for each thing that the person can change.
//
// The other specs keep the sections open (playwright.config.ts gives them
// the setting "Item panels: always open"). This spec runs with no stored
// setting, as a new person does:
//   1. the facts show the board, the column and the lane of a task;
//   2. each section is closed, and the rail shows no input;
//   3. a click on a section opens it in place, and a second click closes it;
//   4. a click on a fact opens the section that changes it;
//   5. the setting of the user menu opens each section on the next load.

import { test, expect, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createTask, loadBoard } from '../helpers/api';
import { openUserMenu } from '../helpers/shell';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
const BOARD = 'platform-delivery';

// No stored setting: the panels are closed until a person opens one.
test.use({ storageState: { cookies: [], origins: [] } });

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

const rail = (page: Page) => page.locator('[data-testid="item-rail"]');
const section = (page: Page, key: string) => rail(page).locator(`[data-rail="${key}"]`);
const fact = (page: Page, label: string) =>
  page.locator(`[data-testid="item-facts"] [data-fact="${label}"]`);

test('the rail of a task is a list of facts and closed sections', async ({ page }) => {
  const token = await mintToken();
  const board = await loadBoard(GUI, token, (b) => b.slug === BOARD);
  const task = await createTask(GUI, token, {
    title: `Rail e2e ${Date.now()}`,
    boardId: board.id,
    content: 'The content.',
  });
  const code: string = task.short_code;

  try {
    await login(page);
    await page.goto(`/items/${code}`);

    await test.step('the facts show the board, the column and the lane', async () => {
      await expect(fact(page, 'Board')).toContainText(`/ ${board.entryColumnName}`, { timeout: 30_000 });
      await expect(fact(page, 'Lane')).toContainText('planned');
      // A task with no claim and no state has no row for them.
      await expect(fact(page, 'Claim')).toHaveCount(0);
      await expect(fact(page, 'Next step')).toHaveCount(0);
    });

    await test.step('each section is closed, and the rail shows no input', async () => {
      for (const key of ['board', 'claim', 'watch', 'related', 'relationships', 'metadata', 'references']) {
        await expect(section(page, key)).toHaveAttribute('data-open', 'false');
      }
      const shown = await rail(page)
        .locator('input, select, textarea')
        .evaluateAll((nodes) => nodes.filter((node) => (node as HTMLElement).offsetParent !== null).length);
      expect(shown, 'no input shows in the rail').toBe(0);
    });

    await test.step('a section opens in place and closes again', async () => {
      const metadata = section(page, 'metadata');
      await metadata.locator('[data-testid="rail-toggle"]').click();
      await expect(metadata).toHaveAttribute('data-open', 'true');
      await expect(metadata.locator('.cl-panel__title', { hasText: 'Metadata' })).toBeVisible();
      await metadata.locator('[data-testid="rail-toggle"]').click();
      await expect(metadata).toHaveAttribute('data-open', 'false');
      await expect(metadata.locator('.cl-panel__title')).toBeHidden();
    });

    await test.step('a click on a fact opens the section that changes it', async () => {
      await fact(page, 'Lane').getByRole('button').click();
      await expect(section(page, 'board')).toHaveAttribute('data-open', 'true');
      await expect(section(page, 'board').getByRole('button', { name: 'Set lane' })).toBeVisible();
    });

    await test.step('the setting of the user menu opens each section on the next load', async () => {
      await openUserMenu(page);
      await page.locator('[data-testid="item-panels-setting"] select').selectOption('open');
      await page.reload();
      await expect(section(page, 'watch')).toHaveAttribute('data-open', 'true', { timeout: 30_000 });
      await expect(section(page, 'metadata')).toHaveAttribute('data-open', 'true');
    });
  } finally {
    await fetch(`${GUI}/api/tasks/${code}`, {
      method: 'DELETE',
      headers: { authorization: `Bearer ${token}` },
    });
  }
});
