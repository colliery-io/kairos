// The shell of the web app (KAIROS-T-0831): the user menu of the top bar
// holds the theme, the code preview, Activity, Agent keys, Admin, Docs
// sites and Log out. A spec opens the menu before it uses one of them.

import { expect, type Locator, type Page } from '@playwright/test';

const menu = (page: Page) => page.locator('[data-testid="user-menu"]');

/** Open the user menu. It does nothing when the menu is open. */
export async function openUserMenu(page: Page): Promise<void> {
  const trigger = menu(page).locator('button[aria-haspopup="menu"]');
  await expect(trigger).toBeVisible({ timeout: 30_000 });
  if ((await trigger.getAttribute('aria-expanded')) !== 'true') {
    await trigger.click();
  }
  await expect(menu(page).locator('[role="menu"]')).toBeVisible();
}

/** Close the user menu. It does nothing when the menu is closed. */
export async function closeUserMenu(page: Page): Promise<void> {
  const trigger = menu(page).locator('button[aria-haspopup="menu"]');
  if ((await trigger.getAttribute('aria-expanded')) === 'true') {
    await page.keyboard.press('Escape');
  }
  await expect(menu(page).locator('[role="menu"]')).toHaveCount(0);
}

/**
 * Wait for the shell to keep the nav links of the level boards. The shell
 * reads the boards once for each tab and keeps the links in
 * sessionStorage; a spec that counts the reads of a page waits for this
 * first.
 */
export async function shellIsReady(page: Page): Promise<void> {
  await page.waitForFunction(
    () => window.sessionStorage.getItem('kairos-level-boards') !== null,
    undefined,
    { timeout: 30_000 },
  );
}

/** One item of the user menu, by its name. The menu is open after the call. */
export async function userMenuItem(page: Page, name: string): Promise<Locator> {
  await openUserMenu(page);
  return menu(page).getByRole('menuitem', { name, exact: true });
}

/** Log out through the user menu. */
export async function logOut(page: Page): Promise<void> {
  await (await userMenuItem(page, 'Log out')).click();
}

/** Open the search page from the search box of the top bar. */
export async function openSearchPage(page: Page): Promise<void> {
  const box = page.locator('[data-testid="shell-search"] input');
  await box.click();
  await box.press('Enter');
}
