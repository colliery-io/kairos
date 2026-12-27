// KAIROS-T-0904 — a person edits the content in place, and Kairos stores
// Markdown.
//
// The cast: alice (org admin) has the page of a new task open. The token of
// the spec is the other writer.
//
//   1. the files of the editor load at Edit, not before
//   2. an edit of a cell and of a paragraph changes only their words; an edit
//      and its undo send nothing
//   3. a switch to Markdown and back keeps the text, and the browser keeps
//      the choice; an image in the Write mode gets a message
//   4. a reload right after the last key restores the draft; a logout
//      leaves none
//   5. a save on the server: the four ways out of the conflict
//   6. a text that Kairos is not sure of: it asks before each save, in each
//      mode and after a reload
//   7. the script does not load, or the editor cannot open: the Markdown
//      mode opens, and the text can be saved
//   8. the person leaves while the editor opens: no error

import { test, expect, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createTask, loadBoard, patchTask, readTask, tryArchiveTask } from '../helpers/api';
import { cursorAfter, markdownArea, openMarkdown, openWrite, writeArea, writeText } from '../helpers/editor';
import { editItem, logOut } from '../helpers/shell';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';

// Markdown as people and agents write it, not as an editor writes it.
const ODD = [
  'A title',
  '===',
  '',
  'First_one is *soft* and __strong__',
  'wrapped &amp; [odd].',
  '',
  '*   star',
  '    + plus',
  '*   other',
  '',
  '|Name|Count|',
  '|:-|-:|',
  '|Robin \\| Sam|1|',
  '| Jamie |2 |',
  '',
  '~~~mermaid',
  'graph TD',
  '  A --> B',
  '~~~',
  '',
  'Last line, see DEMO-T-0001.',
].join('\n');

// The editor must write another marker for the second list when the text
// between the lists goes, so it is not sure.
const TWO_LISTS = '- a\n\nmiddle\n\n- b\n';
const ONE_GAP = '- a\n\n* b\n';

let token: string;
let code: string;
let patches: string[];
let errors: string[];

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
    title: `Write in place e2e ${Date.now()}`,
    boardId: board.id,
    content: ODD,
  });
  code = task.short_code;
  patches = [];
  errors = [];
  page.on('request', (request) => {
    if (request.method() === 'PATCH') patches.push(request.url());
  });
  page.on('pageerror', (error) => errors.push(error.message));
  await login(page);
});

test.afterEach(async () => {
  await tryArchiveTask(GUI, token, code);
  expect(errors).toEqual([]);
});

const stored = () => readTask(GUI, token, code);
const saveButton = (page: Page) =>
  page.locator('.kairos-editor').getByRole('button', { name: 'Save', exact: true });
const dialog = (page: Page) => page.locator('[role="dialog"]');

async function store(content: string): Promise<void> {
  const { title, version } = await stored();
  await patchTask(GUI, token, code, { title, content, version });
}

async function openItem(page: Page): Promise<void> {
  await page.goto(`/items/${code}`);
  await editItem(page);
}

async function save(page: Page): Promise<void> {
  const { version } = await stored();
  await saveButton(page).click();
  await expect(page.locator('.kairos-editor').getByText(`editing v${version + 1}`)).toBeVisible();
}

/** Take the paragraph "middle" away, as a person does. */
async function removeMiddle(page: Page): Promise<void> {
  await cursorAfter(page, 'middle');
  for (const _ of 'middle') await page.keyboard.press('Backspace');
}

test('an edit in place changes only its words', async ({ page }) => {
  const files: string[] = [];
  page.on('request', (request) => {
    if (request.url().includes('/kairos-editor-')) files.push(request.url());
  });

  await test.step('the files load at Edit, not before', async () => {
    await page.goto(`/items/${code}`);
    await expect(page.locator('.kairos-editor .kairos-markdown')).toContainText('Last line');
    expect(files).toEqual([]);
    await editItem(page);
    await expect(writeArea(page).locator('h1')).toHaveText('A title');
    expect(files).toHaveLength(2);
    await expect(saveButton(page)).toBeDisabled();
  });

  await test.step('an edit and its undo send nothing', async () => {
    await cursorAfter(page, 'Last line');
    await page.keyboard.type('!');
    await expect(saveButton(page)).toBeEnabled();
    await page.keyboard.press('ControlOrMeta+z');
    // The page may not know of the undo yet: Save reads the text itself.
    await saveButton(page).click({ force: true });
    await expect(saveButton(page)).toBeDisabled();
    expect(patches).toEqual([]);
  });

  const edited = ODD.replace('|2 |', '|25 |').replace('DEMO-T-0001.', 'DEMO-T-0001. More.');
  await test.step('a cell and a paragraph change, and no other byte', async () => {
    await cursorAfter(page, /^2$/);
    await page.keyboard.type('5');
    await cursorAfter(page, 'Last line');
    await page.keyboard.type(' More.');
    await save(page);
    expect((await stored()).content).toBe(edited);
    expect(patches).toHaveLength(1);
  });

  await test.step('after the save, the cursor stays and the undo works', async () => {
    // The click on Save took the focus, not the place of the cursor.
    await writeArea(page).focus();
    await page.keyboard.type(' Again.');
    await save(page);
    expect((await stored()).content).toBe(`${edited} Again.`);
    await expect(async () => {
      await page.keyboard.press('ControlOrMeta+z');
      await expect(writeArea(page)).not.toContainText('More.', { timeout: 200 });
    }).toPass();
  });
});

