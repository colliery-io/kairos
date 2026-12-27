// The list of an admin page (KAIROS-T-0863): an entry is one line. A click
// opens it in place, and its actions are in its "More" menu.

import { expect, type Locator, type Page } from '@playwright/test';

/** Open one entry. It does nothing when the entry is open. */
export async function openRow(row: Locator): Promise<void> {
  const toggle = row.locator('.kairos-row__toggle');
  await expect(toggle).toBeVisible({ timeout: 30_000 });
  if ((await toggle.getAttribute('aria-expanded')) !== 'true') await toggle.click();
  await expect(row.locator('.kairos-row__body')).toBeVisible();
}

/** One action of the "More" menu of an entry. The menu is open after the call. */
export async function rowAction(row: Locator, name: string): Promise<Locator> {
  const trigger = row.locator('button[aria-haspopup="menu"]');
  await expect(trigger).toBeVisible({ timeout: 30_000 });
  if ((await trigger.getAttribute('aria-expanded')) !== 'true') await trigger.click();
  return row.getByRole('menuitem', { name, exact: true });
}

/** A closed section of a settings page (KAIROS-T-0865), open after the call. */
export async function openSection(page: Page, title: string): Promise<Locator> {
  const section = page.locator('details.cl-disclosure', {
    has: page.locator('.cl-disclosure__title', { hasText: title }),
  });
  const summary = section.locator('.cl-disclosure__summary');
  await expect(summary).toBeVisible({ timeout: 30_000 });
  if ((await section.getAttribute('open')) === null) await summary.click();
  await expect(section.locator('.cl-disclosure__body')).toBeVisible();
  return section;
}
