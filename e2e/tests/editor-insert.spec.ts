// KAIROS-T-0905 — a person inserts what they need in the Write mode: blocks
// and sections with "/", people and items with "@", images, and a paste.
//
// The cast: alice (org admin) writes in a new task. bob gets a mention.
//
//   1. "/" has the blocks and the sections of the template of the item; the
//      section goes in as the template has it, with the keyboard alone
//   2. the list stays in the window, also at 390 px
//   3. "@" finds bob: the saved text has his mention, and he gets one
//      notification; it finds a document: the text has its code, and the
//      reader sees a link
//   4. a pasted image: Save and the modes wait for the upload, the editor
//      shows the image, and the saved text has its Markdown; a refused file
//      leaves no trace; an initiative takes no image
//   5. a paste from a web page is clean Markdown
//   6. a team page has the menu and the items, and no sections
//
// The editor tests (crates/kairos-web/editor/test/browser) have each block and
// each kind of paste.

import { test, expect, type Locator, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createItem, createTask, loadBoard, readEachPage, readTask, tryArchiveTask } from '../helpers/api';
import { cursorAfter, openWrite, writeArea } from '../helpers/editor';
import { editItem } from '../helpers/shell';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
const PNG =
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAwS2OUAAAAABJRU5ErkJggg==';
const IMAGE = /!\[shot\.png\]\(\/images\/[0-9a-f-]{36}\)/;

let token: string;
let code: string;
let errors: string[];

async function call(as: string, method: string, path: string): Promise<any> {
  const res = await fetch(`${GUI}${path}`, { method, headers: { authorization: `Bearer ${as}` } });
  if (!res.ok) throw new Error(`${method} ${path} -> ${res.status}: ${await res.text()}`);
  return res.json();
}

async function login(page: Page): Promise<void> {
  await page.goto('/');
  await page.waitForSelector('#login', { timeout: 30_000 });
  await page.fill('#login', 'alice@kairos.test');
  await page.fill('#password', 'alice-password');
  await page.click('#submit-login');
  await page.waitForURL((url) => url.pathname === '/', { timeout: 30_000 });
}

test.beforeEach(async ({ page }) => {
  token = await mintToken();
  const board = await loadBoard(GUI, token, (b) => b.slug === 'platform-delivery');
  const task = await createTask(GUI, token, {
    title: `Insert e2e ${Date.now()}`,
    boardId: board.id,
    content: '* a_b\n\nText.\n',
  });
  code = task.short_code;
  errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await login(page);
  await page.goto(`/items/${code}`);
  await editItem(page);
  await expect(writeArea(page)).toBeVisible();
});

test.afterEach(async () => {
  await tryArchiveTask(GUI, token, code);
  expect(errors).toEqual([]);
});

const options = (page: Page) => page.locator('.kairos-suggest').getByRole('option');
const option = (page: Page, text: string): Locator => options(page).filter({ hasText: text });
const saveButton = (page: Page) =>
  page.locator('.kairos-editor').getByRole('button', { name: 'Save', exact: true });

async function saved(page: Page): Promise<string> {
  const { version } = await readTask(GUI, token, code);
  await saveButton(page).click();
  await expect(page.locator('.kairos-editor').getByText(`editing v${version + 1}`)).toBeVisible();
  return (await readTask(GUI, token, code)).content;
}

async function newLine(page: Page): Promise<void> {
  await cursorAfter(page, 'Text.');
  await page.keyboard.press('Enter');
}

/** Paste as the browser does, with files (base64) and text. */
async function paste(page: Page, data: Record<string, string>, files: { name: string; base64: string }[] = []) {
  await writeArea(page).evaluate(
    (element, { data, files }) => {
      const clipboardData = new DataTransfer();
      for (const [type, text] of Object.entries(data)) clipboardData.setData(type, text);
      for (const { name, base64 } of files) {
        const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
        clipboardData.items.add(new File([bytes], name, { type: 'image/png' }));
      }
      element.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
    },
    { data, files },
  );
}