test('the two modes edit one text', async ({ page }) => {
  await openItem(page);
  await cursorAfter(page, 'Last line');
  await page.keyboard.type(' From Write.');

  await test.step('Markdown has the text of Write, and Write that of Markdown', async () => {
    const area = await openMarkdown(page);
    await expect(area).toHaveValue(`${ODD} From Write.`);
    await area.fill(`${ODD} From Write.\n\n* from Markdown`);
    await openWrite(page);
    await expect(writeArea(page).locator('li')).toHaveCount(4);
    await cursorAfter(page, 'from Markdown');
    await page.keyboard.type(' too');
    await expect(await openMarkdown(page)).toHaveValue(`${ODD} From Write.\n\n* from Markdown too`);
    expect(patches).toEqual([]);
  });

  await test.step('Preview keeps the text', async () => {
    await openWrite(page);
    await cursorAfter(page, 'from Markdown');
    await page.keyboard.type('!');
    await page.getByRole('button', { name: 'Preview', exact: true }).click();
    await expect(page.locator('.kairos-editor .kairos-markdown')).toContainText('from Markdown too!');
  });

  await test.step('the browser keeps the choice', async () => {
    await openMarkdown(page);
    await save(page);
    expect((await stored()).content).toBe(`${ODD} From Write.\n\n* from Markdown too!`);
    await page.reload();
    await editItem(page);
    await expect(markdownArea(page)).toBeVisible();
    await openWrite(page);
    await page.reload();
    await editItem(page);
    await expect(writeArea(page)).toBeVisible();
  });

  await test.step('an image in the Write mode gets a message', async () => {
    const taken = await writeArea(page).evaluate((element) => {
      const data = new DataTransfer();
      data.items.add(new File(['x'], 'shot.png', { type: 'image/png' }));
      return ['paste', 'drop'].map((kind) => {
        const event =
          kind === 'paste'
            ? new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true })
            : new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true });
        return !element.dispatchEvent(event);
      });
    });
    expect(taken).toEqual([true, true]);
    await expect(page.getByTestId('editor-write-image')).toContainText('Images work in the Markdown mode.');
    await expect(saveButton(page)).toBeDisabled();
  });
});

test('a draft stays over a reload, also the last key', async ({ page }) => {
  await openItem(page);
  await cursorAfter(page, 'Last line');
  await page.keyboard.type(' A draft.');
  page.once('dialog', (asked) => asked.accept());
  // No wait: the editor has not told the page of the last keys.
  await page.reload();
  await expect(page.getByTestId('editor-draft-restored')).toBeVisible({ timeout: 30_000 });
  await expect(writeArea(page)).toContainText('A draft.');
  await expect(await openMarkdown(page)).toHaveValue(`${ODD} A draft.`);
  await openWrite(page);
  await page.getByRole('button', { name: 'Discard draft' }).click();
  await expect(writeArea(page)).not.toContainText('A draft.');
  await expect(saveButton(page)).toBeDisabled();

  await test.step('Cancel drops the last keys too', async () => {
    await cursorAfter(page, 'Last line');
    await page.keyboard.type(' Drop this.');
    await page.getByTestId('content-cancel').getByRole('button').click();
    await expect(page.locator('.kairos-editor')).not.toContainText('Drop this.');
    await page.reload();
    await expect(page.locator('.kairos-editor')).toContainText('Last line', { timeout: 30_000 });
    await expect(page.getByTestId('editor-draft-restored')).toHaveCount(0);
  });

  await test.step('a link away and back keeps the draft', async () => {
    await editItem(page);
    await cursorAfter(page, 'Last line');
    await page.keyboard.type(' On the way out.');
    await page.getByRole('link', { name: 'All teams', exact: true }).click();
    await expect(page.locator('.kairos-editor')).toHaveCount(0);
    await page.goBack();
    await expect(writeArea(page)).toContainText('On the way out.', { timeout: 30_000 });
    expect(patches).toEqual([]);
  });

  await test.step('a logout leaves no draft in the tab', async () => {
    const drafts = () =>
      page.evaluate(() => Object.keys(sessionStorage).filter((key) => key.startsWith('kairos-draft:')));
    await expect.poll(drafts).toHaveLength(1);
    await cursorAfter(page, 'Last line');
    await page.keyboard.type(' For nobody.');
    await logOut(page);
    await page.waitForURL(/\/login/);
    expect(await drafts()).toEqual([]);
  });
});

