// KAIROS-T-0860 — the grouped list, and "Release" on a stale claim.
//
// The server makes a `claim_stale` notification one time in an hour, for a
// claim with no write for 14 days. So the spec answers the read of the list
// itself, with stale claims on real tasks. The tasks, their claims and the
// releases are those of the server.
//
//   1. five stale claims are one row, and a single mention is its own row;
//      the row opens to the titles of the tasks;
//   2. "Release" ends the claim of one task, and marks that notification;
//   3. "Release all" asks first, with the count. It ends the claims that
//      did not change. It keeps a claim that changed after its
//      notification, and one that the server refuses, each with the reason;
//   4. a claim that ended before is marked read;
//   5. a person who leaves the page during a release breaks nothing.
//
// bob is not an admin: he can release on platform-delivery, where he is a
// member, and not the claim of carol on web-delivery.

import { test, expect, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createTask, loadBoard, transitionTask, tryArchiveTask } from '../helpers/api';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';

async function login(page: Page): Promise<void> {
  await page.goto('/');
  await page.waitForSelector('#login', { timeout: 30_000 });
  await page.fill('#login', 'bob@kairos.test');
  await page.fill('#password', 'bob-password');
  await page.click('#submit-login');
  await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
    timeout: 30_000,
  });
}

async function claimOf(token: string, code: string): Promise<unknown> {
  const res = await fetch(`${GUI}/api/tasks/${code}`, {
    headers: { authorization: `Bearer ${token}` },
  });
  if (!res.ok) throw new Error(`GET ${code} -> ${res.status}`);
  return (await res.json()).claim ?? null;
}

