// KAIROS-T-0322 — the teams of an initiative on the board and on its page:
//
//   1. REAL PKCE login (alice)
//   2. Initiatives board: the seeded "Portal sign-up flow" has tasks on
//      the web and the platform boards, so its card has the two pills
//   3. the team filter: a team chip keeps the cards of that team, and
//      "No team" keeps the cards with no team (in the URL, so a reload
//      keeps it)
//   4. a new initiative has no team; on its page the picker sets "web" by
//      hand, and a second session on the board sees the pill arrive
//      without a reload; Remove clears it again
//   5. KAIROS-T-0910: "Group by team" gives a card in the lane of each of
//      its teams, a drag between two lanes changes nothing, and the stream
//      filter is a link; an unknown stream is an error
//
// The new initiative is the only write, and it is the spec's own.

import { test, expect, type Page } from '@playwright/test';
import { dragTo } from '../helpers/drag';

async function login(page: Page, person = 'alice'): Promise<void> {
  await page.goto('/');
  await page.waitForSelector('#login', { timeout: 30_000 });
  await page.fill('#login', `${person}@kairos.test`);
  await page.fill('#password', `${person}-password`);
  await page.click('#submit-login');
  await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
    timeout: 30_000,
  });
  // The landing page is For me; this spec works from the boards.
  await page.goto('/boards');
}

async function openInitiatives(page: Page): Promise<void> {
  await page.locator('.kairos-board-tile', { hasText: 'Initiatives' }).click();
  await page.waitForURL(/\/boards\/initiatives/);
}

const card = (page: Page, text: string) =>
  page.locator('article.kairos-card', { hasText: text });

