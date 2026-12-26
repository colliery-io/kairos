// The search page (KAIROS-T-0859): the filters are in groups of a rail
// beside the results. A group with no value is closed, so a spec opens the
// group before it uses a field in it.

import { expect, type Locator, type Page } from '@playwright/test';

export type FilterGroup = 'type' | 'place' | 'people' | 'dates' | 'metadata' | 'reach' | 'order';

export const filterGroup = (page: Page, group: FilterGroup): Locator =>
  page.locator(`[data-filter="${group}"]`);

/** Open one group of the filter rail. It does nothing when the group is open. */
export async function openFilter(page: Page, group: FilterGroup): Promise<void> {
  const section = filterGroup(page, group);
  const head = section.locator('.kairos-filter__head');
  await expect(head).toBeVisible({ timeout: 30_000 });
  if ((await head.getAttribute('aria-expanded')) !== 'true') await head.click();
  await expect(section).toHaveAttribute('data-open', 'true');
}

/** The results of the page, or the one of a short code. */
export const searchHits = (page: Page, code?: string): Locator =>
  page.locator(code ? `[data-testid="search-hit"][data-code="${code}"]` : '[data-testid="search-hit"]');
