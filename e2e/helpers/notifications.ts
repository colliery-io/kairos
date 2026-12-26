// The list of notifications (KAIROS-T-0860): a kind that repeats is one
// closed row. A spec opens the groups before it uses a row in one.

import type { Locator } from '@playwright/test';

/** Open each group of a list: the drawer of the bell, or the page. */
export async function openNotificationGroups(list: Locator): Promise<void> {
  const closed = list.locator('.kairos-notes__toggle[aria-expanded="false"]');
  while ((await closed.count()) > 0) await closed.first().click();
}
