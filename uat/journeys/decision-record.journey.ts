// J10 — "A decision is made, then superseded" (KAIROS-I-0014).
//
// J2 creates one ADR from the CLI and never opens it again, so two things
// nothing walks: the state of an ADR (draft, decided, superseded;
// KAIROS-A-0095) and the `supersedes` edge, which is the only relationship
// type whose whole purpose is to say "this used to be true".
//
// The story runs the arc: the team records a decision, makes it, hangs the
// work that implements it underneath — and months later (minutes here)
// replaces it. The replacement has to leave BOTH records readable and the
// link between them visible from either end, because an architecture decision
// nobody can trace backwards is just a wiki page.
import { expect, type Locator, type Page } from '@playwright/test';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { named } from '../run/context';
import { journey, step } from '../run/narrate';
import { openItem, panel } from '../surfaces/gui';
import { shortCodes } from '../surfaces/mcp';

/** A PNG of 1 pixel: the diagram of the rollout note. */
const DIAGRAM_PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAwS2OUAAAAABJRU5ErkJggg==',
  'base64',
);

/** The Relationships-panel group with a given label ("supersedes", "parent"). */
function relationshipGroup(page: Page, label: string): Locator {
  return panel(page, 'Relationships').locator('.kairos-relationships__group', { hasText: label });
}