test('item teams: pills, the team filter, and the picker', async ({ page, browser }) => {
  const title = `Teams e2e ${Date.now()}`;

  await test.step('login via Dex as alice', async () => {
    await login(page);
  });

  await test.step('the seeded initiative shows the teams of its tasks', async () => {
    await openInitiatives(page);
    const portal = card(page, 'Portal sign-up flow');
    await expect(portal).toBeVisible();
    await expect(portal.locator('.kairos-card__team[data-team="web"]')).toBeVisible();
    await expect(portal.locator('.kairos-card__team[data-team="platform"]')).toBeVisible();
  });

  await test.step('a new initiative has no team', async () => {
    await page.getByRole('button', { name: 'New initiative', exact: true }).click();
    const modal = page.locator('.cl-modal');
    await modal.locator('input.cl-input').first().fill(title);
    await modal.getByRole('button', { name: 'Create' }).click();
    await expect(card(page, title)).toBeVisible();
    await expect(card(page, title).locator('.kairos-card__team')).toHaveCount(0);
  });

  await test.step('the team filter keeps one team, or the items with no team', async () => {
    const filter = page.getByTestId('team-filter');
    await expect(filter).toBeVisible();
    await filter.locator('[data-team="web"]').click();
    await expect(page).toHaveURL(/team=web/);
    await expect(card(page, 'Portal sign-up flow')).toBeVisible();
    await expect(card(page, title)).toHaveCount(0);

    await filter.getByTestId('no-team').click();
    await expect(page).toHaveURL(/no_team=1/);
    await expect(card(page, title)).toBeVisible();
    await expect(card(page, 'Portal sign-up flow')).toHaveCount(0);

    // The URL is the state: a reload keeps the filter.
    await page.reload();
    await expect(card(page, title)).toBeVisible({ timeout: 30_000 });
    await expect(card(page, 'Portal sign-up flow')).toHaveCount(0);

    await page.getByTestId('clear-team-filter').click();
    await expect(card(page, 'Portal sign-up flow')).toBeVisible();
  });

  const lane = (p: Page, team: string) =>
    p.locator(`.kairos-board__lane--team[data-team-lane="${team}"]`);
  const inLane = (p: Page, team: string, text: string) =>
    lane(p, team).locator('article.kairos-card', { hasText: text });

  await test.step('the team lanes: one card in the lane of each team', async () => {
    await page.getByTestId('group-by-owner').click();
    await page.getByTestId('group-by-team').click();
    await expect(page).toHaveURL(/by_team=1/);
    await expect(page).not.toHaveURL(/by_owner/);
    await expect(inLane(page, 'web', 'Portal sign-up flow')).toHaveCount(1);
    await expect(inLane(page, 'platform', 'Portal sign-up flow')).toHaveCount(1);
    await expect(inLane(page, '', title)).toHaveCount(1);
    await expect(inLane(page, 'web', title)).toHaveCount(0);
    // The lane head counts the cards of the lane.
    const web = lane(page, 'web');
    const cards = await web.locator('article.kairos-card').count();
    await expect(web.locator('.kairos-board__lane-head')).toContainText(String(cards));
  });

  await test.step('a drag between two team lanes changes nothing', async () => {
    let writes = 0;
    page.on('request', (request) => {
      if (request.method() !== 'GET' && request.url().includes('/api/')) writes += 1;
    });
    const next = (team: string) =>
      lane(page, team).locator('.kairos-board__column', { hasText: 'Design' });
    // The start of a drag moves no lane: a lane that moves takes the card
    // from under the pointer, and the browser then ends the drag.
    const held = inLane(page, '', title);
    await held.scrollIntoViewIfNeeded();
    const before = await held.boundingBox();
    await held.dispatchEvent('dragstart', {
      dataTransfer: await page.evaluateHandle(() => new DataTransfer()),
    });
    await expect(page.getByTestId('no-transition').first()).toBeVisible();
    expect(await held.boundingBox()).toEqual(before);
    await held.dispatchEvent('dragend');
    await expect(page.getByTestId('no-transition')).toHaveCount(0);

    await dragTo(page, inLane(page, '', title), next('web'));
    await expect(inLane(page, '', title)).toHaveCount(1);
    await expect(inLane(page, 'web', title)).toHaveCount(0);
    await expect(next('').locator('article.kairos-card', { hasText: title })).toHaveCount(0);
    expect(writes).toBe(0);
    // The same drag in the lane of the card moves the item.
    await dragTo(page, inLane(page, '', title), next(''));
    await expect(next('').locator('article.kairos-card', { hasText: title })).toHaveCount(1);
    await expect.poll(() => writes).toBe(1);
  });

  await test.step('the stream filter is a link, with the lanes of its teams only', async () => {
    await page.getByTestId('stream-filter').locator('[data-stream="customer-portal"]').click();
    await expect(page).toHaveURL(/stream=customer-portal/);
    await expect(inLane(page, 'web', 'Portal sign-up flow')).toHaveCount(1);
    await expect(inLane(page, 'platform', 'Portal sign-up flow')).toHaveCount(1);
    await expect(lane(page, '')).toHaveCount(0);

    const link = page.url();
    const other = await browser.newPage();
    await login(other, 'bob');
    await other.goto(link);
    await expect(inLane(other, 'web', 'Portal sign-up flow')).toHaveCount(1, { timeout: 30_000 });
    await expect(lane(other, '')).toHaveCount(0);

    await other.goto('/boards/initiatives?stream=no-such-stream');
    await expect(other.getByTestId('stream-error')).toContainText('no-such-stream', {
      timeout: 30_000,
    });
    await expect(other.locator('.kairos-board__lanes')).toBeHidden();

    await other.goto('/boards/platform-delivery');
    await expect(other.getByTestId('group-by-owner')).toBeVisible({ timeout: 30_000 });
    await expect(other.getByTestId('group-by-team')).toHaveCount(0);
    await expect(other.getByTestId('stream-filter')).toHaveCount(0);
    await other.close();

    await page.getByTestId('clear-stream-filter').click();
    await page.getByTestId('group-by-team').click();
    await expect(page).not.toHaveURL(/stream=|by_team/);
  });

  // A second session on the board: the pill arrives live.
  const watcher = await browser.newPage();
  await login(watcher);
  await openInitiatives(watcher);
  await expect(card(watcher, title)).toBeVisible();

  await test.step('the picker sets a team by hand, and the card changes live', async () => {
    await card(page, title).locator('a.kairos-card__title').click();
    await page.waitForURL(/\/items\//);
    const panel = page.getByTestId('item-teams');
    await expect(panel).toContainText('No team');
    const add = page.getByTestId('item-teams-add');
    await add.locator('select').selectOption('web');
    await add.getByRole('button', { name: 'Set team' }).click();
    const row = panel.locator('[data-team="web"]');
    await expect(row).toContainText('set by hand');

    await expect(
      card(watcher, title).locator('.kairos-card__team[data-team="web"]'),
    ).toBeVisible({ timeout: 15_000 });
    // KAIROS-T-0910: a team set by hand gives a card in its lane.
    await watcher.getByTestId('group-by-team').click();
    await expect(inLane(watcher, 'web', title)).toHaveCount(1);
    await expect(inLane(watcher, '', title)).toHaveCount(0);
  });

  await test.step('Remove clears the team set by hand', async () => {
    const panel = page.getByTestId('item-teams');
    await panel.locator('[data-team="web"]').getByRole('button', { name: 'Remove' }).click();
    await expect(panel).toContainText('No team');
    await expect(
      card(watcher, title).locator('.kairos-card__team'),
    ).toHaveCount(0, { timeout: 15_000 });
  });

  await watcher.close();
});
