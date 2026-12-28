// KAIROS-A-0094 — a team or the organization owns a document, and the
// document impacts a repository.
//
// The model (KAIROS-T-0893):
//
//   document -> team, or the organization    THE OWNER. Its members have the
//                                            right to write.
//   document -> repository, by `impacts`     What the document is ABOUT. It
//                                            gives no right.
//
// Three journeys (login as alice, org admin of the demo tenant):
//
//   1. the vision of a repository, from the GUI: on the page of the team
//      that owns `payments-api`, "New document" makes a document from the
//      template "Product Vision". The owner picker starts with no
//      owner; the user selects the team as its owner. The document has an impacts link to the repository. The
//      page of the document shows the owner and the link, and no
//      column. The team page and the page Admin, Repositories show the
//      document for the repository;
//   2. the impacts links on the page of the document: add a link to a
//      second repository, and remove it;
//   3. each document has an owner: a create with no owner, and a create
//      with a board, is refused and the refusal says what to send; the
//      "New document" dialog of an item page has an owner picker that
//      starts with no owner; the last `supports` edge can go and the
//      owner stays; the owner panel gives the document to a different
//      team and to the organization, and has no control that removes the
//      owner.
//
// **Fixture discipline.** The suite is serial over ONE seeded stack, and
// other specs count boards and cards. This spec makes no board and no
// card but one task, and each item that it makes is archived at the end.
// A document is not a card: it is on no board view.

import { test, expect, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createItem } from '../helpers/api';
import { itemMoreItem } from '../helpers/shell';
import { openRow } from '../helpers/admin';

const SERVER = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
// Per-run suffix: a retry makes documents with new titles.
const RUN = Date.now().toString(36);
const OWNER_TEAM = 'platform';
const TEAM_BOARD = 'platform-delivery';
const REPOSITORY = 'payments-api';
const SECOND_REPOSITORY = 'platform-infra';

const bearer = (token: string) => ({ authorization: `Bearer ${token}` });

async function call(
  token: string,
  method: string,
  path: string,
  body?: unknown,
): Promise<{ status: number; body: any }> {
  const res = await fetch(SERVER + path, {
    method,
    headers: body
      ? { ...bearer(token), 'content-type': 'application/json' }
      : bearer(token),
    body: body ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  return { status: res.status, body: text ? JSON.parse(text) : null };
}

async function api(
  token: string,
  method: string,
  path: string,
  body?: unknown,
): Promise<any> {
  const res = await call(token, method, path, body);
  if (res.status < 200 || res.status >= 300) {
    throw new Error(`${method} ${path} -> ${res.status}: ${JSON.stringify(res.body)}`);
  }
  return res.body;
}

// The title must match in full.
const panel = (page: Page, title: string) =>
  page.locator('.cl-panel', {
    has: page.locator('.cl-panel__title', {
      hasText: new RegExp(`^${title.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}$`),
    }),
  });

async function login(page: Page): Promise<void> {
  await page.goto('/');
  await page.waitForSelector('#login', { timeout: 30_000 });
  await page.fill('#login', 'alice@kairos.test');
  await page.fill('#password', 'alice-password');
  await page.click('#submit-login');
  await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), {
    timeout: 30_000,
  });
}

/** The short code in the URL of an item page. */
function codeOf(page: Page): string {
  const match = new URL(page.url()).pathname.match(/^\/items\/([A-Z0-9-]+)$/);
  if (!match) throw new Error(`not an item page: ${page.url()}`);
  return match[1];
}