test('a save on the server opens the conflict dialog', async ({ page }) => {
  await store('Intro.\n');
  await openItem(page);

  const conflict = async (mine: string, theirs: string) => {
    await cursorAfter(page, 'Intro.');
    await page.keyboard.press('Enter');
    await page.keyboard.type(mine);
    await store(theirs);
    await saveButton(page).click();
    await expect(dialog(page).getByText('Edit conflict')).toBeVisible();
    await expect(dialog(page).getByTestId('merge-diff')).toContainText(`+ ${mine}`);
  };

  await test.step('Take theirs', async () => {
    await conflict('Mine one.', 'Intro.\n\n* theirs one\n');
    await dialog(page).getByRole('button', { name: 'Take theirs' }).click();
    await expect(writeArea(page)).toContainText('theirs one');
    await expect(writeArea(page)).not.toContainText('Mine one.');
    await expect(saveButton(page)).toBeDisabled();
  });

  await test.step('Append my change after theirs', async () => {
    await conflict('Mine two.', 'Intro.\n\n* theirs two\n');
    await dialog(page).getByRole('button', { name: 'Append my change after theirs' }).click();
    await expect(writeArea(page)).toContainText('Mine two.');
    await expect(page.getByTestId('editor-appended')).toBeVisible();
    await save(page);
    expect((await stored()).content).toBe('Intro.\n\n* theirs two\n\nMine two.');
  });

  await test.step('Merge manually', async () => {
    await conflict('Mine three.', 'Intro.\n\nTheirs three.\n');
    await dialog(page).getByRole('button', { name: 'Merge manually' }).click();
    await expect(page.locator('.kairos-editor__reference textarea')).toHaveValue('Intro.\n\nTheirs three.\n');
    await expect(writeArea(page)).toContainText('Mine three.');
    await cursorAfter(page, 'Mine three.');
    await page.keyboard.type(' Merged.');
    await save(page);
    expect((await stored()).content).toBe(
      'Intro.\n\nMine three. Merged.\n\n* theirs two\n\nMine two.',
    );
  });

  await test.step('Keep mine', async () => {
    await conflict('Mine four.', 'Intro.\n\nTheirs four.\n');
    await dialog(page).getByRole('button', { name: 'Keep mine (overwrite)' }).click();
    await expect(dialog(page)).toBeHidden();
    await expect.poll(async () => (await stored()).content).toContain('Mine four.');
    expect((await stored()).content).not.toContain('Theirs four.');
  });
});

