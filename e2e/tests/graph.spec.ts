// KAIROS-T-0092 — the KAIROS-I-0008 focal flight-level graph smoke.
//
// One serial flow as bob (platform member, non-admin):
//
//   1. REAL PKCE login via the Dex form
//   2. platform-delivery board: the seeded blocks web renders dependency
//      badges (neutral accents); a badge click lands on the item's graph
//   3. the canvas: a group box per parent, a focus node, columns by blocks,
//      state colours, zoom — and DETERMINISTIC positions across a reload
//   4. +N in a group header expands in place (more nodes, no navigation)
//   5. refocus pushes history + extends the trail; browser back returns
//   6. side panel lists the PRD (supports the sign-up initiative)
//   7. WS live: an API writer transitions the focused task; the open
//      canvas updates its status text without user action
//   8. /search: the traversal is a filter group of the results
//
// Conventions match the other specs: visible-text/role selectors plus the
// stable `.kairos-*` classes. COLLIERY-T-1836: the canvas is the Aurora
// `Dag`, so its selectors are the `.cl-dag*` classes; a node's `data-id` is
// its short code; in-app navigation (memory token, A-0015)
// except one deliberate reload (T-0071 silent restore) for the
// determinism assertion; the API writer mints its own PKCE token.

import { test, expect, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { loadPlatformDelivery, transitionTask } from '../helpers/api';
import { openSearchPage } from '../helpers/shell';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';

const canvas = (page: Page) => page.locator('svg .cl-dag__box');
const nodeOf = (page: Page, code: string) =>
  page.locator(`.cl-dag__node[data-id="${code}"]`);
const focusNode = (page: Page) => page.locator('.cl-dag__node--current');

test('graph: badges → canvas → deterministic reload → expand → refocus/back → side panel → WS live → traverse relabel', async ({
  page,
}) => {
  // 1. Login ---------------------------------------------------------------
  await test.step('login via Dex as bob', async () => {
    await page.goto('/');
    await page.waitForSelector('#login', { timeout: 30_000 });
    await page.fill('#login', 'bob@kairos.test');
    await page.fill('#password', 'bob-password');
    await page.click('#submit-login');
    await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
      timeout: 30_000,
    });
    // The landing page is For me; this spec works from the boards.
    await page.goto('/boards');
  });

  // 2. Board badges + click-through ----------------------------------------
  await test.step('seeded blocks web renders card badges; badge opens the graph', async () => {
    await page.locator('.kairos-board-tile', { hasText: 'Platform Delivery' }).click();
    await page.waitForURL(/\/boards\/platform-delivery/);
    // "Password-less email auth" blocks the tenant-provisioning task.
    const blocker = page.locator('article.kairos-card', {
      hasText: 'Password-less email auth',
    });
    await expect(blocker.locator('.cl-pill', { hasText: 'blocks 1' })).toBeVisible();
    const blocked = page.locator('article.kairos-card', {
      hasText: 'Provision tenant on first login',
    });
    await expect(blocked.locator('.cl-pill', { hasText: 'blocked by 1' })).toBeVisible();

    await blocker.locator('.kairos-card__blocks').first().click();
    await page.waitForURL(/\/items\/PLATFORM-T-0001\?view=graph/);
  });

  // 3. Canvas shape + deterministic reload ----------------------------------
  let sampled: Array<{ code: string; x: string }> = [];
  await test.step('canvas renders groups, focus, arrows by blocks — deterministically', async () => {
    // KAIROS-T-0492: the parent is a group box with a header, not a column.
    await expect(page.locator('[data-testid="item-graph"]')).toBeVisible();
    await expect(page.locator('.cl-dag__header')).toHaveCount(0);
    await expect(page.locator('.kairos-graph__group').first()).toBeVisible();
    await expect(
      page.locator('.kairos-graph__header .kairos-graph__link', { hasText: 'Portal sign-up' }),
    ).toBeVisible();
    await expect(focusNode(page)).toHaveAttribute('data-id', 'PLATFORM-T-0001');
    await expect(focusNode(page).locator('.cl-dag__sublabel')).toHaveText('PLATFORM-T-0001');
    // A straight arrow has no height, so Playwright calls it hidden: count it.
    await expect(page.locator('svg.cl-dag path.cl-dag__edge[data-from="PLATFORM-T-0001"]')).toHaveCount(1);
    expect(await canvas(page).count()).toBeGreaterThanOrEqual(3);

    // Layers come from blocks: the blocked task is one column right of its
    // blocker; a sibling with no edge shares the column of the blocker.
    const xOf = async (code: string) =>
      Number(await nodeOf(page, code).locator('.cl-dag__box').getAttribute('x'));
    const blockerX = await xOf('PLATFORM-T-0001');
    expect(await xOf('PLATFORM-T-0002')).toBeGreaterThan(blockerX);
    const ids = await page.locator('.cl-dag__node').evaluateAll((els) =>
      els.map((el) => el.getAttribute('data-id') ?? ''),
    );
    const parallel = [];
    for (const id of ids.filter((id) => id !== 'PLATFORM-T-0001' && id !== 'PLATFORM-T-0002')) {
      if ((await xOf(id)) === blockerX) parallel.push(id);
    }
    expect(parallel.length).toBeGreaterThanOrEqual(1);

    // Colour by state: the legend names the states on the canvas, and the
    // Active focus has the active colour.
    await expect(page.locator('.kairos-graph__state--active')).toBeVisible();
    await expect(focusNode(page)).toHaveClass(/status-ice/);

    // KAIROS-T-0867: the key is one line, and the help is behind "?".
    const key = page.locator('.kairos-graph__key');
    const tall = await key.evaluate((el) =>
      Math.max(...[...el.querySelectorAll('span')].map((s) => s.getBoundingClientRect().bottom)) -
      Math.min(...[...el.querySelectorAll('span')].map((s) => s.getBoundingClientRect().top)),
    );
    expect(tall).toBeLessThan(30);
    await expect(page.getByTestId('graph-help')).toHaveCount(0);
    const help = page.getByRole('button', { name: 'Help' });
    await help.click();
    await expect(page.getByTestId('graph-help')).toContainText('An arrow shows a block');
    await expect(help).toHaveAttribute('aria-expanded', 'true');
    await help.click();
    await expect(page.getByTestId('graph-help')).toHaveCount(0);

    // Zoom and pan: the buttons change the zoom, Fit returns.
    const zoom = page.getByTestId('graph-zoom');
    const fitted = await zoom.textContent();
    await page.getByRole('button', { name: 'Zoom in' }).click();
    await expect(zoom).not.toHaveText(fitted ?? '');
    await page.getByRole('button', { name: 'Fit' }).click();
    await expect(zoom).toHaveText(fitted ?? '');

    // Sample two node positions, reload (T-0071 restores the session),
    // and require identical geometry — the no-force-layout proof.
    const nodes = page.locator('.cl-dag__node');
    sampled = [];
    for (const index of [0, 1]) {
      const node = nodes.nth(index);
      sampled.push({
        code: (await node.getAttribute('data-id')) ?? '',
        x: (await node.locator('.cl-dag__box').getAttribute('x')) ?? '',
      });
    }
    await page.reload();
    await expect(focusNode(page)).toBeVisible({
      timeout: 20_000,
    });
    for (const index of [0, 1]) {
      const node = page.locator('.cl-dag__node').nth(index);
      await expect(node).toHaveAttribute('data-id', sampled[index].code);
      expect(await node.locator('.cl-dag__box').getAttribute('x')).toBe(
        sampled[index].x,
      );
    }
  });

  // 4. +N expands in place ---------------------------------------------------
  await test.step('+N expands the neighborhood without navigating', async () => {
    const before = await canvas(page).count();
    // KAIROS-T-0492: the strategy and the initiative are the header of the
    // group, so their "+N" is in the header.
    const more = page.locator('.kairos-graph__header .kairos-graph__more').first();
    await expect(more).toBeVisible();
    await more.click();
    await expect
      .poll(async () => canvas(page).count(), { timeout: 15_000 })
      .toBeGreaterThan(before);
    // Still on the item's graph tab — expansion never navigates.
    expect(new URL(page.url()).pathname).toBe('/items/PLATFORM-T-0001');

    // KAIROS-T-0778: each group pulled in is a lane, one full-width row,
    // and the lane of the focus is the first row.
    const rows = await page.locator('rect.kairos-graph__group').evaluateAll((els) =>
      els.map((el) => ({
        x: Number(el.getAttribute('x')),
        y: Number(el.getAttribute('y')),
        w: Number(el.getAttribute('width')),
        current: el.classList.contains('kairos-graph__group--current'),
      })),
    );
    expect(rows.length).toBeGreaterThanOrEqual(1);
    for (const row of rows) {
      expect(row.x).toBe(rows[0].x);
      expect(row.w).toBe(rows[0].w);
    }
    const top = rows.reduce((a, b) => (b.y < a.y ? b : a));
    expect(top.current).toBe(true);
  });

  // 5. Refocus + trail + browser back ---------------------------------------
  await test.step('refocus extends the trail; back returns', async () => {
    // Click a non-focus node (the blocked task): a click selects it, and
    // the selection refocuses the graph.
    await nodeOf(page, 'PLATFORM-T-0002').click();
    await page.waitForURL(/\/items\/PLATFORM-T-0002\?view=graph&trail=PLATFORM-T-0001/);
    await expect(page.getByText('trail:')).toBeVisible();
    await expect(focusNode(page)).toHaveAttribute('data-id', 'PLATFORM-T-0002');

    await page.goBack();
    await page.waitForURL(/\/items\/PLATFORM-T-0001\?view=graph/);
    await expect(focusNode(page)).toHaveAttribute('data-id', 'PLATFORM-T-0001', {
      timeout: 15_000,
    });
  });

  // 6. Side panel: the PRD under the sign-up initiative ----------------------
  await test.step('supporting material sits in the side panel, not the canvas', async () => {
    const panel = page.locator('.cl-panel', {
      has: page.locator('.cl-panel__title', { hasText: 'Supporting material' }),
    });
    await expect(panel.getByText('PRD: Portal sign-up flow')).toBeVisible();
    // Docs never render as canvas nodes.
    await expect(nodeOf(page, 'DEMO-D-0001')).toHaveCount(0);
  });

  // 7. WS live: an API transition updates the open canvas --------------------
  await test.step('API-side transition refreshes the canvas status', async () => {
    const token = await mintToken({ server: GUI }); // alice
    const snapshot = await loadPlatformDelivery(GUI, token);
    const columnIdOf = (name: string) => {
      for (const [id, columnName] of snapshot.columnName) {
        if (columnName === name) return id;
      }
      throw new Error(`no column named ${name}`);
    };
    // The seeded delivery graph allows Active <-> Blocked, so the move is
    // reversible: the suite's later specs pin PLATFORM-T-0001 in Active.
    const focus = focusNode(page);
    await expect(focus.locator('.cl-dag__detail')).toHaveText('Active');
    await transitionTask(GUI, token, 'PLATFORM-T-0001', columnIdOf('Blocked'));
    await expect(focus.locator('.cl-dag__detail')).toHaveText('Blocked', {
      timeout: 20_000,
    });
    // Revert — and the canvas follows again (two live updates proven).
    await transitionTask(GUI, token, 'PLATFORM-T-0001', columnIdOf('Active'));
    await expect(focus.locator('.cl-dag__detail')).toHaveText('Active', {
      timeout: 20_000,
    });
  });

  // 8. The traversal is a filter group ----------------------------------------
  await test.step('the search page has a filter group for what an item reaches', async () => {
    // KAIROS-T-0831: the search box of the top bar opens the search page.
    await openSearchPage(page);
    await page.waitForURL(/\/search$/);
    await expect(
      page.getByRole('button', { name: 'Reachable from an item' }),
    ).toBeVisible();
  });
});
