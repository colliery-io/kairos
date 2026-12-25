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

const tabs = (page: Page) => page.locator('[data-testid="team-tabs"]');

/**
 * Open one tab of the page of a team (KAIROS-T-0833): Board, Stand-up,
 * Docs or About. The tabs show on the board of the team and on each page
 * of the team.
 */
export async function openTeamTab(page: Page, name: string): Promise<void> {
  const tab = tabs(page).getByRole('tab', { name, exact: true });
  await expect(tab).toBeVisible({ timeout: 30_000 });
  await tab.click();
}

const more = (page: Page) => page.locator('[data-testid="board-more"]');

/** Open the More menu of a board. It does nothing when the menu is open. */
export async function openBoardMore(page: Page): Promise<void> {
  const trigger = more(page).locator('button[aria-haspopup="menu"]');
  await expect(trigger).toBeVisible({ timeout: 30_000 });
  if ((await trigger.getAttribute('aria-expanded')) !== 'true') {
    await trigger.click();
  }
  await expect(more(page).locator('[role="menu"]')).toBeVisible();
}

/**
 * One item of the More menu of a board, by its name: New document, Flow,
 * Select, Archive completed, Members. The menu is open after the call.
 */
export async function boardMoreItem(page: Page, name: string): Promise<Locator> {
  await openBoardMore(page);
  return more(page).getByRole('menuitem', { name, exact: true });
}

const itemMore = (page: Page) => page.locator('[data-testid="item-more"]');

/** Open the More menu of an item page. It does nothing when the menu is open. */
export async function openItemMore(page: Page): Promise<void> {
  const trigger = itemMore(page).locator('button[aria-haspopup="menu"]');
  await expect(trigger).toBeVisible({ timeout: 30_000 });
  if ((await trigger.getAttribute('aria-expanded')) !== 'true') {
    await trigger.click();
  }
  await expect(itemMore(page).locator('[role="menu"]')).toBeVisible();
}

/**
 * One item of the More menu of an item page (KAIROS-T-0835), by its name:
 * History, New document, Move back to <column>, Reopen, Cancel task,
 * Archive, Delete. The menu is open after the call.
 */
export async function itemMoreItem(page: Page, name: string | RegExp): Promise<Locator> {
  await openItemMore(page);
  return itemMore(page).getByRole('menuitem', typeof name === 'string' ? { name, exact: true } : { name });
}

/** Open the editor of an item page: the Edit button is in the header. */
export async function editItem(page: Page): Promise<void> {
  await page.locator('[data-testid="item-edit"]').getByRole('button').click();
}
