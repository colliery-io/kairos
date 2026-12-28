// KAIROS-T-0862 — the About and the Docs tab of a team with nothing in it,
// and the loose documents of a team.
//
//   1. a new team: each empty thing of the About tab is one line, the
//      charter too; no panel has a caption;
//      bob, who is not a member, sees the lines and no way to write;
//   2. "Write the charter" opens the charter, and after an edit the About
//      tab shows it as a panel;
//   3. "New announcement" opens the composer, Cancel closes it, and a post
//      makes the panel;
//   4. the Docs tab: a document that nobody placed is in the closed group
//      "Documents"; a drop of a folder at the end of the root does not place
//      it.
//
// The team is new for each run, and the spec deletes it at the end.

import { test, expect, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { openTeamTab } from '../helpers/shell';
import { writeMarkdown } from '../helpers/editor';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';

async function call(token: string, method: string, path: string, body?: unknown): Promise<any> {
  const res = await fetch(`${GUI}${path}`, {
    method,
    headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  if (!res.ok) throw new Error(`${method} ${path} -> ${res.status}: ${text}`);
  return text ? JSON.parse(text) : null;
}

const panel = (page: Page, title: string) =>
  page.locator('.cl-panel', { has: page.locator('.cl-panel__title', { hasText: title }) });

test('an empty team page is a list of lines, and loose documents are one closed group', async ({ page, browser }) => {
  const alice = await mintToken();
  const slug = `about-${Date.now().toString(36)}`;
  const team = await call(alice, 'POST', '/api/teams', {
    name: `About ${slug}`,
    slug,
    team_type: 'platform',
    code_prefix: `AB${Date.now().toString(36).toUpperCase()}`.slice(0, 10),
  });
  let doc: string | undefined;
  try {
    const boards = await call(alice, 'GET', '/api/boards?limit=200');
    const board = boards.items.find((b: any) => b.team_id === team.id && b.board_level === 'delivery');
    doc = (
      await call(alice, 'POST', '/api/documents', { title: `Loose ${slug}`, board: board.slug })
    ).short_code;
    await call(alice, 'POST', `/api/teams/${team.id}/pages`, {
      kind: 'folder', slug: 'runbooks', title: 'Runbooks', position: 1,
    });
    await call(alice, 'POST', `/api/teams/${team.id}/pages`, {
      kind: 'folder', slug: 'guides', title: 'Guides', position: 2,
    });

    await page.goto('/');
    await page.waitForSelector('#login', { timeout: 30_000 });
    await page.fill('#login', 'alice@kairos.test');
    await page.fill('#password', 'alice-password');
    await page.click('#submit-login');
    await expect(page.locator('.kairos-nav__section')).toBeVisible({ timeout: 30_000 });
    const main = page.locator('.cl-appshell__main');

    await test.step('each empty thing is one line', async () => {
      await page.goto(`/teams/${slug}`);
      for (const line of [
        'No charter yet.', 'No announcements.', 'No delivery streams.', 'No repositories.', 'Nothing in flight.',
      ]) {
        await expect(main.getByText(line, { exact: true })).toBeVisible({ timeout: 30_000 });
      }
      await expect(main.locator('.cl-panel__caption')).toHaveCount(0);
      await expect(main.locator('textarea')).toHaveCount(0);
      await expect(main.getByText('Mission')).toHaveCount(0);
    });

    await test.step('a person who is not in the team can read and not write', async () => {
      const context = await browser.newContext();
      const other = await context.newPage();
      await other.goto(`${GUI}/`);
      await other.waitForSelector('#login', { timeout: 30_000 });
      await other.fill('#login', 'bob@kairos.test');
      await other.fill('#password', 'bob-password');
      await other.click('#submit-login');
      await expect(other.locator('.kairos-nav__section')).toBeVisible({ timeout: 30_000 });
      await other.goto(`${GUI}/teams/${slug}`);
      await expect(other.getByRole('link', { name: 'Open the charter' })).toBeVisible({ timeout: 30_000 });
      await expect(other.getByRole('link', { name: 'Write the charter' })).toHaveCount(0);
      await expect(other.getByText('No announcements.', { exact: true })).toBeVisible();
      await expect(other.getByRole('button', { name: 'New announcement' })).toHaveCount(0);
      await context.close();
    });

    await test.step('Write the charter, and the panel comes', async () => {
      await main.getByRole('link', { name: 'Write the charter' }).click();
      await page.waitForURL(new RegExp(`/teams/${slug}/pages/charter$`));
      await panel(page, 'Content').getByRole('button', { name: 'Edit', exact: true }).click();
      const editor = page.locator('.kairos-editor');
      await writeMarkdown(page, '## Mission\n\n*Keep the lights on.*');
      await editor.getByRole('button', { name: 'Save' }).click();
      await expect(panel(page, 'Content').locator('.kairos-markdown')).toContainText('Keep the lights on.');
      await page.goto(`/teams/${slug}`);
      await expect(panel(page, 'Charter')).toContainText('Keep the lights on.');
      await expect(main.getByText('No charter yet.')).toHaveCount(0);
    });

    await test.step('the composer shows on request', async () => {
      const start = main.getByRole('button', { name: 'New announcement' });
      await start.click();
      await expect(main.locator('textarea')).toBeVisible();
      await main.getByRole('button', { name: 'Cancel', exact: true }).click();
      await expect(main.locator('textarea')).toHaveCount(0);
      await start.click();
      await main.locator('textarea').fill(`Hello ${slug}`);
      await main.getByRole('button', { name: 'Post', exact: true }).click();
      await expect(panel(page, 'Announcements').getByText(`Hello ${slug}`)).toBeVisible();
      await expect(main.locator('textarea')).toHaveCount(0);
    });

    await test.step('a loose document is in a closed group, and a drop does not place it', async () => {
      await openTeamTab(page, 'Docs');
      const docs = panel(page, 'Documentation');
      const loose = docs.locator('details.kairos-doctree__loose');
      await expect(loose).toHaveCount(1);
      await expect(loose.locator('summary')).toContainText('Documents');
      await expect(loose.locator('.kairos-doctree__count')).toHaveText('1');
      await expect(loose.locator('.kairos-doctree__item')).toBeHidden();
      await expect(docs.locator('.cl-panel__caption')).toHaveCount(0);

      const placed: string[] = [];
      page.on('request', (req) => {
        if (req.method() === 'PUT' && req.url().includes('/tree-items/')) placed.push(req.url());
      });
      const root = docs.locator('.kairos-doctree__list').first();
      const folders = root.locator(':scope > details:not(.kairos-doctree__loose) > summary');
      await expect(folders.first()).toContainText('Runbooks');
      await folders.first().dragTo(root.locator(':scope > .kairos-doctree__gap').last());
      await expect(folders.last()).toContainText('Runbooks');
      expect(placed, 'no document gets a place from the drop of a folder').toEqual([]);
    });
  } finally {
    if (doc) await call(alice, 'DELETE', `/api/documents/${doc}`).catch(() => undefined);
    await call(alice, 'DELETE', `/api/teams/${team.id}`).catch(() => undefined);
  }
});
