// J5 — "An edit goes wrong and the record puts it right" (KAIROS-I-0013
// D3). KAIROS-A-0004 promises versioned content, conflict detection that
// hands you the current state, and a rollback that copies forward rather
// than erasing. Nothing walked that as a person until this journey.
//
// The shape of the story: alice corrects a task, bob overwrites part of it
// from his own session, alice's next save is refused with the current
// state (not a lost update), she reconciles, then makes a mistake and uses
// the history to undo it — and the audit trail shows the whole episode,
// including the mistake. That last part is the point: an audit trail that
// hides the bad version is not an audit trail.
import { expect } from '@playwright/test';
import { named } from '../run/context';
import { journey, step } from '../run/narrate';
import { openItem, panel } from '../surfaces/gui';

journey(
  'audit-trail',
  'An edit goes wrong and the record puts it right',
  { humans: ['alice', 'bob'] },
  async ({ cast, ledger }) => {
    const alice = cast.human('alice');
    const bob = cast.human('bob');
    let code = '';
    let goodVersion = 0;

    await step(alice, 'writes a task she will spend the rest of this story correcting', async () => {
      const cli = await alice.cli();
      const api = await alice.api();
      // KAIROS-T-0150: the board goes in by SLUG, the way a person would type
      // it. This step used to resolve the UUID through the API first, with a
      // comment explaining why it had to.
      const created = await cli.json([
        'tasks', 'create', '--board', 'platform-delivery',
        '--title', named('task: retention sweeper thresholds'),
        '--content', 'Sweep history older than 30 days.',
      ]);
      code = created.short_code;
      ledger.add({ kind: 'task', label: code, delete: async () => { await api.delete(`/api/tasks/${code}`); } });
      return { short_code: code, version: created.version };
    });

    await step(alice, 'corrects the threshold over MCP and the version moves up', async () => {
      const mcp = await alice.mcp();
      const before = await mcp.call('get_item', { short_code: code });
      const version = Number(before.match(/- version: (\d+)/)?.[1]);
      expect(version).toBeGreaterThan(0);
      await mcp.call('update_item', {
        short_code: code,
        content: 'Sweep history older than 90 days.',
        version,
      });
      const after = await mcp.call('get_item', { short_code: code });
      goodVersion = Number(after.match(/- version: (\d+)/)?.[1]);
      expect(goodVersion).toBe(version + 1);
      expect(after).toContain('90 days');
      return { from_version: version, to_version: goodVersion };
    });

    await step(bob, 'edits the same task from his own session while alice is still reading hers', async () => {
      const api = await bob.api();
      const current = await api.task(code);
      await api.patch(`/api/tasks/${code}`, {
        title: current.title,
        content: 'Sweep history older than 90 days. Archive to S3 first.',
        version: current.version,
      });
      const after = await api.task(code);
      return { version: after.version, added: 'Archive to S3 first.' };
    });

    await step(alice, 'saves against the version she loaded and is refused — with the current state to reconcile from', async () => {
      const mcp = await alice.mcp();
      // A lost update would be the real failure here; the refusal is the
      // feature, and it has to carry enough to recover without a re-read.
      const refusal = await mcp.refused('update_item', {
        short_code: code,
        content: 'Sweep history older than 7 days.',
        version: goodVersion,
      });
      expect(refusal).toContain('CONFLICT');
      expect(refusal).toContain('Archive to S3 first.');
      const currentVersion = Number(refusal.match(/the current version is (\d+)/)?.[1] ?? '0');
      expect(currentVersion).toBeGreaterThan(goodVersion);
      return { refused_at: goodVersion, current_version: currentVersion, carried_current_content: true };
    });

    await step(alice, 'makes a small correction with edit_item instead of a whole-content write', async () => {
      const mcp = await alice.mcp();
      const text = await mcp.call('edit_item', {
        short_code: code,
        search: '90 days',
        replace: '45 days',
      });
      expect(text).toBeTruthy();
      const after = await mcp.call('get_item', { short_code: code });
      expect(after).toContain('45 days');
      expect(after).toContain('Archive to S3 first.');
      goodVersion = Number(after.match(/- version: (\d+)/)?.[1]);
      return { replaced: '90 days → 45 days', version: goodVersion, bobs_sentence_kept: true };
    });

    await step(alice, 'then makes a mistake: she blanks the note bob added', async () => {
      const mcp = await alice.mcp();
      await mcp.call('update_item', {
        short_code: code,
        content: 'Sweep everything nightly.',
        version: goodVersion,
      });
      const after = await mcp.call('get_item', { short_code: code });
      expect(after).not.toContain('Archive to S3 first.');
      return { version: Number(after.match(/- version: (\d+)/)?.[1]), lost: "bob's S3 note" };
    });

    await step(alice, 'opens the history and sees every version, hers and bob\'s', async () => {
      const page = await alice.gui();
      await openItem(page, code);
      // KAIROS-T-0835: History is in the More menu of the item.
      await page.locator('[data-testid="item-more"]').locator('button[aria-haspopup="menu"]').click();
      await page.locator('[data-testid="item-more"]').getByRole('menuitem', { name: 'History', exact: true }).click();
      await page.waitForURL(/\/activity\/history\//);
      const rows = page.locator('.kairos-history__version');
      await expect(rows.first()).toBeVisible();
      const versions = await rows.count();
      expect(versions).toBeGreaterThanOrEqual(4);
      await expect(rows.locator('.cl-pill', { hasText: 'current' })).toHaveCount(1);
      return { versions_listed: versions };
    });

    await step(alice, 'rolls back to the good version — and the snapshot is copied FORWARD, not restored in place', async () => {
      const page = await alice.gui();
      await page.getByRole('button', { name: new RegExp(`^v${goodVersion}\\b`) }).click();
      await page.getByRole('button', { name: `More for v${goodVersion}`, exact: true }).click();
      await page.getByRole('menuitem', { name: 'Roll back', exact: true }).click();
      const modal = page.locator('.cl-modal');
      await modal.getByRole('button', { name: 'Roll back', exact: true }).click();
      // The text of the notice is Simplified Technical English
      // (COLLIERY-T-0265).
      const notice = page.locator('.cl-toast', {
        hasText: /Kairos copied version v\d+ to the new version v\d+/,
      });
      await expect(notice).toBeVisible({ timeout: 15_000 });
      const text = await notice.innerText();
      const newVersion = Number(text.match(/new version v(\d+)/)?.[1] ?? '0');
      // A-0004: history is never rewritten. The bad version stays on the
      // record; the fix is a new version on top of it.
      expect(newVersion).toBeGreaterThan(goodVersion + 1);
      return { rolled_back_to: goodVersion, new_version: newVersion, history_rewritten: false };
    });

    await step(alice, 'confirms from the CLI and reads the whole chain over MCP', async () => {
      const cli = await alice.cli();
      const task = await cli.json(['tasks', 'get', code]);
      expect(task.content).toContain('45 days');
      expect(task.content).toContain('Archive to S3 first.');
      const mcp = await alice.mcp();
      // get_history is the version ledger (who, when, which version), not
      // the snapshots — every version alice and bob wrote is on it,
      // including the mistake she just rolled back past.
      const history = await mcp.call('get_history', { short_code: code });
      const versions = [...history.matchAll(/v(\d+)/g)].map((m) => Number(m[1]));
      expect(Math.max(...versions)).toBeGreaterThanOrEqual(6);
      expect(history).toContain(bob.credentials.email.split('@')[0]);
      // And the repaired task is findable by what it says now, not by
      // what it said when it was wrong.
      const found = await mcp.call('search', { q: '45 days' });
      expect(found).toContain(code);
      return {
        content_now: task.content.slice(0, 60),
        versions_on_the_ledger: Math.max(...versions),
        found_by_current_text: true,
        mistake_still_on_the_record: true,
      };
    });

    await step(alice, 'reads the same episode from the CLI: the activity of the item, and the diff of her fix', async () => {
      const cli = await alice.cli();
      // KAIROS-T-0592: `kairos activity --item` takes the short code, and
      // `tasks diff` compares one version with the version before it.
      const feed = await cli.json(['activity', '--item', code]);
      expect(feed.items.length).toBeGreaterThan(0);
      for (const row of feed.items) expect(row.entity_short_code).toBe(code);
      const diff = await cli.ok(['tasks', 'diff', code, String(goodVersion)]);
      expect(diff).toContain(`+++ ${code} v${goodVersion} (`);
      // goodVersion is the version of her edit_item fix: 90 days → 45 days.
      expect(diff).toContain('-Sweep history older than 90 days.');
      expect(diff).toContain('+Sweep history older than 45 days.');
      return { activity_rows: feed.items.length, diff_of: `v${goodVersion - 1} -> v${goodVersion}` };
    });

    await step(bob, 'finds the episode in the activity feed, filtered to the item', async () => {
      const page = await bob.gui();
      await page.goto('/activity');
      const filters = page.getByRole('group', { name: 'Filters' });
      // KAIROS-T-0584: the field is an item picker now. A full short code
      // opens no picker; Apply resolves the code to the item.
      await filters.getByLabel('Item (code or words)').fill(code);
      await filters.getByRole('button', { name: 'Apply' }).click();
      await expect(page.getByRole('button', { name: code }).first()).toBeVisible({ timeout: 15_000 });
      // The new item is near the top of the whole feed too: wait until the
      // filter has applied, so that the feed has titles and each title is the
      // item.
      const feedRows = page.locator('.kairos-feed__group');
      await expect
        .poll(async () => {
          const all = await feedRows.count();
          const other = await feedRows.filter({ hasNotText: code }).count();
          return all > 0 && other === 0;
        })
        .toBe(true);
      const rows = await page.locator('.kairos-feed__entries > li').count();
      return { filtered_to: code, entries: rows };
    });
  },
);