journey(
  'decision-record',
  'A decision is made, and later superseded',
  { humans: ['alice', 'bob'] },
  async ({ cast, ledger }) => {
    const alice = cast.human('alice');
    const bob = cast.human('bob');
    const api = await alice.api();
    // The initiative the decision is about: the first real (non-bucket)
    // one this deployment has, so the story never hard-codes a seed code.
    const initiatives = (await api.get('/api/initiatives?limit=100')).items ?? [];
    const initiative = initiatives.find((i: any) => !i.is_bucket)?.short_code as string;
    expect(initiative, 'the deployment has a non-bucket initiative').toBeTruthy();

    let decision = '';
    let replacement = '';
    let note = '';

    await step(bob, 'starts to write the decision down, and is told architecture decisions are not his to record', async () => {
      const mcp = await bob.mcp();
      // A member can read every ADR. One of the organization is not his to
      // write: only an admin writes it (KAIROS-A-0094).
      const refused = await mcp.refused('create_item', {
        item_type: 'adr',
        organization: true,
        title: named('decision: one queue for outbound email'),
        content: '## Decision\n\nOne outbound queue.\n',
      });
      expect(refused).toContain('FORBIDDEN');
      expect(refused).toContain('Only an organization admin');
      return { who: bob.credentials.email, refused_on: 'the organization', needs: 'the organization admin role' };
    });

    await step(alice, 'writes down the decision the team is about to argue about', async () => {
      const mcp = await alice.mcp();
      const created = await mcp.call('create_item', {
        item_type: 'adr',
        organization: true,
        title: named('decision: one queue for outbound email'),
        content:
          '## Context\n\nEvery service sends its own mail.\n\n'
          + '## Decision\n\nOne outbound queue, one template store.\n',
        decision_maker: alice.credentials.email,
      });
      [decision] = shortCodes(created);
      expect(decision, 'the ADR was created').toBeTruthy();
      ledger.add({
        kind: 'adr',
        label: decision,
        delete: async () => { await api.delete(`/api/adrs/${decision}`); },
      });
      const shown = await mcp.call('get_item', { short_code: decision });
      expect(shown).toContain('- state: draft');
      return { adr: decision, state: 'draft', decision_maker: alice.credentials.email };
    });

    await step(alice, 'tries to call it decided without a date, and is told what to send', async () => {
      const cli = await alice.cli();
      const refused = await cli.run(['adrs', 'decide', decision]);
      expect(refused.code).toBe(1);
      const said = refused.stderr + refused.stdout;
      expect(said).toContain('has no decision_date');
      expect(said).toContain('YYYY-MM-DD');
      // The page asks for the same two, and makes the mark.
      const page = await alice.gui();
      await openItem(page, decision);
      await expect(page.getByTestId('adr-state-badge')).toHaveText('draft');
      await page.getByTestId('adr-mark-decided').getByRole('button').click();
      const state = page.getByTestId('adr-state');
      await state.getByLabel('Decision maker').fill('The mail team');
      await state.getByLabel('Decision date').fill('2026-12-01');
      await state.getByRole('button', { name: 'Mark as decided' }).click();
      await expect(page.getByTestId('adr-state-badge')).toHaveText('decided', { timeout: 15_000 });
      const adr = await api.get(`/api/adrs/${decision}`);
      expect(adr.state).toBe('decided');
      expect(adr.decision_maker).toBe('The mail team');
      return { refused: 'no decision date', decided_by: adr.decision_maker, on: adr.decision_date };
    });

    await step(alice, 'hangs the decision off the initiative it was made for', async () => {
      // alice can edit the initiative, so the link rule lets her write the
      // edge (COLLIERY-T-0228). Until then `informs` needed the admin
      // role, and that was why alice did this and not bob.
      const mcp = await alice.mcp();
      const linked = await mcp.call('link_items', {
        source: decision,
        target: initiative,
        relationship: 'informs',
      });
      expect(linked).toContain('informs');
      ledger.add({
        kind: 'relationship',
        label: `${decision} -[informs]-> ${initiative}`,
        delete: async () => {
          await mcp.call('unlink_items', {
            source: decision,
            target: initiative,
            relationship: 'informs',
          });
        },
      });
      return { adr: decision, informs: initiative };
    });

    await step(alice, 'writes the note that says how the decision gets implemented', async () => {
      const cli = await alice.cli();
      const doc = await cli.json([
        'documents', 'create',
        '--title', named('note: rolling out the outbound queue'),
        '--organization',
        '--parent', initiative,
        '--content', '# Rollout\n\nOne service at a time, starting with sign-up mail.\n',
      ]);
      note = doc.short_code;
      ledger.add({
        kind: 'document',
        label: note,
        delete: async () => { await api.delete(`/api/documents/${note}`); },
      });
      return { document: note, supports: initiative, lifecycle: doc.lifecycle ?? 'draft' };
    });

    await step(alice, 'has the words of the note checked before the team reads it', async () => {
      // KAIROS-T-0915: her agent checks the text with the tool, she checks
      // the file with the CLI, and the two find the same word.
      const mcp = await alice.mcp();
      const cli = await alice.cli();
      const first = 'Utilize the queue for the sign-up mail.\n';
      const better = 'Move the sign-up mail to the queue.\n';
      const found = await mcp.call('check_text', { text: first });
      expect(found).toContain('STE-V1');
      expect(found).toContain('Utilize');
      const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kairos-uat-note-'));
      try {
        const file = path.join(dir, 'rollout.md');
        fs.writeFileSync(file, first);
        const refused = await cli.run(['plain', 'check', file]);
        expect(refused.code).toBe(1);
        expect(refused.stdout).toContain('Utilize');
        fs.writeFileSync(file, better);
        expect(await cli.ok(['plain', 'check', file])).toContain('No finding.');
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
      expect(await mcp.call('check_text', { text: better })).toContain('No finding.');
      return { found: 'Utilize', by: ['check_text', 'kairos plain check'], after_the_change: 'no finding' };
    });

    await step(alice, 'puts the diagram of the queue in the note, and bob sees it', async () => {
      const cli = await alice.cli();
      const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kairos-uat-image-'));
      let markdown = '';
      try {
        const file = path.join(dir, 'queue.png');
        fs.writeFileSync(file, DIAGRAM_PNG);
        markdown = (await cli.ok(['images', 'upload', file, '--name', 'The outbound queue'])).trim();
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
      expect(markdown).toMatch(/^!\[The outbound queue\]\(\/images\/[^)]+\)$/);
      await cli.ok([
        'documents', 'edit', note,
        '--content', `# Rollout\n\nMove the sign-up mail to the queue.\n\n${markdown}\n`,
      ]);
      const page = await bob.gui();
      await openItem(page, note);
      const image = page.locator('.kairos-markdown img[src^="/images/"]');
      await expect(image).toHaveCount(1, { timeout: 15_000 });
      // The browser gets the image with bob's session, and can draw it.
      await expect
        .poll(() => image.evaluate((img) => (img as HTMLImageElement).naturalWidth), { timeout: 15_000 })
        .toBeGreaterThan(0);
      return { document: note, image: markdown, seen_by: 'bob' };
    });

    await step(alice, 'publishes the note — and finds the decision itself has no such switch', async () => {
      const page = await alice.gui();
      await openItem(page, note);
      await expect(page.locator('.kairos-lifecycle-badge')).toContainText('lifecycle: draft');
      const lifecycle = panel(page, 'Lifecycle');
      await lifecycle.locator('select').selectOption({ label: 'published' });
      await lifecycle.getByRole('button', { name: 'Set', exact: true }).click();
      await expect(page.locator('.kairos-lifecycle-badge')).toContainText('lifecycle: published', {
        timeout: 15_000,
      });
      // The two axes are easy to confuse and the product keeps them apart:
      // a DOCUMENT has an editorial lifecycle; an ADR has a state, and it is
      // offered no lifecycle control at all.
      await openItem(page, decision);
      await expect(panel(page, 'Lifecycle')).toHaveCount(0);
      await expect(page.locator('.kairos-lifecycle-badge')).toHaveCount(0);
      return {
        document: note,
        document_lifecycle: 'published',
        adr: decision,
        adr_has_lifecycle_control: false,
        adr_state: 'decided',
      };
    });

    await step(alice, 'sends the note back for review, and her agent publishes it again', async () => {
      // KAIROS-T-0555: the CLI and MCP set the lifecycle too. A document is
      // not on a board, so transition_item refuses it and names the tool.
      const cli = await alice.cli();
      const said = await cli.ok(['documents', 'lifecycle', note, '--to', 'review']);
      expect(said).toContain(`The document ${note} is review.`);
      const mcp = await alice.mcp();
      const refused = await mcp.refused('transition_item', { short_code: note, to_column: 'Published' });
      expect(refused).toContain('ITEM_NOT_ON_BOARD');
      expect(refused).toContain('set_lifecycle');
      const published = await mcp.call('set_lifecycle', { short_code: note, lifecycle: 'published' });
      expect(published).toBe(`Set the lifecycle of ${note} to published (was review).`);
      return { document: note, cli: 'published → review', mcp: 'review → published' };
    });

    await step(alice, 'months later, records the decision that replaces it', async () => {
      const mcp = await alice.mcp();
      const created = await mcp.call('create_item', {
        item_type: 'adr',
        organization: true,
        title: named('decision: the provider owns the outbound queue'),
        content:
          '## Context\n\nRunning our own queue cost more than it saved.\n\n'
          + '## Decision\n\nHand outbound mail to the provider.\n',
        decision_maker: alice.credentials.email,
      });
      [replacement] = shortCodes(created);
      expect(replacement).toBeTruthy();
      ledger.add({
        kind: 'adr',
        label: replacement,
        delete: async () => { await api.delete(`/api/adrs/${replacement}`); },
      });
      const cli = await alice.cli();
      await cli.ok(['adrs', 'decide', replacement, '--on', '2026-12-20']);
      return { adr: replacement, state: 'decided', replaces: decision };
    });

    await step(alice, 'sees that the record names the wrong person, and her agent corrects it', async () => {
      // KAIROS-T-0915: with no state, the tool corrects who decided and when;
      // the ADR stays decided.
      const mcp = await alice.mcp();
      const said = await mcp.call('set_adr_state', {
        short_code: replacement,
        decision_maker: 'The mail team',
      });
      expect(said).toContain(`Changed the decision of ${replacement}. Its state is decided.`);
      expect(said).toContain('The mail team decided it on 2026-12-20.');
      const adr = await api.get(`/api/adrs/${replacement}`);
      expect(adr.state).toBe('decided');
      expect(adr.decision_maker).toBe('The mail team');
      return { adr: replacement, decided_by: adr.decision_maker, on: adr.decision_date };
    });

    await step(alice, 'records that the new decision supersedes the old one, and the old one is superseded', async () => {
      const mcp = await alice.mcp();
      const linked = await mcp.call('link_items', {
        source: replacement,
        target: decision,
        relationship: 'supersedes',
      });
      expect(linked).toContain('supersedes');
      ledger.add({
        kind: 'relationship',
        label: `${replacement} -[supersedes]-> ${decision}`,
        delete: async () => {
          await mcp.call('unlink_items', {
            source: replacement,
            target: decision,
            relationship: 'supersedes',
          });
        },
      });
      const cli = await alice.cli();
      // The edge is the claim and the state follows it: nobody sets it.
      const listed = await cli.json(['adrs', 'list', '--limit', '100']);
      const rows: any[] = listed.items ?? listed;
      const state = (code: string) => rows.find((a) => a.short_code === code)?.state;
      expect(state(decision)).toBe('superseded');
      expect(state(replacement)).toBe('decided');
      const refused = await cli.run(['adrs', 'reopen', decision]);
      expect(refused.code).toBe(1);
      expect(refused.stderr + refused.stdout).toContain(replacement);
      return {
        edge: `${replacement} -[supersedes]-> ${decision}`,
        [decision]: 'superseded',
        [replacement]: 'decided',
      };
    });

    await step(alice, 'links the new decision to the initiative from the CLI, reads it, and removes the link', async () => {
      // KAIROS-T-0591: `kairos link` and `unlink` make each relationship,
      // and `show` lists the relationships from the side of the item. The
      // ADR is in the ledger, so a failed step leaves no edge after cleanup.
      const cli = await alice.cli();
      const made = await cli.ok(['link', initiative, 'supports', replacement]);
      expect(made).toContain(`${replacement} supports ${initiative}.`);
      const shown = await cli.ok(['adrs', 'show', replacement]);
      expect(shown).toContain(`supports: ${initiative} — `);
      expect(shown).toContain(`supersedes: ${decision} — `);
      const removed = await cli.ok(['unlink', initiative, 'supports', replacement]);
      expect(removed).toContain(`Kairos removed the link: ${initiative} -[supports]-> ${replacement}.`);
      const again = await cli.run(['unlink', initiative, 'supports', replacement]);
      expect(again.code).toBe(1);
      return {
        linked: `${initiative} -[supports]-> ${replacement}`,
        shown_from: replacement,
        unlinked: true,
      };
    });

    await step(bob, 'reads both decisions and can get from either one to the other', async () => {
      const page = await bob.gui();
      await page.goto('/search?entity_type=adr&state=superseded');
      await expect(page.locator(`[data-testid="search-hit"][data-code="${decision}"]`)).toBeVisible({
        timeout: 15_000,
      });
      await expect(
        page.locator(`[data-testid="search-hit"][data-code="${replacement}"]`),
      ).toHaveCount(0);

      await openItem(page, decision);
      await expect(
        relationshipGroup(page, 'superseded by').getByRole('link', { name: new RegExp(`^${replacement} — `) }),
      ).toBeVisible({ timeout: 15_000 });
      await openItem(page, replacement);
      await expect(
        relationshipGroup(page, 'supersedes').getByRole('link', { name: new RegExp(`^${decision} — `) }),
      ).toBeVisible({ timeout: 15_000 });

      // ADRs are never canvas nodes (the canvas is strategy/initiative/
      // task); the supersession shows up as supporting material instead.
      await panel(page, 'Relationships').getByRole('link', { name: 'Open the graph explorer' }).click();
      await page.waitForURL(new RegExp(`/items/${replacement}\\?view=graph`));
      const material = panel(page, 'Supporting material');
      await expect(material).toBeVisible({ timeout: 20_000 });
      await expect(material.getByText(`${replacement} → supersedes`)).toBeVisible();
      return {
        old: `${decision} (superseded) — superseded by ${replacement}`,
        new: `${replacement} (decided) — supersedes ${decision}`,
        both_still_readable: true,
      };
    });
  },
);
