// KAIROS-T-0894 (KAIROS-A-0095) — an ADR has an owner, a state and no board.
//
//   1. alice makes an ADR on the Docs tab of a team: it is a draft, and its
//      page has no Board section;
//   2. "Mark as decided" asks who and when, and refuses with neither;
//   3. a decided ADR that supersedes it makes it superseded, and the page
//      says so and offers no mark;
//   4. the owner changes on the page, as the owner of a document does;
//   5. a saved link to an old ADR board goes to the ADRs of its owner;
//   6. no board, no band and no level of an ADR is left in the directory and
//      in the admin;
//   7. bob, who is not in the owner team, sees the state and no control.

import { test, expect, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';

async function login(page: Page, user: string): Promise<void> {
  await page.goto('/');
  await page.waitForSelector('#login', { timeout: 30_000 });
  await page.fill('#login', `${user}@kairos.test`);
  await page.fill('#password', `${user}-password`);
  await page.click('#submit-login');
  await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
    timeout: 30_000,
  });
}

async function api(token: string, method: string, path: string, body?: unknown): Promise<any> {
  const res = await fetch(GUI + path, {
    method,
    headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  if (!res.ok) throw new Error(`${method} ${path}: ${res.status} ${text}`);
  return text ? JSON.parse(text) : null;
}

const badge = (page: Page) => page.getByTestId('adr-state-badge');

test('an ADR goes from draft to decided to superseded on its page', async ({ page, browser }) => {
  const token = await mintToken();
  const title = `State e2e ${Date.now()}`;
  let code = '';

  await login(page, 'alice');

  await test.step('a new ADR of a team is a draft with no board', async () => {
    await page.goto('/teams/platform/docs');
    await page.getByTestId('new-adr').getByRole('button').click();
    const dialog = page.getByRole('dialog');
    await dialog.getByLabel('Title').fill(title);
    await dialog.getByLabel('Owner').selectOption('platform');
    await dialog.getByRole('button', { name: 'Create' }).click();
    await page.waitForURL(/\/items\/PLATFORM-A-\d+$/, { timeout: 30_000 });
    code = page.url().split('/').pop()!;
    await expect(badge(page)).toHaveText('draft');
    await expect(page.locator('[data-rail="adr-state"]')).toHaveCount(1);
    await expect(page.locator('[data-rail="board"]')).toHaveCount(0);
    await expect(page.getByTestId('item-primary-move')).toHaveCount(0);
  });

  await test.step('the mark needs who and when', async () => {
    await page.getByTestId('adr-mark-decided').getByRole('button').click();
    const state = page.getByTestId('adr-state');
    const mark = state.getByRole('button', { name: 'Mark as decided' });
    // The date starts as the day of now; the name is not a guess.
    await expect(state.getByLabel('Decision date')).toHaveValue(/^\d{4}-\d{2}-\d{2}$/);
    await mark.click();
    await expect(state).toContainText('Give the decision maker.');
    await state.getByLabel('Decision maker').fill('Robin');
    await state.getByLabel('Decision date').fill('2026-12-01');
    await mark.click();
    await expect(badge(page)).toHaveText('decided', { timeout: 15_000 });
    await expect(page.getByTestId('adr-mark-decided')).toHaveCount(0);
    const adr = await api(token, 'GET', `/api/adrs/${code}`);
    expect([adr.state, adr.decision_maker, adr.decision_date]).toEqual([
      'decided',
      'Robin',
      '2026-12-01',
    ]);
  });

  await test.step('back to a draft and decided again', async () => {
    const state = page.getByTestId('adr-state');
    await state.getByRole('button', { name: 'Back to draft' }).click();
    await expect(badge(page)).toHaveText('draft', { timeout: 15_000 });
    await expect(state.getByLabel('Decision maker')).toHaveValue('Robin');
    await state.getByRole('button', { name: 'Mark as decided' }).click();
    await expect(badge(page)).toHaveText('decided', { timeout: 15_000 });
  });

  const next = await api(token, 'POST', '/api/adrs', { title: `${title} 2`, team: 'platform' });
  await test.step('a decided ADR supersedes it', async () => {
    await api(token, 'POST', '/api/relationships', {
      source_short_code: next.short_code,
      target_short_code: code,
      relationship: 'supersedes',
    });
    await api(token, 'POST', `/api/adrs/${next.short_code}/decide`, {
      decision_maker: 'Sam',
      decision_date: '2026-12-02',
    });
    await page.goto(`/items/${code}`);
    await expect(badge(page)).toHaveText('superseded');
    await page.locator('[data-fact="State"] button').click();
    const state = page.getByTestId('adr-state');
    await expect(state).toContainText('A later decision replaces this one.');
    await expect(state.getByRole('button', { name: 'Back to draft' })).toHaveCount(0);
    await expect(state.getByRole('button', { name: 'Mark as decided' })).toHaveCount(0);
  });

  await test.step('the owner changes on the page', async () => {
    await page.goto(`/items/${next.short_code}`);
    await page.locator('[data-fact="Owner"] button').click();
    await page.getByRole('button', { name: 'Change owner' }).click();
    await page.locator('[data-testid="doc-owner-select"] select').selectOption('web');
    await page.getByRole('button', { name: 'Set owner' }).click();
    await expect(page.locator('[data-fact="Owner"] button')).toHaveText('Web', { timeout: 15_000 });
  });

  await test.step('a member of no owner team sees the state and no control', async () => {
    const context = await browser.newContext({ baseURL: GUI });
    const other = await context.newPage();
    await login(other, 'bob');
    // bob is in one team; the ADR of the organization is not his.
    const org = await api(token, 'POST', '/api/adrs', { title: `${title} 3`, organization: true });
    await other.goto(`/items/${org.short_code}`);
    await expect(badge(other)).toHaveText('draft');
    await other.locator('[data-fact="State"] button').click();
    await expect(other.getByTestId('adr-state')).toContainText('This decision is not made yet.');
    await expect(other.getByTestId('adr-mark-decided')).toHaveCount(0);
    await expect(other.getByRole('button', { name: 'Mark as decided' })).toHaveCount(0);
    await api(token, 'DELETE', `/api/adrs/${org.short_code}`);
    await context.close();
  });

  await api(token, 'DELETE', `/api/adrs/${next.short_code}`);
  await api(token, 'DELETE', `/api/adrs/${code}`);
});

test('a link to an old ADR board goes to the ADRs of its owner', async ({ page }) => {
  await login(page, 'alice');
  // The 404 of a board that the migration deleted (the answer itself is in
  // crates/kairos-server/tests/adr_writes.rs).
  for (const [board, owner] of [
    ['platform-adrs', 'platform'],
    ['adrs', null],
  ] as const) {
    await page.route(new RegExp(`/api/boards/${board}(/|\\?|$)`), (route) =>
      route.fulfill({
        status: 404,
        contentType: 'application/json',
        body: JSON.stringify({
          error: {
            code: 'NOT_FOUND',
            message: `The ADR board ${board} is gone.`,
            details: { field: 'board', adr_board: board, decisions_of: owner },
          },
        }),
      }),
    );
    await page.goto(`/boards/${board}`);
    await page.waitForURL(
      (url) =>
        url.pathname === '/search' &&
        url.searchParams.get('entity_type') === 'adr' &&
        url.searchParams.get('team') === owner,
      { timeout: 30_000 },
    );
  }
});

test('no page offers an ADR board', async ({ page }) => {
  await login(page, 'alice');
  await page.goto('/boards');
  await expect(page.locator('.kairos-board-tile').first()).toBeVisible({ timeout: 30_000 });
  await expect(page.locator('.kairos-board-band', { hasText: 'Decisions' })).toHaveCount(0);
  await page.goto('/admin/boards');
  await page.getByRole('button', { name: 'New board', exact: true }).click({ timeout: 30_000 });
  await expect(page.getByRole('button', { name: 'Create board' })).toHaveCount(1);
  await expect(page.locator('option', { hasText: /^delivery$/ })).not.toHaveCount(0);
  await expect(page.locator('option', { hasText: /^adr$/ })).toHaveCount(0);
});