test('the vision of a repository: owner, impacts link, repository pages', async ({
  page,
}) => {
  // The API token FIRST (see repositories.spec.ts).
  const token = await mintToken();
  const title = `The vision of payments-api ${RUN}`;
  const team = await api(token, 'GET', `/api/teams/${OWNER_TEAM}`);
  let code = '';

  await test.step('login via Dex as alice', () => login(page));

  await test.step('the team page makes a document for the repository', async () => {
    await page.goto('/teams/platform');
    const row = panel(page, 'Repositories').locator(`[data-repo="${REPOSITORY}"]`);
    await expect(row).toBeVisible();
    await row.getByRole('button', { name: 'New document' }).click();

    const form = page.locator('[data-testid="repository-document-form"]');
    await expect(form).toBeVisible();
    // The first value of the template: the template of a product vision.
    const template = form.locator('[data-testid="repository-document-template"]');
    await expect(template.locator('option:checked')).toHaveText('Product Vision');
    // COLLIERY-T-1836: the test id is on the Aurora field; the control is
    // the select in it. The owner picker starts with no owner, and the
    // create button is disabled until the user selects one.
    const owner = form.locator('[data-testid="repository-document-owner"] select');
    await expect(owner).toHaveValue('');
    await expect(owner.locator('option:checked')).toHaveText('Select the owner');
    const create = form.getByRole('button', { name: 'Create document' });
    await expect(create).toBeDisabled();
    await owner.selectOption(OWNER_TEAM);
    await expect(create).toBeEnabled();

    // A title is necessary.
    await create.click();
    await expect(form).toContainText('The title is empty. Write a title.');

    await form
      .locator('.cl-field', { hasText: 'Document title' })
      .locator('input')
      .fill(title);
    await form.getByRole('button', { name: 'Create document' }).click();
    // The document takes the prefix of its owner team.
    await page.waitForURL(/\/items\/PLATFORM-D-\d+$/, { timeout: 30_000 });
    code = codeOf(page);
  });

  await test.step('the page of the document shows the owner and the link', async () => {
    await expect(page.locator('.cl-pageheader, body')).toContainText(title);
    const owner = page.locator('[data-testid="doc-owner"]');
    await expect(owner).toContainText(team.name);
    await expect(owner.locator(`a[href="/teams/${OWNER_TEAM}"]`)).toBeVisible();
    await expect(owner).toContainText('Each member of the team can write it.');
    // A document has no column and no transition: the panel of a card is
    // not on the page.
    await expect(panel(page, 'Board')).toHaveCount(0);
    await expect(page.locator('[data-testid="move-board"]')).toHaveCount(0);

    const impacts = page.locator('[data-testid="impacts"]');
    await expect(impacts.locator(`[data-impact="${REPOSITORY}"]`)).toBeVisible();
  });

  await test.step('the server has the same: owner, impacts, document type', async () => {
    const document = await api(token, 'GET', `/api/documents/${code}`);
    expect(document.team_id).toBe(team.id);
    // The template gave the sections. The page shows the text in its
    // editor, where a text check of the page cannot read it.
    expect(document.content).toContain('## Success Criteria');
    expect(document.impacts.map((impact: any) => impact.repository.slug)).toEqual([
      REPOSITORY,
    ]);
    const relationships = await api(token, 'GET', `/api/documents/${code}/relationships`);
    expect(relationships.incoming).toEqual([]);
    const detail = await api(token, 'GET', `/api/repositories/${REPOSITORY}`);
    expect(detail.impacted_by).toContainEqual({
      short_code: code,
      title,
      entity_type: 'document',
      document_type: 'vision',
      lifecycle: 'draft',
      column: null,
    });
  });

  await test.step('the document is not a card of the board of its owner', async () => {
    await page.goto(`/boards/${TEAM_BOARD}`);
    await expect(page.locator('article.kairos-card').first()).toBeVisible();
    await expect(page.locator('body')).not.toContainText(title);
  });

  await test.step('the team page shows the document for the repository', async () => {
    await page.goto('/teams/platform');
    const row = panel(page, 'Repositories').locator(`[data-repo="${REPOSITORY}"]`);
    await row.getByRole('button', { name: 'Show documents' }).click();
    const listed = row.locator(`[data-testid="repository-documents"] [data-impacting="${code}"]`);
    await expect(listed).toBeVisible();
    await expect(listed).toContainText(title);
    await expect(listed).toContainText('vision');
    await expect(listed).toContainText('draft');
    // The second repository of the team has no document.
    const other = panel(page, 'Repositories').locator(
      `[data-repo="${SECOND_REPOSITORY}"]`,
    );
    await other.getByRole('button', { name: 'Show documents' }).click();
    await expect(other.locator('[data-testid="repository-documents"]')).toContainText(
      'No document and no ADR impacts this repository.',
    );
    // The link of the row opens the document.
    await listed.getByRole('link').click();
    await page.waitForURL(new RegExp(`/items/${code}$`));
  });

  await test.step('the page Admin, Repositories shows the document too', async () => {
    await page.goto('/admin/repositories');
    const row = page.locator(`[data-repo="${REPOSITORY}"]`);
    await expect(row).toBeVisible();
    await openRow(row);
    await row.getByRole('button', { name: 'Show documents' }).click();
    await expect(row.locator(`[data-impacting="${code}"]`)).toContainText(title);
  });

  await test.step('add an impacts link, and remove it', async () => {
    await page.goto(`/items/${code}`);
    const impacts = page.locator('[data-testid="impacts"]');
    const add = impacts.locator('[data-testid="impacts-add"]');
    // KAIROS-T-0618: the repositories load when the control opens.
    await add.getByRole('button', { name: 'Add a repository' }).click();
    await expect(add.locator('select')).toBeVisible();
    // The picker offers the repositories that the document does not
    // impact now.
    await expect(
      add.locator(`select option[value="${REPOSITORY}"]`),
    ).toHaveCount(0);
    await add.locator('select').selectOption(SECOND_REPOSITORY);
    await add.getByRole('button', { name: 'Add impacts link' }).click();
    await expect(impacts.locator(`[data-impact="${SECOND_REPOSITORY}"]`)).toBeVisible();
    await expect(impacts.locator(`[data-impact="${REPOSITORY}"]`)).toBeVisible();

    await impacts
      .locator(`[data-impact="${SECOND_REPOSITORY}"]`)
      .getByRole('button', { name: 'Remove' })
      .click();
    await expect(impacts.locator(`[data-impact="${SECOND_REPOSITORY}"]`)).toHaveCount(0);
    await expect(impacts.locator(`[data-impact="${REPOSITORY}"]`)).toBeVisible();

    const document = await api(token, 'GET', `/api/documents/${code}`);
    expect(document.impacts.map((impact: any) => impact.repository.slug)).toEqual([
      REPOSITORY,
    ]);
    // The links are not content: the document has its first version.
    expect(document.version).toBe(1);
  });

  // Nothing visible stays behind. The archive removes no link.
  await api(token, 'DELETE', `/api/documents/${code}`);
  const archived = await api(token, 'GET', `/api/documents/${code}/impacts`);
  expect(archived.impacts.map((impact: any) => impact.repository.slug)).toEqual([
    REPOSITORY,
  ]);
  const detail = await api(token, 'GET', `/api/repositories/${REPOSITORY}`);
  expect(detail.impacted_by.map((item: any) => item.short_code)).not.toContain(code);
});

