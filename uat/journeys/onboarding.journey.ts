// J1 — "An organisation is set up and a new engineer finds their team"
// (KAIROS-I-0011 D4). alice, the org admin, sets a team up from the CLI:
// team → member → repository → coding agent. bob, the new member, finds it
// all in the GUI; the agent finds it over MCP. Provisioning a tenant is
// compose-only (needs a deployment-admin token and a throwaway tenant).
import { expect } from '@playwright/test';
import { teamFixture } from '../fixtures/team';
import type { Persona } from '../personas';
import { named } from '../run/context';
import { journey, step } from '../run/narrate';
import { cardIn, openBoard, openTeam, panel } from '../surfaces/gui';

journey(
  'onboarding',
  'An organisation is set up and a new engineer finds their team',
  { humans: ['alice', 'bob'] },
  async ({ cast, ledger }) => {
    const alice = cast.human('alice');
    // The new hire is a real second human when one is configured; the
    // seed has none, so bob plays the part and the report says so.
    const newhire = cast.hasHuman('newhire') ? cast.human('newhire') : cast.human('bob');
    if (newhire.name !== 'newhire') await newhire.token();
    const team = teamFixture(alice, ledger, 'mobile');

    await step.composeOnly(alice, 'provisions a new tenant as deployment admin', 'needs a deployment-admin token and a throwaway tenant', async () => {
      const cli = await alice.cli();
      const slug = named('tenant').replace(/[^a-z0-9_-]/g, '-');
      const created = await cli.json(['admin', 'tenants', 'create', '--slug', slug, '--name', `UAT tenant ${slug}`]);
      ledger.add({
        kind: 'tenant',
        label: slug,
        delete: async () => { await cli.ok(['admin', 'tenants', 'delete', slug, '--confirm']); },
      });
      const listed = await cli.json(['admin', 'tenants', 'list', '--limit', '100']);
      const slugs = (listed.items ?? listed).map((t: any) => t.slug);
      expect(slugs).toContain(slug);
      return { tenant: slug, initial_admin: created.initial_admin?.email ?? created.initial_admin };
    });

    await step(alice, 'creates a stream-aligned team from the CLI and finds its delivery board scaffolded', async () => {
      const observed = await team.createTeam();
      expect(observed.columns as string[]).toContain('Backlog');
      expect(observed.transitions as number).toBeGreaterThan(0);
      return observed;
    });

    await step(alice, `adds ${newhire.name} to the team`, async () => {
      const cli = await alice.cli();
      const members = await cli.json(['members', 'list', '--limit', '100']);
      const user = (members.items ?? members).find((m: any) => m.email === newhire.credentials.email);
      expect(user, `${newhire.credentials.email} is an org member`).toBeTruthy();
      await team.addMember(user.user_id);
      return { member: user.email, played_by: newhire.name === 'newhire' ? 'newhire' : 'bob (no newhire persona configured)' };
    });

    await step(newhire, 'sees the team and its board in `kairos whoami`', async () => {
      const cli = await newhire.cli();
      const me = await cli.json(['whoami']);
      const mine = (me.teams as any[]).map((t) => t.slug);
      expect(mine).toContain(team.fixture.teamSlug);
      return { teams: mine, implicit: me.implicit };
    });

    await step(alice, 'registers the team\'s repository with a "how to work here" description', async () => {
      const observed = await team.registerRepository();
      expect(observed.owner).toBe(team.fixture.teamSlug);
      return observed;
    });

    await step(alice, 'creates a coding-agent service account on the team and mints its key (shown once)', async () => {
      const observed = await team.createAgent();
      expect(team.fixture.apiKey).toMatch(/^kairos_sk_/);
      return observed;
    });

    await step(newhire, 'logs into the GUI and finds the team under My teams with its repository', async () => {
      const page = await newhire.gui();
      const nav = page.locator('.kairos-nav__section', { hasText: 'My teams' });
      await expect(nav.getByRole('link', { name: `UAT mobile (${team.fixture.teamSlug})` })).toBeVisible();
      await openTeam(page, team.fixture.teamSlug!);
      const repos = panel(page, 'Repositories');
      await expect(repos.locator(`[data-repo="${team.fixture.repoSlug}"]`)).toBeVisible();
      await expect(repos.locator(`[data-repo="${team.fixture.repoSlug}"]`)).toContainText(team.fixture.repoFullName!);
      // The "how to work here" blurb the agent reads is visible to the humans too.
      await expect(repos.locator(`[data-repo="${team.fixture.repoSlug}"] .kairos-team__repo-description`)).toContainText('flutter test');
      await page.goto(`/boards/${team.fixture.boardSlug}`);
      await expect(page.locator('.kairos-board__column-head', { hasText: 'Backlog' }).first()).toBeVisible();
      const cards = await page.locator('article.kairos-card').count();
      return { team_page: `/teams/${team.fixture.teamSlug}`, board: team.fixture.boardSlug, cards_on_board: cards };
    });

    const agent = cast.agent('agent', team.done().apiKey);
    await step(agent, 'introduces itself over MCP and sees its team, its repository and file_backlog', async () => {
      const mcp = await agent.mcp();
      const text = await mcp.call('whoami');
      expect(text).toContain(`- ${team.fixture.teamSlug} —`);
      expect(text).toContain(`- ${team.fixture.repoSlug} — ${team.fixture.repoFullName} (owner: ${team.fixture.teamSlug})`);
      expect(text).toContain('file_backlog');
      const repo = await mcp.call('get_repository', { repository: team.fixture.repoSlug });
      expect(repo).toContain('flutter test');
      return {
        implicit: text.match(/- implicit[^:]*: ([a-z_, ]+)/)?.[1]?.trim(),
        description_seen: 'yes',
      };
    });

    // The next team is set up by an admin agent, not by alice's hands
    // (KAIROS-T-0337, "Run an admin agent"): she grants it
    // manage_structure on the organization from the CLI, it builds the
    // team over MCP, and she takes the grant back when it is done.
    let adminAgent: Persona | undefined;
    let structureGrant = '';
    const deskSlug = named('desk');
    const deskPrefix = `U${`uat${deskSlug}`.replace(/[^a-z0-9]/gi, '').slice(-9)}`.toUpperCase();
    await step(alice, 'makes an admin agent and grants it manage_structure on the organization (`kairos grants`)', async () => {
      const cli = await alice.cli();
      const api = await alice.api();
      const sa = await cli.json(['service-accounts', 'create', '--name', named('admin-agent')]);
      ledger.add({
        kind: 'service-account',
        label: sa.name,
        delete: async () => { await api.delete(`/api/service-accounts/${sa.id}`); },
      });
      const key = await cli.json(['keys', 'create', '--service-account', sa.id, '--name', 'uat-run']);
      ledger.add({
        kind: 'api-key',
        label: key.prefix ?? key.id,
        delete: async () => { await api.delete(`/api/service-accounts/${sa.id}/keys/${key.id}`); },
      });
      const grant = await cli.json(['grants', 'add', '--user', sa.id]);
      structureGrant = grant.id;
      ledger.add({
        kind: 'structure-grant',
        label: `manage_structure for ${sa.name}`,
        delete: async () => { await api.delete(`/api/structure-grants/${grant.id}`); },
      });
      const listed = (await cli.json(['grants', 'list'])).items as any[];
      const mine = listed.find((g) => g.id === grant.id);
      expect(mine, 'the grant is listed').toBeTruthy();
      expect(mine.scope).toBe('organization');
      adminAgent = cast.agent('admin-agent', key.key);
      return { service_account: sa.name, capability: 'manage_structure', scope: mine.scope };
    });

    await step(adminAgent!, 'creates the next team over MCP, gives it a strategy board, a member and a guest grant', async () => {
      const mcp = await adminAgent!.mcp();
      const api = await alice.api();
      const created = await mcp.call('create_team', {
        name: `UAT desk (${deskSlug})`,
        slug: deskSlug,
        code_prefix: deskPrefix,
      });
      expect(created).toContain(`Created team ${deskSlug}`);
      expect(created).toContain(`Delivery board: ${deskSlug}-delivery`);
      const team = await api.teamBySlug(deskSlug);
      ledger.add({
        kind: 'team',
        label: deskSlug,
        delete: async () => { await api.delete(`/api/teams/${team.id}`); },
      });
      const board = await mcp.call('create_board', {
        name: `UAT desk strategy (${deskSlug})`,
        slug: `${deskSlug}-strategy`,
        board_level: 'strategy',
        code_prefix: deskPrefix,
        team: deskSlug,
      });
      expect(board).toContain(`Created board ${deskSlug}-strategy`);
      const added = await mcp.call('add_team_member', { team: deskSlug, user: newhire.credentials.email });
      expect(added).toContain(`to the team ${deskSlug}`);
      // carol works on the desk's board without joining the team: a grant.
      const carol = cast.human('carol');
      const granted = await mcp.call('grant_capability', {
        user: carol.credentials.email,
        capability: 'manage_tasks',
        board: `${deskSlug}-delivery`,
      });
      expect(granted).toContain(`Granted manage_tasks on the board ${deskSlug}-delivery`);
      const delivery = await api.boardBySlug(`${deskSlug}-delivery`);
      const members = (await api.get(`/api/boards/${delivery.id}/members`)) as any[];
      const hers = members.find((m: any) => m.email === carol.credentials.email);
      expect(hers.capabilities).toContain('manage_tasks');
      ledger.add({
        kind: 'board-grant',
        label: `${carol.credentials.email} on ${deskSlug}-delivery`,
        delete: async () => { await api.delete(`/api/boards/${delivery.id}/members/${hers.user_id}`); },
      });
      return {
        team: deskSlug,
        boards: [`${deskSlug}-delivery`, `${deskSlug}-strategy`],
        member: newhire.credentials.email,
        guest_grant: `${carol.credentials.email}: manage_tasks`,
      };
    });

    await step(alice, 'takes the grant back when the work is done, and the admin agent is refused the next team', async () => {
      const cli = await alice.cli();
      await cli.ok(['grants', 'remove', structureGrant, '--confirm']);
      const listed = (await cli.json(['grants', 'list'])).items as any[];
      expect(listed.map((g) => g.id)).not.toContain(structureGrant);
      const refused = await (await adminAgent!.mcp()).refused('create_team', {
        name: 'UAT one more team',
        slug: named('desk2'),
        code_prefix: `${deskPrefix.slice(0, 9)}X`,
      });
      expect(refused).toContain('FORBIDDEN');
      expect(refused).toContain('manage_structure');
      return { revoked: structureGrant, refused: refused.split('\n')[0].slice(0, 140) };
    });

    // The other half of onboarding: a team can also be wound down, and
    // Kairos says exactly what is in the way (KAIROS-I-0012).
    let parked = '';
    await step(alice, 'parks a task on the new team\'s board, then is refused the team delete — it still owns the repository', async () => {
      const cli = await alice.cli();
      const created = await cli.json([
        'tasks', 'create', '--board', team.fixture.boardId!, '--title', named('task: pilot build pipeline'),
      ]);
      parked = created.short_code;
      const api = await alice.api();
      ledger.add({ kind: 'task', label: parked, delete: async () => { await api.delete(`/api/tasks/${parked}`); } });
      const res = await api.raw('DELETE', `/api/teams/${team.fixture.teamId}`);
      expect(res.status).toBe(409);
      const message = res.body?.error?.message ?? '';
      expect(message).toContain(team.fixture.repoSlug!);
      return { parked, status: res.status, message: message.slice(0, 150) };
    });

    await step(alice, 're-homes the repository to platform, and is refused again — now the board names the card in the way', async () => {
      const cli = await alice.cli();
      const rehomed = await cli.json(['repos', 'update', team.fixture.repoSlug!, '--team', 'platform']);
      expect(rehomed.team?.slug ?? rehomed.team_id).toBeTruthy();
      const api = await alice.api();
      const res = await api.raw('DELETE', `/api/teams/${team.fixture.teamId}`);
      expect(res.status).toBe(422);
      const message = res.body?.error?.message ?? '';
      expect(message).toContain(parked);
      expect(res.body?.error?.details?.items).toContain(parked);
      return {
        repository_now_owned_by: 'platform',
        status: res.status,
        blocked_by: res.body?.error?.details?.items,
        message: message.slice(0, 150),
      };
    });

    await step(alice, 'moves the card to the platform board, which clears the way', async () => {
      const cli = await alice.cli();
      const moved = await cli.json(['tasks', 'move', parked, '--to-board', 'platform-delivery']);
      const api = await alice.api();
      const board = await api.get(`/api/boards/${moved.board_id}`);
      expect(board.slug).toBe('platform-delivery');
      return {
        task: parked,
        now_on: board.slug,
        column: board.columns.find((c: any) => c.id === moved.column_id)?.name,
      };
    });

    await step(newhire, 'sees the moved task arrive on the platform board without reloading', async () => {
      const page = await newhire.gui();
      await openBoard(page, 'platform-delivery');
      await expect(cardIn(page, 'Backlog', parked)).toBeVisible({ timeout: 15_000 });
      return { task: parked, board: 'platform-delivery', column: 'Backlog' };
    });
    // Teardown (ledger, reverse order): the moved task → key → service
    // account → repository → team. The team delete now SUCCEEDS: its board
    // is clear and it owns nothing — the whole point of KAIROS-I-0012.
    // (A teardown failure would be reported in this journey's report.)
  },
);