test('stale claims are one row, and Release ends only a claim that is still stale', async ({ page }) => {
  const alice = await mintToken();
  const bob = await mintToken({ email: 'bob@kairos.test', password: 'bob-password' });
  const carol = await mintToken({ email: 'carol@kairos.test', password: 'carol-password' });
  const run = Date.now();
  const made: string[] = [];
  const claimed = async (token: string, slug: string, name: string): Promise<string> => {
    const board = await loadBoard(GUI, alice, (b) => b.slug === slug);
    const task = await createTask(GUI, token, { title: `E2E release ${run} ${name}`, boardId: board.id });
    made.push(task.short_code);
    for (const column of ['Todo', 'Active']) {
      await transitionTask(GUI, token, task.short_code, board.columnId.get(column)!);
    }
    return task.short_code;
  };

  try {
    const one = await claimed(bob, 'platform-delivery', 'one');
    const two = await claimed(bob, 'platform-delivery', 'two');
    const changed = await claimed(bob, 'platform-delivery', 'changed');
    const theirs = await claimed(carol, 'web-delivery', 'theirs');
    const ended = await claimed(bob, 'platform-delivery', 'ended');
    const release = await fetch(`${GUI}/api/tasks/${ended}/release`, {
      method: 'POST',
      headers: { authorization: `Bearer ${bob}` },
    });
    expect(release.ok).toBe(true);

    // The notification comes after the claim, but for `changed`: its claim
    // is newer than its notification.
    const after = new Date(Date.now() + 60_000).toISOString();
    const before = new Date(Date.now() - 86_400_000).toISOString();
    const read = new Set<string>();
    const stale = (code: string, name: string, at: string) => ({
      id: `stale-${name}`,
      kind: 'claim_stale',
      short_code: code,
      entity_type: 'task',
      title: `E2E release ${run} ${name}`,
      text: `Your claim on ${code} has no write and no state change for 15 days: E2E release ${run} ${name}. Write a note or the state, or release the task.`,
      actor_id: null,
      created_at: at,
    });
    const items = [
      stale(one, 'one', after),
      stale(two, 'two', after),
      stale(changed, 'changed', before),
      stale(theirs, 'theirs', after),
      stale(ended, 'ended', after),
      { ...stale(one, 'mention', after), kind: 'mention', text: `alice wrote your name in ${one}: E2E release ${run} mention` },
    ];
    await page.route(/\/api\/me\/notifications(\/read)?(\?.*)?$/, async (route) => {
      if (route.request().method() === 'POST') {
        for (const id of route.request().postDataJSON().ids ?? []) read.add(id);
      }
      const now = items.map((n) => ({ ...n, read_at: read.has(n.id) ? after : null }));
      const unread = now.filter((n) => n.read_at === null);
      const rest = now.filter((n) => n.read_at !== null);
      await route.fulfill({ json: { unread: unread.length, marked: 0, items: [...unread, ...rest] } });
    });

    await login(page);
    await page.goto('/notifications');
    const main = page.locator('.cl-appshell__main');
    const group = main.locator('[data-testid="notification-group"][data-kind="claim_stale"][data-unread="true"]');
    const row = (name: string) =>
      main.locator('[data-testid="notification"]', { hasText: `E2E release ${run} ${name}` });

    await test.step('the claims are one row, and the mention is its own', async () => {
      await expect(group).toContainText('5 claims with no recent change', { timeout: 30_000 });
      await expect(row('mention')).toBeVisible();
      await expect(row('one')).toBeHidden();
      await group.locator('.kairos-notes__toggle').click();
      await expect(row('one')).toBeVisible();
      await expect(row('one').getByRole('link')).toHaveAttribute('href', `/items/${one}`);
      await expect(row('one')).toContainText(
        `Your claim on ${one} has no write and no state change for 15 days.`,
      );
      await expect(row('one')).not.toContainText('Write a note');
      await expect(row('mention').getByRole('button', { name: 'Release' })).toHaveCount(0);
    });

    await test.step('Release ends one claim', async () => {
      await row('one').getByRole('button', { name: 'Release', exact: true }).click();
      await expect(page.getByText('Kairos released 1 claim.').first()).toBeVisible();
      expect(await claimOf(bob, one)).toBeNull();
      expect([...read]).toEqual(['stale-one']);
      await expect(group).toContainText('4 claims with no recent change');
      // The group is still open after the new read of the list.
      await expect(row('two')).toBeVisible();
    });

    await test.step('Release all asks first, and Cancel ends nothing', async () => {
      await group.getByRole('button', { name: 'Release all', exact: true }).click();
      const dialog = page.getByRole('dialog', { name: 'Release 4 claims?' });
      await expect(dialog).toContainText(two);
      await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
      await expect(dialog).toBeHidden();
      expect(await claimOf(bob, two)).not.toBeNull();
    });

    await test.step('Release all keeps a claim that changed, and one that is refused', async () => {
      // From the closed group: the refusals open it.
      await group.locator('.kairos-notes__toggle').click();
      await expect(row('two')).toBeHidden();
      await group.getByRole('button', { name: 'Release all', exact: true }).click();
      await page
        .getByRole('dialog', { name: 'Release 4 claims?' })
        .getByRole('button', { name: 'Release all', exact: true })
        .click();
      await expect(row('changed').getByRole('alert')).toContainText('changed after this notification');
      await expect(row('theirs').getByRole('alert')).toContainText('403');
      await expect(row('theirs')).toBeVisible();
      await expect(page.getByText('Kairos did not release 2 claims.').first()).toBeVisible();
      expect(await claimOf(bob, two)).toBeNull();
      expect(await claimOf(bob, changed)).not.toBeNull();
      expect(await claimOf(bob, theirs)).not.toBeNull();
      // The claim that ended before is read too, with no release.
      expect([...read].sort()).toEqual(['stale-ended', 'stale-one', 'stale-two']);
      await expect(group).toContainText('2 claims with no recent change');
    });

    await test.step('a person who leaves during a release breaks nothing', async () => {
      const errors: string[] = [];
      page.on('pageerror', (error) => errors.push(error.message));
      // The read of the task waits, and the person opens a different page.
      let go = () => {};
      const wait = new Promise<void>((resolve) => (go = resolve));
      await page.route(`**/api/tasks/${changed}`, async (route) => {
        await wait;
        await route.continue();
      });
      await row('changed').getByRole('button', { name: 'Release', exact: true }).click();
      await page.locator('.cl-appshell__navbar').getByRole('link', { name: 'For me' }).click();
      await expect(page).toHaveURL(/\/$/);
      const answered = page.waitForResponse((res) => res.url().endsWith(`/api/tasks/${changed}`));
      go();
      await answered;
      await expect(page.getByText('Kairos did not release 1 claim.').first()).toBeVisible();
      // The app still works.
      await page.locator('[data-testid="notification-bell"]').getByRole('button').click();
      await expect(page.locator('[data-testid="notification-drawer"]')).toBeVisible();
      expect(errors).toEqual([]);
    });
  } finally {
    for (const code of made) await tryArchiveTask(GUI, alice, code);
  }
});