test('"/" inserts a block, and a section of the template', async ({ page }) => {
  const templates: any[] = await readEachPage(GUI, token, '/api/templates');
  const template = templates.find((t) => t.item_type === 'task' && t.task_type === 'task');
  const heading = /^## (.+)$/m.exec(template.content)![1];
  const from = template.content.indexOf(`## ${heading}`);
  const end = template.content.slice(from + 3).search(/^#/m);
  const section = template.content.slice(from, end < 0 ? undefined : from + 3 + end).trimEnd();

  await newLine(page);
  await page.keyboard.type('/');
  await expect(page.getByRole('listbox', { name: 'Insert' })).toBeVisible();
  await expect(option(page, 'Heading 1')).toHaveAttribute('aria-selected', 'true');
  await expect(option(page, heading)).toHaveCount(1);

  await test.step('the list stays in the window, also on a phone', async () => {
    for (const size of [{ width: 390, height: 600 }, { width: 1280, height: 720 }]) {
      await page.setViewportSize(size);
      for (let at = 0; at < 11; at++) await page.keyboard.press('ArrowDown');
      await expect
        .poll(async () => {
          const box = (await page.locator('.kairos-suggest').boundingBox())!;
          const active = (await page.locator('.kairos-suggest [aria-selected=true]').boundingBox())!;
          return (
            box.x >= 0 && box.y >= 0 && box.x + box.width <= size.width && box.y + box.height <= size.height &&
            active.y >= box.y - 1 && active.y + active.height <= box.y + box.height + 1
          );
        })
        .toBe(true);
    }
  });

  await page.keyboard.type(heading.split(' ')[0].toLowerCase());
  await expect(options(page).first()).toContainText(heading);
  await page.keyboard.press('Enter');
  expect(await saved(page)).toBe(`* a_b\n\nText.\n\n${section}\n`);

  await test.step('the section is not offered again', async () => {
    await newLine(page);
    await page.keyboard.type('/');
    await expect(option(page, 'Table')).toHaveCount(1);
    await expect(option(page, heading)).toHaveCount(0);
    await page.keyboard.press('Escape');
  });
});

test('"@" mentions a person once, and links an item', async ({ page }) => {
  const bob = await mintToken({ email: 'bob@kairos.test', password: 'bob-password' });
  const board = await loadBoard(GUI, token, (b) => b.slug === 'platform-delivery');
  const team = (await readEachPage(GUI, token, '/api/teams')).find((t) => t.delivery_board_id === board.id);
  const members: any[] = await call(token, 'GET', `/api/teams/${team.id}/members`);
  const bobName: string = members.find((m) => m.email === 'bob@kairos.test').user_name;
  const mentions = async () =>
    ((await call(bob, 'GET', '/api/me/notifications')).items as any[]).filter(
      (n) => n.kind === 'mention' && n.short_code === code,
    );
  const [doc] = await readEachPage(GUI, token, '/api/documents');

  await newLine(page);
  await page.keyboard.type('@bo');
  await expect(options(page).first()).toContainText(`@${bobName}`);
  await expect(options(page).first()).toContainText('Person');
  await page.keyboard.press('Enter');
  await page.keyboard.type('reads it, and @');
  await page.keyboard.type(doc.title.split(' ').sort((a: string, b: string) => b.length - a.length)[0]);
  await expect(option(page, doc.short_code)).toContainText(doc.title);
  await option(page, doc.short_code).click();
  await page.keyboard.type('too.');
  expect(await saved(page)).toBe(`* a_b\n\nText.\n\n@${bobName} reads it, and ${doc.short_code} too.\n`);
  await expect.poll(async () => (await mentions()).length).toBe(1);

  // The next save of the same mention tells nobody again.
  await cursorAfter(page, 'Text.');
  await page.keyboard.type(' More.');
  await saved(page);
  expect(await mentions()).toHaveLength(1);

  await page.reload();
  await expect(
    page.locator('.kairos-editor .kairos-markdown').getByRole('link', { name: doc.short_code }),
  ).toBeVisible({ timeout: 30_000 });
});

test('a pasted image uploads, and a refused file leaves no trace', async ({ page }) => {
  let go = () => {};
  const wait = new Promise<void>((resolve) => (go = resolve));
  await page.route('**/api/images*', async (route) => {
    await wait;
    await route.continue();
  });
  await cursorAfter(page, 'Text.');
  await page.keyboard.type(' See ');
  await paste(page, {}, [
    { name: 'shot.png', base64: PNG },
    { name: 'drawing.png', base64: Buffer.from('<svg/>').toString('base64') },
  ]);
  await expect(page.locator('.kairos-upload')).toHaveText(['Uploading shot.png…', 'Uploading drawing.png…']);
  await expect(page.getByTestId('editor-image-uploading')).toBeVisible();
  await expect(saveButton(page)).toBeDisabled();

  await test.step('the mode waits for the upload', async () => {
    await page.locator('.kairos-editor .cl-segmented').getByRole('button', { name: 'Markdown' }).click();
    await expect(writeArea(page)).toBeVisible();
  });

  go();
  await expect(page.locator('.kairos-upload')).toHaveCount(0);
  await expect(page.getByTestId('editor-image-refused')).toContainText('drawing.png: IMAGE_TYPE');
  const image = writeArea(page).locator('img[src^="/images/"]');
  await expect(image).toHaveCount(1);
  await expect.poll(() => image.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(0);
  const content = await saved(page);
  expect(content).toMatch(IMAGE);
  expect(content.replace(IMAGE, 'IMAGE')).toBe('* a_b\n\nText. See IMAGE\n');

  await test.step('an initiative takes no image', async () => {
    const [initiative] = await readEachPage(GUI, token, '/api/initiatives');
    await page.goto(`/items/${initiative.short_code}`);
    await editItem(page);
    await openWrite(page);
    await expect(page.getByTestId('editor-image-hint')).toHaveCount(0);
    await writeArea(page).focus();
    await paste(page, {}, [{ name: 'shot.png', base64: PNG }]);
    await expect(page.getByTestId('editor-image-refused')).toContainText('This text takes no image files.');
    await expect(saveButton(page)).toBeDisabled();
  });
});

test('a paste from a web page is clean Markdown', async ({ page }) => {
  await newLine(page);
  await paste(page, {
    'text/plain': 'x',
    'text/html':
      '<h2 style="color:red"><span>Plan</span></h2><p>One <b>bold</b> <a href="https://example.com">link</a>' +
      '<img src="https://example.com/t.gif" width="1" height="1"></p>' +
      '<table><tr><td>a</td><td>b</td></tr><tr><td>1</td><td>2</td></tr></table>',
  });
  expect(await saved(page)).toBe(
    '* a_b\n\nText.\n\n## Plan\n\nOne **bold** [link](https://example.com)\n\n| a | b |\n| - | - |\n| 1 | 2 |\n',
  );
});

test('a document has the sections of its own template; a team page has none', async ({ page }) => {
  const templates: any[] = await readEachPage(GUI, token, '/api/templates');
  const runbook = templates.find((t) => t.slug === 'runbook');
  const heading = /^## (.+)$/m.exec(runbook.content)![1];
  const board = await loadBoard(GUI, token, (b) => b.slug === 'platform-delivery');
  const document = await createItem(GUI, token, 'documents', {
    title: `Runbook e2e ${Date.now()}`,
    template_id: runbook.id,
    board: board.slug,
    content: 'Text.\n',
  });
  try {
    await page.goto(`/items/${document.short_code}`);
    await editItem(page);
    await expect(writeArea(page)).toBeVisible();
    await newLine(page);
    await page.keyboard.type('/');
    await expect(option(page, heading)).toHaveCount(1);
    await page.keyboard.press('Escape');
    await page.getByTestId('content-cancel').getByRole('button').click();
  } finally {
    await call(token, 'DELETE', `/api/documents/${document.short_code}`);
  }

  await page.goto('/teams/platform/pages/charter');
  await page.locator('.cl-panel').getByRole('button', { name: 'Edit', exact: true }).click();
  await expect(writeArea(page)).toBeVisible();
  await writeArea(page).focus();
  await page.keyboard.press('ControlOrMeta+a');
  await page.keyboard.press('Backspace');
  await page.keyboard.type('/');
  await expect(options(page)).toHaveCount(12);
  await page.keyboard.press('Escape');
  await page.keyboard.type(' @runbook');
  await expect(page.locator('.kairos-suggest')).not.toContainText('Person');
});
