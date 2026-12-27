// KAIROS-T-0866 — the history of an item: the version list beside the shown
// version.
//
//   1. the page has the title of the item, and opens with the newest version
//      against the one before it;
//   2. a click on a version shows it against the one before it, also when
//      that one is on the next page of the list;
//   3. "Compare with…" chooses a different base, and "Full text" shows the
//      text of the version;
//   4. "Roll back" is in the menu of the version, not on the current one, and
//      the page shows the new version after it;
//   5. an item with one version shows its content;
//   6. "Retry" reads a version that failed, and a base that the history does
//      not have leaves "Compare with…" for a different one;
//   7. nothing scrolls to the side at 390 px.

import { test, expect, type Route } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createTask, getTask, loadBoard, patchTask, tryArchiveTask } from '../helpers/api';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';

test('the history of an item: a version list beside the diff', async ({ page }) => {
  test.setTimeout(180_000);
  const token = await mintToken();
  const board = await loadBoard(GUI, token, (b) => b.slug === 'platform-delivery');
  const title = `E2E history ${Date.now()}`;
  const task = await createTask(GUI, token, { title, boardId: board.id });
  const code = task.short_code;
  let version: number = task.version;
  expect(version).toBe(1);
  const list = page.locator('[data-testid="version-list"]');
  const line = (n: number) => list.locator(`[data-version="${n}"]`);
  const panel = (n: number) => page.locator(`[data-testid="version-panel"][data-version="${n}"]`);
  const heading = (n: number) => panel(n).locator('.cl-panel__title');
  const save = async (content: string) => {
    version = await patchTask(GUI, token, code, { title, content, version });
  };
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));

  try {
    await test.step('login; one version shows its content', async () => {
      await page.goto('/');
      await page.waitForSelector('#login', { timeout: 30_000 });
      await page.fill('#login', 'alice@kairos.test');
      await page.fill('#password', 'alice-password');
      await page.click('#submit-login');
      await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
        timeout: 30_000,
      });
      await page.goto(`/activity/history/${code}`);
      await expect(heading(1)).toHaveText('v1', { timeout: 30_000 });
      const content = (await getTask(GUI, token, code)).content.trim().split('\n')[0];
      expect(content.length).toBeGreaterThan(0);
      await expect(panel(1).getByLabel('Full text of v1')).toContainText(content);
      await expect(panel(1).getByLabel('Compare with…')).toHaveCount(0);
      await expect(panel(1).getByRole('button', { name: /^More for/ })).toHaveCount(0);
    });

    for (let n = 2; n <= 52; n++) await save(`Line of ${n}\nShared line`);

    await test.step('the newest version against the one before it', async () => {
      await page.goto(`/activity/history/${code}`);
      await expect(page.getByRole('heading', { name: title })).toBeVisible({ timeout: 30_000 });
      await expect(heading(52)).toHaveText('v52 against v51');
      await expect(line(52)).toHaveAttribute('aria-current', 'true');
      await expect(line(52)).toContainText('current');
      await expect(panel(52).getByText('- Line of 51')).toBeVisible();
      await expect(panel(52).getByText('+ Line of 52')).toBeVisible();
      await expect(panel(52).getByRole('button', { name: /^More for/ })).toHaveCount(0);
    });

    await test.step('a turn of the page keeps the newest version', async () => {
      const pager = page.locator('[data-testid="history-pager"]');
      await pager.getByRole('button', { name: 'Next' }).click();
      await expect(line(1)).toBeVisible();
      await expect(heading(52)).toHaveText('v52 against v51');
      await pager.getByRole('button', { name: 'Previous' }).click();
      await expect(line(52)).toBeVisible();
    });

    await test.step('Retry reads a version that failed; a missing base', async () => {
      const at = (n: number) => (url: URL) =>
        url.pathname.endsWith(`/${code}/history`) && url.searchParams.get('version') === `${n}`;
      const [v30, v19] = [at(30), at(19)];
      const fail = (status: number) => (route: Route) =>
        route.fulfill({ status, json: { error: { code: 'X', message: 'No answer.' } } });
      await page.route(v30, fail(500));
      await line(30).click();
      const retry = page.getByRole('button', { name: 'Retry' });
      await expect(retry).toBeVisible();
      await page.unroute(v30);
      await retry.click();
      await expect(heading(30)).toHaveText('v30 against v29');

      await page.route(v19, fail(404));
      await line(20).click();
      await expect(panel(20)).toContainText('The history has no version v19 to compare with.');
      await expect(panel(20)).toContainText('Line of 20');
      await page.unroute(v19);
      await panel(20).getByLabel('Compare with…').selectOption('18');
      await expect(heading(20)).toHaveText('v20 against v18');
    });

    await test.step('a click on a version, and a different base', async () => {
      await line(40).click();
      await expect(heading(40)).toHaveText('v40 against v39');
      await expect(line(52)).not.toHaveAttribute('aria-current', 'true');
      await panel(40).getByLabel('Compare with…').selectOption('10');
      await expect(heading(40)).toHaveText('v40 against v10');
      await expect(panel(40).getByText('- Line of 10')).toBeVisible();
      await panel(40).getByRole('button', { name: 'Full text' }).click();
      await expect(panel(40).getByText('- Line of 10')).toHaveCount(0);
      await expect(panel(40)).toContainText('Line of 40');
      // The next version opens with its changes.
      await line(41).click();
      await expect(panel(41).getByText('+ Line of 41')).toBeVisible();
      // The last line of the page: version 2 is on the next page.
      await line(3).click();
      await expect(heading(3)).toHaveText('v3 against v2');
      // A turn of the page keeps the shown version.
      await page.locator('[data-testid="history-pager"]').getByRole('button', { name: 'Next' }).click();
      await expect(line(1)).toBeVisible();
      await expect(heading(3)).toHaveText('v3 against v2');
      await line(1).click();
      await expect(heading(1)).toHaveText('v1');
    });

    await test.step('Roll back from the menu, then the new version shows', async () => {
      await line(2).click();
      await panel(2).getByRole('button', { name: 'More for v2' }).click();
      await panel(2).getByRole('menuitem', { name: 'Roll back' }).click();
      await page.getByRole('dialog').getByRole('button', { name: 'Roll back' }).click();
      await expect(heading(53)).toHaveText('v53 against v52');
      await expect(line(53)).toContainText('current');
      expect((await getTask(GUI, token, code)).content).toBe('Line of 2\nShared line');
    });

    await test.step('390 px: nothing scrolls to the side', async () => {
      await page.setViewportSize({ width: 390, height: 844 });
      await expect
        .poll(() =>
          page.evaluate(() => {
            const box = document.querySelector('.kairos-page') as HTMLElement;
            return Math.max(
              document.documentElement.scrollWidth - window.innerWidth,
              box.scrollWidth - box.clientWidth,
            );
          }),
        )
        .toBeLessThanOrEqual(0);
      await line(40).click();
      await panel(40).getByRole('button', { name: 'More for v40' }).click();
      const item = panel(40).getByRole('menuitem', { name: 'Roll back' });
      expect((await item.boundingBox())!.x).toBeGreaterThanOrEqual(0);
    });
    expect(errors).toEqual([]);
  } finally {
    await tryArchiveTask(GUI, token, code);
  }
});
