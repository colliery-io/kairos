// KAIROS-T-0914 (KAIROS-A-0098) — the stand-up of a delivery stream goes
// around its Active initiatives:
//
//   1. the Stand-ups page has a row for each stream that has a team of the
//      person, and Start opens the stand-up of the stream;
//   2. the seeded "Portal sign-up flow" (Active, with tasks of web and
//      platform) has a stop: its owner line, its teams, its completed
//      tasks, and its Active and Blocked tasks with their team;
//   3. the seeded "Billing provider integration" is in the column of the
//      initiatives in preparation, and is not a stop;
//   4. a link opens the same stop for bob, and an unknown initiative shows
//      a notice;
//   5. an unknown stream is an error;
//   6. a stop with no task, no owner, and a stream with no initiative each
//      say so (the answer of the read is changed on its way to the page).
//
// The spec reads only. It takes what the page must show from the REST
// answer, because other specs change the seeded tasks.

import { test, expect, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
const STREAM = 'customer-portal';

async function login(page: Page, person: string): Promise<void> {
  await page.goto('/');
  await page.waitForSelector('#login', { timeout: 30_000 });
  await page.fill('#login', `${person}@kairos.test`);
  await page.fill('#password', `${person}-password`);
  await page.click('#submit-login');
  await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
    timeout: 30_000,
  });
}

test('the stand-up of a stream: its Active initiatives, and those in preparation', async ({
  page,
  browser,
}) => {
  const token = await mintToken();
  const res = await fetch(`${GUI}/api/delivery-streams/${STREAM}/standup`, {
    headers: { authorization: `Bearer ${token}` },
  });
  expect(res.ok).toBeTruthy();
  const standup: any = await res.json();
  const portal = standup.stops.find((s: any) => s.initiative.title === 'Portal sign-up flow');
  expect(portal).toBeTruthy();
  const code = portal.initiative.short_code;
  const stop = page.locator('[data-testid="stream-stop"]');

  await test.step('the Stand-ups page starts it', async () => {
    await login(page, 'alice');
    await page.goto('/standups');
    const row = page.locator(`[data-testid="standups-stream"][data-stream="${STREAM}"]`);
    await row.getByRole('link', { name: 'Start', exact: true }).click();
    await expect(page).toHaveURL(new RegExp(`/streams/${STREAM}/standup$`));
    await expect(page.locator('[data-testid="standup-stop"]')).toHaveCount(standup.stops.length, {
      timeout: 30_000,
    });
  });

  await test.step('a stop shows the initiative and its tasks', async () => {
    await page
      .locator('[data-testid="standup-stop"]')
      .filter({ hasText: new RegExp(`^${code}$`) })
      .click();
    await expect(page).toHaveURL(new RegExp(`initiative=${code}`));
    await expect(stop).toHaveAttribute('data-code', code);
    await expect(stop).toContainText('Portal sign-up flow');
    await expect(page.locator('[data-testid="stream-stop-owner"]')).toContainText(
      portal.initiative.owner ? 'Owner:' : 'This initiative has no owner.',
    );
    await expect(page.locator('[data-testid="stream-stop-completed"]')).toHaveText(
      `Completed tasks: ${portal.tasks_completed} of ${portal.tasks_total}`,
    );
    for (const team of ['platform', 'web']) {
      await expect(stop.locator(`article[data-code="${code}"] [data-team="${team}"]`)).toBeVisible();
    }
    const tasks = page.locator('[data-testid="stream-stop-tasks"] [data-testid="work-card"]');
    await expect(tasks).toHaveCount(portal.tasks.length);
    for (const { task, team } of portal.tasks) {
      expect(['active', 'blocked']).toContain(task.state);
      await expect(
        page.locator(`[data-code="${task.short_code}"] [data-team="${team.slug}"]`),
      ).toBeVisible();
    }
  });

  await test.step('an initiative in Design is in preparation, and not a stop', async () => {
    const item = page
      .locator('[data-testid="stream-preparing-item"]')
      .filter({ hasText: 'Billing provider integration' });
    await expect(item).toHaveAttribute('data-column', 'Design');
    await expect(item).toContainText(/Owner:|This initiative has no owner\./);
    expect(
      standup.stops.some((s: any) => s.initiative.title === 'Billing provider integration'),
    ).toBeFalsy();
    await page.screenshot({ path: 'test-results/stream-standup.png', fullPage: true });
  });

  await test.step('a link opens the same stop for bob; an unknown one shows a notice', async () => {
    const other = await browser.newPage();
    await login(other, 'bob');
    await other.goto(page.url());
    await expect(other.locator('[data-testid="stream-stop"]')).toHaveAttribute('data-code', code, {
      timeout: 30_000,
    });
    await other.goto(`/streams/${STREAM}/standup?initiative=NO-I-9999`);
    await expect(other.locator('[data-testid="standup-unknown-initiative"]')).toContainText(
      'NO-I-9999',
      { timeout: 30_000 },
    );
    await expect(other.locator('[data-testid="stream-stop"]')).toBeVisible();
    await other.goto('/streams/no-such-stream/standup');
    await expect(other.getByText('no-such-stream').first()).toBeVisible({ timeout: 30_000 });
    await expect(other.locator('[data-testid="stream-standup"]')).toHaveCount(0);
    await other.close();
  });

  await test.step('a blocked task shows each of its open blockers', async () => {
    // The seed has one: "Provision tenant on first login". An earlier spec
    // can finish its blocker, so the step takes what the read gives.
    for (const { task } of portal.tasks) {
      const card = page.locator(`article[data-code="${task.short_code}"]`);
      await expect(card.locator('[data-testid="work-blocker"]')).toHaveCount(task.blockers.length);
      for (const blocker of task.blockers) {
        await expect(card).toContainText(`blocked by ${blocker.short_code}`);
      }
    }
  });

  await test.step('no task, no owner, no initiative: the page says so', async () => {
    let answer: any = {
      ...standup,
      stops: [{ ...portal, tasks: [], initiative: { ...portal.initiative, owner: null } }],
    };
    await page.route(`**/api/delivery-streams/${STREAM}/standup`, (route) =>
      route.fulfill({ json: answer }),
    );
    await page.reload();
    await expect(page.locator('[data-testid="stream-stop-no-tasks"]')).toBeVisible({
      timeout: 30_000,
    });
    await expect(page.locator('[data-testid="stream-stop-owner"]')).toHaveText(
      'This initiative has no owner.',
    );
    answer = { ...standup, stops: [], preparing: [] };
    await page.reload();
    await expect(page.locator('[data-testid="stream-standup-empty"]')).toHaveText(
      'This stream has no initiative in preparation or Active.',
      { timeout: 30_000 },
    );
  });
});
