// GitHub issue 457 — easier reading:
//
//   1. the nav and the rail of an item page fold away, by button and by key,
//      and the choice is there after a reload;
//   2. "Read" shows the title and the content only, with zoom, at a link of
//      its own, and Esc closes it;
//   3. a click on a diagram shows it large, and Esc closes only that.
//
// The task is new for each run (timestamped title), so a retry starts clean.

import { test, expect } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createTask, loadBoard } from '../helpers/api';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';

const CONTENT = `## Plan

The first line of a long document. Type a [ or a ] here and nothing folds.

\`\`\`mermaid
flowchart LR
  A[Write] --> B[Read] --> C[Decide]
\`\`\`
`;

test('the sides fold, the reading view zooms, and a diagram shows large', async ({ page }) => {
  const token = await mintToken();
  const board = await loadBoard(GUI, token, (b) => b.slug === 'platform-delivery');
  const title = `E2E reading ${Date.now()}`;
  const code: string = (
    await createTask(GUI, token, { title, boardId: board.id, content: CONTENT })
  ).short_code;

  await page.goto('/');
  await page.waitForSelector('#login', { timeout: 30_000 });
  await page.fill('#login', 'alice@kairos.test');
  await page.fill('#password', 'alice-password');
  await page.click('#submit-login');
  await page.waitForURL((url) => url.pathname === '/', { timeout: 30_000 });
  await page.goto(`/items/${code}`);

  const nav = page.locator('.cl-appshell__navbar');
  const rail = page.locator('[data-testid="item-rail"]');
  await expect(rail).toBeVisible({ timeout: 30_000 });

  await test.step('the sides fold and stay folded', async () => {
    await page.click('[data-testid="nav-toggle"]');
    await expect(nav).toBeHidden();
    await page.keyboard.press(']');
    await expect(rail).toBeHidden();
    await page.reload();
    await expect(page.locator('.kairos-item__grid')).toBeVisible({ timeout: 30_000 });
    await expect(nav).toBeHidden();
    await expect(rail).toBeHidden();
    await page.keyboard.press('[');
    await page.click('[data-testid="rail-toggle"] button');
    await expect(nav).toBeVisible();
    await expect(rail).toBeVisible();
  });

  const view = page.locator('[data-testid="reading-view"]');
  const size = page.locator('[data-testid="reading-size"]');

  await test.step('the reading view has the text and zooms', async () => {
    await page.click('[data-testid="item-read"] a');
    await expect(view).toBeVisible();
    await expect(page).toHaveURL(new RegExp(`/items/${code}\\?view=read$`));
    await expect(view.locator('h1')).toHaveText(title);
    await expect(view).toContainText('The first line of a long document.');
    await expect(view.locator('.kairos-mermaid-diagram svg')).toBeVisible({ timeout: 30_000 });
    await expect(size).toHaveText('115%');
    await page.click('[data-testid="reading-larger"] button');
    await expect(size).toHaveText('130%');
    if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/read.png` });
  });

  await test.step('a diagram shows large, and Esc closes one layer at a time', async () => {
    const zoom = page.locator('[data-testid="image-zoom"]');
    await view.locator('.kairos-mermaid-diagram svg').click();
    await expect(zoom.locator('svg')).toBeVisible();
    await page.click('[data-testid="zoom-in"] button');
    await expect(page.locator('[data-testid="zoom-size"]')).toHaveText('140%');
    if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/zoom.png` });
    await page.keyboard.press('Escape');
    await expect(zoom).toHaveCount(0);
    await expect(view).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(view).toHaveCount(0);
    await expect(page).toHaveURL(new RegExp(`/items/${code}$`));
  });

  await test.step('the link of the reading view opens it', async () => {
    await page.goto(`/items/${code}?view=read`);
    await expect(view).toBeVisible({ timeout: 30_000 });
    await expect(size).toHaveText('130%');
    await page.click('[data-testid="reading-close"] button');
    await expect(view).toHaveCount(0);
  });
});
