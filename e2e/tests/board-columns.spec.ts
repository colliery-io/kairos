// KAIROS-T-0865 — the configuration page of a board: a table with one line
// for each column.
//
//   1. the name and the WIP limit edit in place: Enter saves, Escape cancels,
//      and a refused text stays in its field;
//   2. the handle moves a line by drag and with the arrow keys, and keeps the
//      focus;
//   3. Rename, Mark done and Remove are in the menu, and Remove asks;
//   4. a new column works after the remove of a middle one;
//   5. an open field and an open section stay after a save elsewhere, each
//      field keeps its own text, and no field takes the focus back;
//   6. the transitions, the members and the dispatch are closed sections, and
//      the page does not scroll to the side at 390 px.
//
// The spec makes its own team with its board, and deletes them.

import { test, expect, type Page } from '@playwright/test';
import { openSection, rowAction } from '../helpers/admin';
import { mintToken } from '../helpers/auth';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
const RUN = Date.now().toString(36);

test('board configuration: a table of columns that edit and move in place', async ({ page }) => {
  test.setTimeout(180_000);
  const token = await mintToken();
  const call = async (method: string, path: string, body?: unknown): Promise<any> => {
    const res = await fetch(GUI + path, {
      method,
      headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    expect(res.ok, `${method} ${path} -> ${res.status}`).toBeTruthy();
    return res.json();
  };
  const team = await call('POST', '/api/teams', {
    name: `Columns ${RUN}`,
    slug: `columns-${RUN}`,
    team_type: 'enabling',
    code_prefix: `C${RUN.slice(-6).toUpperCase()}`,
  });
  const id = team.delivery_board_id as string;
  const row = (name: string) => page.locator(`[data-testid="column-row"][data-column="${name}"]`);
  const order = () =>
    page
      .locator('[data-testid="column-row"]')
      .evaluateAll((rows) => rows.map((r) => r.getAttribute('data-column')));
  const saved = async (): Promise<string[]> =>
    (await call('GET', `/api/boards/${id}`)).columns.map((c: any) => c.name);
  const nameCell = (name: string) => row(name).locator('[data-testid="column-name"]');
  const wipCell = (name: string) => row(name).locator('[data-testid="wip-limit"]');
  // The page shows the message of a change before it reads the board again:
  // wait for that read, and for the frames that show it.
  const afterReload = async (change: () => Promise<unknown>) => {
    const read = page.waitForResponse(
      (res) => res.request().method() === 'GET' && res.url().endsWith(`/api/boards/${id}`),
    );
    await change();
    await (await read).finished();
    await page.waitForTimeout(300);
  };
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));

  try {
    await test.step('login, and open the page', async () => {
      await page.goto('/');
      await page.waitForSelector('#login', { timeout: 30_000 });
      await page.fill('#login', 'alice@kairos.test');
      await page.fill('#password', 'alice-password');
      await page.click('#submit-login');
      await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
        timeout: 30_000,
      });
      await page.goto(`/admin/boards/${id}`);
      await expect(row('Todo')).toBeVisible({ timeout: 30_000 });
      expect(await order()).toEqual(['Backlog', 'Todo', 'Blocked', 'Active', 'Completed']);
      await expect(row('Completed').getByText('done', { exact: true })).toBeVisible();
      await expect(page.locator('.cl-panel__caption')).toHaveCount(0);
      for (const title of ['Transitions', 'Members and capabilities', 'Agent dispatch']) {
        await expect(
          page.locator('details.cl-disclosure:not([open])', { hasText: title }),
        ).toHaveCount(1);
      }
    });

    await test.step('the name: Escape cancels, a refusal keeps the text, Enter saves', async () => {
      await nameCell('Todo').getByRole('button').click();
      const field = nameCell('Todo').getByRole('textbox');
      await expect(field).toBeFocused();
      await field.fill('Next');
      await field.press('Escape');
      await expect(nameCell('Todo').getByRole('button')).toBeFocused();
      expect(await saved()).toContain('Todo');

      await (await rowAction(row('Todo'), 'Rename')).click();
      await expect(field).toBeFocused();
      await field.fill('Active');
      await field.press('Enter');
      await expect(page.locator('.cl-alert')).toContainText('Active');
      await expect(field).toHaveValue('Active');
      await field.fill('Next');
      await field.press('Enter');
      await expect(nameCell('Next').getByRole('button')).toBeFocused();
      expect(await saved()).toContain('Next');
    });

    await test.step('the WIP limit: a refused text stays, and a save elsewhere keeps it', async () => {
      await wipCell('Active').getByRole('button').click();
      const field = wipCell('Active').getByRole('textbox');
      await field.fill('many');
      await field.press('Enter');
      await expect(wipCell('Active').locator('.cl-field__error')).toContainText(
        'The WIP limit "many" is not correct.',
      );
      await expect(field).toHaveValue('many');
      const transitions = await openSection(page, 'Transitions');
      // A second field: the first one keeps its text.
      await nameCell('Blocked').getByRole('button').click();
      const other = nameCell('Blocked').getByRole('textbox');
      await other.fill('Waits');
      await expect(field).toHaveValue('many');

      const keeps = row('Next').getByRole('switch', { name: 'Keeps claims: Next' });
      await afterReload(() => keeps.click());
      await expect(page.getByText('The column keeps claims now.')).toBeVisible();
      await expect(field).toHaveValue('many');
      await expect(other).toHaveValue('Waits');
      await expect(field).not.toBeFocused();
      await expect(other).not.toBeFocused();
      await expect(transitions).toHaveAttribute('open', '');

      // The save of one field leaves the other one, and its focus, alone.
      let go = () => {};
      const wait = new Promise<void>((resolve) => (go = resolve));
      await page.route(`**/api/boards/${id}/columns/*`, async (route) => {
        await wait;
        await route.continue();
      });
      await other.press('Enter');
      await field.fill('7');
      await afterReload(async () => go());
      await expect(nameCell('Waits').getByRole('button')).toBeVisible();
      await page.unroute(`**/api/boards/${id}/columns/*`);
      await expect(field).toHaveValue('7');
      await expect(field).toBeFocused();
      await nameCell('Waits').getByRole('button').click();
      await nameCell('Waits').getByRole('textbox').fill('Blocked');
      await nameCell('Waits').getByRole('textbox').press('Enter');
      await expect(row('Blocked')).toBeVisible();
      await field.fill('3');
      await field.press('Enter');
      await expect(wipCell('Active')).toHaveText('3');
    });

    await test.step('an open field moves nothing, and the next click works', async () => {
      const section = page.locator('details.cl-disclosure', { hasText: 'Agent dispatch' }).first();
      const lines = () =>
        page.locator('[data-testid="column-row"] td').evaluateAll((cells) => {
          // From the table: a click can scroll the page.
          const table = cells[0].closest('table')!.getBoundingClientRect();
          return cells.map((cell) => {
            const box = cell.getBoundingClientRect();
            return [box.x - table.x, box.y - table.y, box.width, box.height]
              .map(Math.round)
              .join(' ');
          });
        });
      const before = await lines();
      await nameCell('Active').getByRole('button').click();
      await expect(nameCell('Active').getByRole('textbox')).toBeFocused();
      expect(await lines()).toEqual(before);
      await section.locator('summary').first().click();
      await expect(section).toHaveAttribute('open', '');
      await expect(nameCell('Active').getByRole('textbox')).toHaveCount(0);
    });

    await test.step('the arrow keys move a line, and the handle keeps the focus', async () => {
      const handle = row('Next').getByRole('button', { name: /^Move the column Next/ });
      await handle.focus();
      await handle.press('ArrowDown');
      await expect.poll(order).toEqual(['Backlog', 'Blocked', 'Next', 'Active', 'Completed']);
      await expect(handle).toBeFocused();
      await handle.press('ArrowUp');
      await expect.poll(order).toEqual(['Backlog', 'Next', 'Blocked', 'Active', 'Completed']);
      await expect(handle).toBeFocused();
      expect(await saved()).toEqual(['Backlog', 'Next', 'Blocked', 'Active', 'Completed']);
    });

    await test.step('the menu moves a line too', async () => {
      await expect(await rowAction(row('Backlog'), 'Move up')).toBeDisabled();
      await page.keyboard.press('Escape');
      await (await rowAction(row('Next'), 'Move down')).click();
      await expect.poll(order).toEqual(['Backlog', 'Blocked', 'Next', 'Active', 'Completed']);
      await (await rowAction(row('Next'), 'Move up')).click();
      await expect.poll(order).toEqual(['Backlog', 'Next', 'Blocked', 'Active', 'Completed']);
    });

    await test.step('a drag moves a line up and down', async () => {
      const drag = (from: string, to: string) =>
        row(from).locator('.kairos-columns__handle').dragTo(row(to));
      await drag('Active', 'Next');
      await expect.poll(order).toEqual(['Backlog', 'Active', 'Next', 'Blocked', 'Completed']);
      await drag('Active', 'Blocked');
      await expect.poll(order).toEqual(['Backlog', 'Next', 'Blocked', 'Active', 'Completed']);
      expect(await saved()).toEqual(['Backlog', 'Next', 'Blocked', 'Active', 'Completed']);
    });

    await test.step('Mark done; Remove asks; a new column after the gap', async () => {
      await (await rowAction(row('Blocked'), 'Mark done')).click();
      await expect(row('Blocked').getByText('done', { exact: true })).toBeVisible();
      await (await rowAction(row('Blocked'), 'Remove')).click();
      const dialog = page.getByRole('dialog', { name: 'Remove the column Blocked?' });
      await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
      await expect(dialog).toBeHidden();
      expect(await saved()).toContain('Blocked');
      await (await rowAction(row('Blocked'), 'Remove')).click();
      await dialog.getByRole('button', { name: 'Remove', exact: true }).click();
      await expect(row('Blocked')).toHaveCount(0);

      await page.getByPlaceholder('New column name').fill('Review');
      await page.getByRole('button', { name: 'Add column' }).click();
      await expect(row('Review').getByText('dead end')).toBeVisible();
      await expect(page.getByPlaceholder('New column name')).toHaveValue('');
      // The place in the list, and not the stored number, moves the line.
      const handle = row('Review').getByRole('button', { name: /^Move the column Review/ });
      await handle.press('ArrowUp');
      await expect.poll(order).toEqual(['Backlog', 'Next', 'Active', 'Review', 'Completed']);
    });

    await test.step('nothing scrolls to the side, on each width', async () => {
      const wide = (at: Page) =>
        at.evaluate(() => {
          const box = document.querySelector('.kairos-page') as HTMLElement;
          return Math.max(
            document.documentElement.scrollWidth - window.innerWidth,
            box.scrollWidth - box.clientWidth,
          );
        });
      for (const width of [1201, 1000, 769, 390]) {
        await page.setViewportSize({ width, height: 844 });
        await expect.poll(() => wide(page), { message: `${width} px` }).toBeLessThanOrEqual(0);
      }
      const item = await rowAction(row('Next'), 'Rename');
      expect((await item.boundingBox())!.x).toBeGreaterThanOrEqual(0);
    });
    expect(errors).toEqual([]);
  } finally {
    await fetch(`${GUI}/api/teams/${team.id}`, {
      method: 'DELETE',
      headers: { authorization: `Bearer ${token}` },
    });
  }
});