test('each document has an owner, and the last supports edge can go', async ({
  page,
}) => {
  const token = await mintToken();
  const board = await api(token, 'GET', `/api/boards/${TEAM_BOARD}`);
  const team = await api(token, 'GET', `/api/teams/${OWNER_TEAM}`);
  const web = await api(token, 'GET', '/api/teams/web');
  const task = await api(token, 'POST', '/api/tasks', {
    board_id: board.id,
    title: `E2E: the item that documents support ${RUN}`,
  });
  const made: string[] = [];

  await test.step('a create with no owner, or with a board, is refused and says what to send', async () => {
    const body = {
      title: `E2E: a document with no owner ${RUN}`,
      parent_short_code: task.short_code,
    };
    const refused = await call(token, 'POST', '/api/documents', body);
    expect(refused.status).toBe(422);
    expect(refused.body.error.code).toBe('VALIDATION');
    expect(refused.body.error.details.field).toBe('team');
    const board = await call(token, 'POST', '/api/documents', { ...body, board: TEAM_BOARD });
    expect(board.status).toBe(422);
    expect(board.body.error.details.did_you_mean).toBe('team');
    for (const said of [refused, board]) {
      expect(said.body.error.message).toContain('team');
      expect(said.body.error.message).toContain('organization');
    }
  });

  const owned = await createItem(SERVER, token, 'documents', {
    title: `E2E: a document that names a team ${RUN}`,
    content: 'The team that it names is its owner.',
    team: OWNER_TEAM,
    parent_short_code: task.short_code,
  });
  made.push(owned.short_code);
  expect(owned.team_id).toBe(team.id);

  await test.step('login via Dex as alice', () => login(page));

  await test.step('the New document dialog of an item names the owner', async () => {
    await page.goto(`/items/${task.short_code}`);
    await (await itemMoreItem(page, 'New document')).click();
    const owner = page.locator('[data-testid="create-document-owner"] select');
    // The picker starts with no owner, and the create button is disabled
    // until the user selects one.
    await expect(owner).toHaveValue('');
    await expect(owner.locator('option:checked')).toHaveText('Select the owner');
    const create = page.getByRole('button', { name: 'Create document' });
    await page
      .locator('.cl-field', { hasText: 'Document title' })
      .locator('input')
      .fill(`E2E: a document from the dialog ${RUN}`);
    await expect(create).toBeDisabled();
    await owner.selectOption(OWNER_TEAM);
    await create.click();
    await page.waitForURL(/\/items\/PLATFORM-D-\d+$/, { timeout: 30_000 });
    const code = codeOf(page);
    made.push(code);
    const document = await api(token, 'GET', `/api/documents/${code}`);
    expect(document.team_id).toBe(team.id);
  });

  const manage = () => panel(page, 'Manage links');
  const edge = (code: string) =>
    // The row is the group that has the label AND the button. The label
    // is in an inner group of its own.
    manage()
      .locator('.cl-group', {
        has: page.locator('.cl-pill', { hasText: `supports ← ${code}` }),
      })
      .filter({ has: page.getByRole('button', { name: 'Unlink' }) })
      .last();

  await test.step('the last supports edge can go, and the owner stays', async () => {
    await page.goto(`/items/${owned.short_code}?view=graph`);
    await expect(manage()).toContainText(`supports ← ${task.short_code}`);
    await edge(task.short_code).getByRole('button', { name: 'Unlink' }).click();
    // KAIROS-T-0309: the text "Unlinked ..." stays when the graph and the
    // list read the edges again. Before, the page built the panel again
    // and the text went before the test could read it.
    await expect(manage()).toContainText('No edges on this item yet.');
    await expect(manage()).toContainText(`Unlinked supports ← ${task.short_code}.`);
    const relationships = await api(
      token,
      'GET',
      `/api/documents/${owned.short_code}/relationships`,
    );
    expect(relationships.incoming).toEqual([]);
    const document = await api(token, 'GET', `/api/documents/${owned.short_code}`);
    expect(document.team_id).toBe(team.id);
  });

  await test.step('the owner panel changes the owner, and cannot remove it', async () => {
    await page.goto(`/items/${owned.short_code}`);
    const owner = page.locator('[data-testid="doc-owner"]');
    await expect(owner).toContainText(team.name);
    await expect(owner.getByRole('button', { name: 'Remove' })).toHaveCount(0);
    const control = owner.locator('[data-testid="doc-owner-control"]');
    const give = async (label: string) => {
      // KAIROS-T-0618: the teams load when the control opens.
      await control.getByRole('button', { name: 'Change owner' }).click();
      await control.locator('select').selectOption({ label });
      await control.getByRole('button', { name: 'Set owner' }).click();
    };
    await give(web.name);
    await expect(owner.locator('a[href="/teams/web"]')).toBeVisible();
    let document = await api(token, 'GET', `/api/documents/${owned.short_code}`);
    expect(document.team_id).toBe(web.id);
    // alice is an organization admin, so the organization is an option.
    await give('The organization');
    await expect(owner).toContainText('Only an organization admin can write it.');
    document = await api(token, 'GET', `/api/documents/${owned.short_code}`);
    expect(document.team_id ?? null).toBeNull();
    const refused = await call(token, 'PATCH', `/api/documents/${owned.short_code}/owner`, {
      team: null,
    });
    expect(refused.status).toBe(422);
    expect(refused.body.error.details.field).toBe('team');
  });

  // Nothing visible stays behind.
  for (const code of made) {
    await api(token, 'DELETE', `/api/documents/${code}`);
  }
  await api(token, 'DELETE', `/api/tasks/${task.short_code}`);
});
