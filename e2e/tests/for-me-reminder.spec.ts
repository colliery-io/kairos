// GitHub issue 455 — a due reminder on the "for me" page:
//
//   1. a task with a due reminder for alice is on her page, although bob
//      created it and it has no claim; the card gives the text;
//   2. the button "Done" closes the reminder, and the task leaves the page.
//
// The task is new for each run (timestamped title), so a retry starts clean.

import { test, expect } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createTask, loadBoard } from '../helpers/api';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';

test('a due reminder shows on the For me page, and Done closes it', async ({ page }) => {
  const bob = await mintToken({ email: 'bob@kairos.test', password: 'bob-password' });
  const board = await loadBoard(GUI, bob, (b) => b.slug === 'platform-delivery');
  const title = `E2E reminder ${Date.now()}`;
  const code: string = (await createTask(GUI, bob, { title, boardId: board.id })).short_code;

  // A reminder needs a time in the future: 2 seconds from now.
  const res = await fetch(`${GUI}/api/reminders`, {
    method: 'POST',
    headers: { authorization: `Bearer ${bob}`, 'content-type': 'application/json' },
    body: JSON.stringify({
      short_code: code,
      at: new Date(Date.now() + 2_000).toISOString(),
      text: 'Check the first run.',
      to: 'alice@kairos.test',
    }),
  });
  expect(res.status, await res.text()).toBe(201);
  await page.waitForTimeout(3_000);

  await page.goto('/');
  await page.waitForSelector('#login', { timeout: 30_000 });
  await page.fill('#login', 'alice@kairos.test');
  await page.fill('#password', 'alice-password');
  await page.click('#submit-login');
  await page.waitForURL((url) => url.pathname === '/', { timeout: 30_000 });

  const card = page.locator(`[data-testid="for-me-tasks"] [data-code="${code}"]`);
  await expect(card.locator('[data-testid="work-reminder"]')).toContainText('Check the first run.', {
    timeout: 30_000,
  });
  if (process.env.E2E_SHOT) {
    await page.screenshot({ path: process.env.E2E_SHOT });
  }
  await card.locator('[data-testid="work-reminder-done"] button').click();
  await expect(card).toHaveCount(0, { timeout: 30_000 });
});
