// KAIROS-T-0867 — Details and Graph are two tabs of one item page.
//
//   1. the title, the quiet line and the tabs do not move between the tabs,
//      and the item loads once;
//   2. a draft in the editor stays after a look at the graph;
//   3. a click on a node keeps the item page: the header is of the new focus,
//      and the trail goes back;
//   4. an old link of the graph page goes to the tab;
//   5. nothing scrolls to the side at 390 px.
//
// The spec reads the seeded items. It writes one draft and does not save it.

import { test, expect, type Page } from '@playwright/test';

const CODE = 'PLATFORM-T-0001';
const NEXT = 'PLATFORM-T-0002';

const places = (page: Page) =>
  page.evaluate(() => {
    const at = (el: Element | null) => {
      const box = el!.getBoundingClientRect();
      return [box.x, box.y, box.height].map(Math.round).join(' ');
    };
    const code = [...document.querySelectorAll('.cl-mono')].find((el) =>
      /^PLATFORM-T-\d+$/.test(el.textContent ?? ''),
    );
    return {
      title: at(document.querySelector('h1')),
      code: at(code ?? null),
      tabs: at(document.querySelector('[role="tablist"]')),
    };
  });

test('Details and Graph are two tabs of one page', async ({ page }) => {
  test.setTimeout(120_000);
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  const tab = (name: string) => page.getByRole('tab', { name, exact: true });
  const node = (code: string) => page.locator(`.cl-dag__node[data-id="${code}"]`);

  await test.step('login, open the item', async () => {
    await page.goto('/');
    await page.waitForSelector('#login', { timeout: 30_000 });
    await page.fill('#login', 'alice@kairos.test');
    await page.fill('#password', 'alice-password');
    await page.click('#submit-login');
    await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
      timeout: 30_000,
    });
    await page.goto(`/items/${CODE}`);
    await expect(page.getByTestId('item-edit')).toBeVisible({ timeout: 30_000 });
  });

  await test.step('the header stays, the item loads once, the draft stays', async () => {
    const title = await page.locator('h1').innerText();
    await page.getByTestId('item-edit').getByRole('button').click();
    const text = page.locator('.kairos-editor__textarea').first();
    await text.fill('A draft that nobody saved.');
    await page.evaluate(() => window.scrollTo(0, 0));
    let reads = 0;
    page.on('request', (req) => {
      if (req.method() === 'GET' && new URL(req.url()).pathname === `/api/tasks/${CODE}`) reads += 1;
    });
    const before = await places(page);
    await tab('Graph').click();
    await expect(node(CODE)).toBeVisible({ timeout: 20_000 });
    await expect(tab('Graph')).toHaveAttribute('aria-selected', 'true');
    await expect(page.locator('h1')).toHaveText(title);
    expect(await places(page)).toEqual(before);
    await expect(page.getByTestId('item-more')).toBeHidden();
    await expect(text).toBeHidden();
    await tab('Details').click();
    await expect(text).toHaveValue('A draft that nobody saved.');
    await expect(page.getByTestId('item-graph')).toHaveCount(0);
    expect(await places(page)).toEqual(before);
    expect(reads).toBe(0);
  });

  await test.step('a click on a node keeps the item page', async () => {
    await page.goto(`/items/${CODE}?view=graph`);
    await expect(node(NEXT)).toBeVisible({ timeout: 30_000 });
    const first = await page.locator('h1').innerText();
    await node(NEXT).click();
    await page.waitForURL(new RegExp(`/items/${NEXT}\\?view=graph&trail=${CODE}$`));
    await expect(page.locator('.cl-dag__node--current')).toHaveAttribute('data-id', NEXT);
    await expect(page.locator('h1')).not.toHaveText(first);
    await expect(tab('Graph')).toHaveAttribute('aria-selected', 'true');
    await page.getByRole('link', { name: CODE, exact: true }).first().click();
    await page.waitForURL(new RegExp(`/items/${CODE}\\?view=graph$`));
    await expect(page.locator('h1')).toHaveText(first);
    // The Details tab mounts when it opens the first time.
    await tab('Details').click();
    await expect(page.getByTestId('item-rail')).toBeVisible();
  });

  await test.step('an old link goes to the tab, with its trail', async () => {
    await page.goto(`/search/relationships/${NEXT}?trail=${CODE}`);
    await page.waitForURL(new RegExp(`/items/${NEXT}\\?view=graph&trail=${CODE}$`));
    await expect(page.getByText('trail:')).toBeVisible();
  });

  await test.step('390 px: nothing scrolls to the side', async () => {
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(node(NEXT)).toBeVisible();
    await expect
      .poll(() =>
        page.evaluate(() => {
          const box = document.querySelector('.kairos-page') as HTMLElement;
          return Math.max(
            document.documentElement.scrollWidth - window.innerWidth,
            box.scrollWidth - box.clientWidth,
          );
        }),
      )
      .toBeLessThanOrEqual(0);
  });
  expect(errors).toEqual([]);
});
