// KAIROS-T-0912 (KAIROS-A-0097) — the two move dialogs of the web have the
// option "Keep the state", and it is off at first:
//
//   1. the control on the item page: a task in Todo stays in Todo on the
//      new board;
//   2. the dialog of the picked tasks on a board: the same, with a new code.
//
// The spec makes its tasks and archives them at the end.

import { test, expect, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createItem } from '../helpers/api';

const SERVER = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
const FROM = 'platform-delivery';
const TO = 'web-delivery';

async function api(token: string, method: string, path: string, body?: unknown): Promise<any> {
  const res = await fetch(SERVER + path, {
    method,
    headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
    body: body ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  if (!res.ok) throw new Error(`${method} ${path} -> ${res.status}: ${text}`);
  return text ? JSON.parse(text) : null;
}

async function login(page: Page): Promise<void> {
  await page.goto('/');
  await page.waitForSelector('#login', { timeout: 30_000 });
  await page.fill('#login', 'alice@kairos.test');
  await page.fill('#password', 'alice-password');
  await page.click('#submit-login');
  await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
    timeout: 30_000,
  });
}

test('a move with "Keep the state" keeps the column, from the item page and from a board', async ({
  page,
}) => {
  const token = await mintToken();
  const from = await api(token, 'GET', `/api/boards/${FROM}`);
  const to = await api(token, 'GET', `/api/boards/${TO}`);
  const todo = (board: any) => board.columns.find((c: any) => c.name === 'Todo').id;
  const create = async (title: string) => {
    const task = await createItem(SERVER, token, 'tasks', { board_id: from.id, title });
    return api(token, 'POST', `/api/tasks/${task.short_code}/transition`, {
      to_column_id: todo(from),
    });
  };
  const one = await create(`Keep one ${Date.now()}`);
  const two = await create(`Keep two ${Date.now()}`);
  await login(page);

  await test.step('the item page: the switch is off, and keeps the column when it is on', async () => {
    await page.goto(`/items/${one.short_code}`);
    const mover = page.locator('[data-testid="move-board"]');
    await mover.getByRole('button', { name: 'Move to another board' }).click();
    await mover.locator('select').selectOption(TO);
    const keep = mover.getByRole('switch', { name: 'Keep the state' });
    await expect(keep).toHaveAttribute('aria-checked', 'false');
    await keep.click();
    await expect(keep).toHaveAttribute('aria-checked', 'true');
    await mover.getByRole('button', { name: 'Move board' }).click();
    await expect
      .poll(async () => (await api(token, 'GET', `/api/tasks/${one.short_code}`)).column_id)
      .toBe(todo(to));
  });

  await test.step('the picked tasks of a board: the same switch', async () => {
    await page.goto(`/boards/${FROM}`);
    await page.getByTestId('board-more').getByRole('button', { name: 'More' }).click();
    await page.getByTestId('select-tasks').click();
    await page
      .locator('article.kairos-card', { hasText: two.title })
      .getByTestId('pick-task')
      .check();
    await page.getByTestId('move-selected').click();
    const dialog = page.getByRole('dialog');
    await dialog.locator('select').selectOption(TO);
    const keep = dialog.getByRole('switch', { name: 'Keep the state' });
    await expect(keep).toHaveAttribute('aria-checked', 'false');
    await keep.click();
    await page.screenshot({ path: 'test-results/move-keeps-state.png' });
    await dialog.getByRole('button', { name: 'Move', exact: true }).click();
    await expect(dialog).toHaveCount(0, { timeout: 15_000 });
    // The old code finds the task on the new board.
    const moved = await api(token, 'GET', `/api/tasks/${two.short_code}`);
    expect(moved.short_code).toMatch(/^WEB-T-/);
    expect(moved.column_id).toBe(todo(to));
    await api(token, 'DELETE', `/api/tasks/${moved.short_code}`);
  });

  await api(token, 'DELETE', `/api/tasks/${one.short_code}`);
});