test('a text that Kairos is not sure of is never saved in silence', async ({ page }) => {
  await store(TWO_LISTS);
  await openItem(page);
  const asks = async () => {
    await saveButton(page).click();
    await expect(dialog(page)).toContainText('Kairos could not be sure that only your edit changed.');
    const diff = dialog(page).getByTestId('review-diff');
    await expect(diff).toContainText('- middle');
    await expect(diff).toContainText('+ * b');
  };

  await test.step('Go back keeps the text', async () => {
    await removeMiddle(page);
    await asks();
    await dialog(page).getByRole('button', { name: 'Go back' }).click();
    await expect(dialog(page)).toBeHidden();
    await expect(writeArea(page)).not.toContainText('middle');
    await expect(saveButton(page)).toBeEnabled();
  });

  await test.step('Edit as Markdown keeps the text, and Save asks there too', async () => {
    await asks();
    await dialog(page).getByRole('button', { name: 'Edit as Markdown' }).click();
    await expect(markdownArea(page)).toHaveValue(ONE_GAP);
    await asks();
    await expect(dialog(page).getByRole('button', { name: 'Edit as Markdown' })).toHaveCount(0);
    await dialog(page).getByRole('button', { name: 'Go back' }).click();
  });

  await test.step('Write mode again, and a reload: it still asks', async () => {
    await openWrite(page);
    await asks();
    await dialog(page).getByRole('button', { name: 'Go back' }).click();
    page.once('dialog', (asked) => asked.accept());
    await page.reload();
    await expect(writeArea(page)).toBeVisible({ timeout: 30_000 });
    await asks();
    expect(patches).toEqual([]);
  });

  await test.step('Save accepts', async () => {
    await dialog(page).getByRole('button', { name: 'Save', exact: true }).click();
    await expect(page.locator('.cl-toast', { hasText: 'Saved' })).toBeVisible();
    expect((await stored()).content).toBe(ONE_GAP);
    expect(patches).toHaveLength(1);
  });

  await test.step('the next edit is compared with the saved text', async () => {
    await cursorAfter(page, /^a$/);
    await page.keyboard.type('1');
    await save(page);
    expect((await stored()).content).toBe('- a1\n\n* b\n');
  });

  await test.step('a conflict after the question asks for the text once', async () => {
    await store(TWO_LISTS);
    await page.reload();
    await editItem(page);
    await removeMiddle(page);
    await store('Theirs.\n');
    await asks();
    await dialog(page).getByRole('button', { name: 'Save', exact: true }).click();
    await expect(dialog(page).getByText('Edit conflict')).toBeVisible();
    await dialog(page).getByRole('button', { name: 'Keep mine (overwrite)' }).click();
    await expect(dialog(page)).toBeHidden();
    await expect.poll(async () => (await stored()).content).toBe(ONE_GAP);
  });
});

test('with no editor, the Markdown mode opens', async ({ page }) => {
  await test.step('the script does not load', async () => {
    await page.route('**/kairos-editor-*.js', (route) => route.abort());
    await openItem(page);
    await expect(page.getByTestId('editor-write-failed')).toContainText('You can edit the text as Markdown.');
    await expect(markdownArea(page)).toHaveValue(ODD);
    await markdownArea(page).fill(`${ODD} By hand.`);
    await save(page);
    expect((await stored()).content).toBe(`${ODD} By hand.`);
  });

  await test.step('the next try loads the files again: the choice was not Markdown', async () => {
    await page.unroute('**/kairos-editor-*.js');
    await openWrite(page);
    await expect(page.getByTestId('editor-write-failed')).toHaveCount(0);
    await expect(writeArea(page)).toContainText('By hand.');
    await page.reload();
    await editItem(page);
    await expect(writeArea(page)).toBeVisible();
  });

  await test.step('the editor cannot show the text', async () => {
    await page.getByTestId('content-cancel').getByRole('button').click();
    await page.evaluate(() => {
      const editor = (window as any).KairosEditor;
      (window as any).KairosEditor = { ...editor, mount: () => Promise.reject(new Error('no')) };
    });
    await editItem(page);
    await expect(page.getByTestId('editor-write-failed')).toBeVisible();
    await expect(markdownArea(page)).toHaveValue(`${ODD} By hand.`);
  });
});

test('a person who leaves while the editor opens gets no error', async ({ page }) => {
  let go = () => {};
  const wait = new Promise<void>((resolve) => (go = resolve));
  await page.route('**/kairos-editor-*.js', async (route) => {
    await wait;
    await route.continue();
  });
  await openItem(page);
  await expect(page.getByTestId('editor-write-loading')).toBeVisible();
  await page.getByRole('link', { name: 'All teams', exact: true }).click();
  await expect(page.locator('.kairos-editor')).toHaveCount(0);
  go();
  await page.waitForFunction(() => (window as any).KairosEditor);

  // The files are here now: the page goes while the editor mounts.
  await page.goBack();
  await page.evaluate(() => {
    const editor = (window as any).KairosEditor;
    const state = ((window as any).mounts = { open: 0, closed: 0 });
    (window as any).KairosEditor = {
      ...editor,
      mount: async (element: Element, options: unknown) => {
        await new Promise((resolve) => setTimeout(resolve, 500));
        const handle = await editor.mount(element, options);
        state.open += 1;
        return { ...handle, destroy: async () => { await handle.destroy(); state.closed += 1; } };
      },
    };
  });
  await editItem(page);
  await openMarkdown(page);
  await expect(markdownArea(page)).toHaveValue(ODD);
  await openWrite(page);
  await writeText(page, 'Here.');
  await page.getByRole('link', { name: 'All teams', exact: true }).click();
  // Each editor that opened is closed.
  await expect.poll(() => page.evaluate(() => (window as any).mounts)).toEqual({ open: 2, closed: 2 });
});
