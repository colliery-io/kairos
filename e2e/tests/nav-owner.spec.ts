// KAIROS-T-0858 — the nav marks one link for each page of a team, and a
// board with a narrow column fits a screen of 1440px.
//
//   1. REAL PKCE login (alice, a member of Platform and not of Web)
//   2. each tab of Platform marks "Platform" and not "All teams"
//   3. the tabs of Web, and the directory, mark "All teams"
//   4. the Board and the Docs tab of the initiatives board mark that board
//   5. at 1440px, a board with a narrow column does not scroll sideways

import { test, expect, type Page } from '@playwright/test';
import { openTeamTab } from '../helpers/shell';

test.use({ viewport: { width: 1440, height: 900 } });

const marked = (page: Page) =>
  page.locator('.cl-appshell__navbar a[aria-current="page"]');

test('the nav marks the owner of a page, and a board fits 1440px', async ({ page }) => {
  await test.step('login via Dex as alice', async () => {
    await page.goto('/');
    await page.waitForSelector('#login', { timeout: 30_000 });
    await page.fill('#login', 'alice@kairos.test');
    await page.fill('#password', 'alice-password');
    await page.click('#submit-login');
    await expect(marked(page)).toHaveText(['For me'], { timeout: 30_000 });
  });

  await test.step('each tab of my team marks the team', async () => {
    await page.goto('/teams/platform/board');
    await page.waitForURL(/\/boards\/platform-delivery/);
    await expect(marked(page)).toHaveText(['Platform']);
    for (const tab of ['Stand-up', 'Docs', 'About', 'Board']) {
      await openTeamTab(page, tab);
      await expect(page.getByRole('tab', { name: tab, exact: true })).toHaveAttribute(
        'aria-selected',
        'true',
      );
      await expect(marked(page), tab).toHaveText(['Platform']);
    }
  });

  await test.step('a board with a narrow column does not scroll sideways', async () => {
    await expect(page.locator('.kairos-board__column--narrow').first()).toBeVisible();
    const lanes = page.locator('.kairos-board__lanes');
    // Four wide columns and a narrow one, whatever cards the seed has.
    const overflow = await lanes.evaluate((el) => {
      el.style.setProperty('--kairos-columns', '4');
      el.style.setProperty('--kairos-narrow-columns', '1');
      return el.scrollWidth - el.clientWidth;
    });
    expect(overflow).toBe(0);
  });

  await test.step('the directory and a team that is not mine mark All teams', async () => {
    await page.goto('/teams');
    await expect(marked(page)).toHaveText(['All teams']);
    await page.goto('/boards/web-delivery');
    await expect(marked(page)).toHaveText(['All teams']);
    await openTeamTab(page, 'Docs');
    await page.waitForURL(/\/teams\/web\/docs/);
    await expect(marked(page)).toHaveText(['All teams']);
  });

  await test.step('the tabs of a level board mark the board', async () => {
    const link = page.locator('.cl-appshell__navbar a[href^="/boards/"]').first();
    const name = (await link.innerText()).trim();
    await link.click();
    await expect(marked(page)).toHaveText([name]);
    await openTeamTab(page, 'Docs');
    await page.waitForURL(/\/teams\/[^/]+\/docs/);
    // Also after a reload, when the nav knows nothing from the Board tab.
    // The tabs are there first: the mark comes from the same read.
    await page.reload();
    await expect(page.locator('[data-testid="team-tabs"]').getByRole('tab')).toHaveText([
      'Board',
      'Docs',
    ]);
    await expect(marked(page)).toHaveText([name]);
  });
});
