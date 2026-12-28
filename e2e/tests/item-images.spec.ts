// KAIROS-T-0826 (COLLIERY-I-0730, KAIROS-A-0091) — the editor of the item
// page takes a pasted or dropped image.
//
// The cast: alice (org admin) has the page of a new task open.
//
//   1. the editor of a task says that it takes an image
//   2. a paste of an image file uploads it and puts its markdown at the cursor
//   3. a drop of an image file does the same
//   4. the preview shows the two images
//   5. a refused file (an SVG) shows the reason of the server, and the
//      content does not change
//   6. a paste of text is left to the browser, also with a picture of the text
//   7. after a save and a reload, the item shows the images
//   8. the editor of a note takes no image
//   9. the editor of a document says that it takes an image; the editor of
//      an initiative and of a strategy takes none
//
// The task is new for each run (a timestamped title); the spec archives it
// at the end.

import { test, expect, type Page } from '@playwright/test';
import { mintToken } from '../helpers/auth';
import { createTask, loadBoard, readEachPage } from '../helpers/api';
import { editItem } from '../helpers/shell';
import { markdownArea, openMarkdown } from '../helpers/editor';

const GUI = process.env.E2E_GUI_BASE_URL ?? 'http://localhost:41080';
const BOARD = 'platform-delivery';

// A png and a gif of one pixel, in base64.
const PNG =
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAwS2OUAAAAABJRU5ErkJggg==';
const GIF = 'R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7';
const SVG_TEXT = '<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>';

const IMAGE_MD = /!\[[^\]]*\]\(\/images\/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\)/g;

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

async function api(token: string, method: string, path: string): Promise<number> {
  const res = await fetch(GUI + path, { method, headers: { authorization: `Bearer ${token}` } });
  return res.status;
}

type Sent = {
  kind: 'paste' | 'drop';
  // A file of the clipboard or of the drag.
  file?: { name: string; type: string; base64?: string; text?: string };
  // The plain text of the clipboard.
  text?: string;
  // The HTML of the clipboard.
  html?: string;
};

/**
 * Send a paste or a drop to the element, as the browser does, and say
 * whether the page took it (it prevented the default of the browser).
 */
async function send(page: Page, selector: string, sent: Sent): Promise<boolean> {
  return page.locator(selector).evaluate((element, sent) => {
    const data = new DataTransfer();
    if (sent.file) {
      const bytes = sent.file.base64
        ? Uint8Array.from(atob(sent.file.base64), (c) => c.charCodeAt(0))
        : new TextEncoder().encode(sent.file.text ?? '');
      data.items.add(new File([bytes], sent.file.name, { type: sent.file.type }));
    }
    if (sent.text) data.setData('text/plain', sent.text);
    if (sent.html) data.setData('text/html', sent.html);
    const event =
      sent.kind === 'paste'
        ? new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true })
        : new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true });
    // dispatchEvent gives false when a handler prevented the default.
    return !element.dispatchEvent(event);
  }, sent);
}

// KAIROS-T-0904: images work in the Markdown mode.
const TEXTAREA = '#kairos-editor-content';
const textarea = markdownArea;

/** Put the cursor of the content at `position`. */
async function cursorAt(page: Page, position: number): Promise<void> {
  await textarea(page).evaluate((element, position) => {
    const area = element as HTMLTextAreaElement;
    area.focus();
    area.setSelectionRange(position, position);
  }, position);
}

/** Each image of the rendered content has loaded with a real size. */
async function expectImagesShown(page: Page, count: number): Promise<void> {
  const images = page.locator('.kairos-markdown img[src^="/images/"]');
  await expect(images).toHaveCount(count);
  await expect
    .poll(async () =>
      images.evaluateAll((all) =>
        all.every((img) => (img as HTMLImageElement).complete && (img as HTMLImageElement).naturalWidth > 0),
      ),
    )
    .toBe(true);
}

test('the editor of a task takes a pasted or dropped image', async ({ page }) => {
  const token = await mintToken();
  const board = await loadBoard(GUI, token, (b) => b.slug === BOARD);
  const task = await createTask(GUI, token, {
    title: `Images in the editor e2e ${Date.now()}`,
    boardId: board.id,
    content: 'Before  after',
  });
  const code: string = task.short_code;

  // Count the uploads that the page sends.
  let uploads = 0;
  page.on('request', (request) => {
    if (request.method() === 'POST' && new URL(request.url()).pathname === '/api/images') uploads += 1;
  });

  try {
  await login(page);
  await page.goto(`/items/${code}`);
  const editor = page.locator('.kairos-editor');
  // KAIROS-T-0836: the content reads as a page until Edit of the header.
  await editItem(page);
  await openMarkdown(page);
  await expect(textarea(page)).toHaveValue('Before  after');

  await test.step('the editor says that it takes an image', async () => {
    await expect(page.getByTestId('editor-image-hint')).toContainText('Paste or drop an image');
    await expect(page.getByTestId('editor-image-hint')).toContainText('512 KB');
  });

  await test.step('a paste of an image puts its markdown at the cursor', async () => {
    await cursorAt(page, 'Before '.length);
    const taken = await send(page, TEXTAREA, {
      kind: 'paste',
      file: { name: 'shot.png', type: 'image/png', base64: PNG },
    });
    expect(taken).toBe(true);
    await expect(textarea(page)).toHaveValue(
      /^Before !\[shot\.png\]\(\/images\/[0-9a-f-]{36}\) after$/,
    );
    expect(uploads).toBe(1);
  });

  await test.step('a drop of an image does the same', async () => {
    const value = await textarea(page).inputValue();
    await cursorAt(page, value.length);
    const taken = await send(page, TEXTAREA, {
      kind: 'drop',
      file: { name: 'anim.gif', type: 'image/gif', base64: GIF },
    });
    expect(taken).toBe(true);
    await expect(textarea(page)).toHaveValue(
      /^Before !\[shot\.png\]\(\/images\/[0-9a-f-]{36}\) after!\[anim\.gif\]\(\/images\/[0-9a-f-]{36}\)$/,
    );
    expect(uploads).toBe(2);
  });

  await test.step('the preview shows the two images', async () => {
    await editor.getByRole('button', { name: 'Preview', exact: true }).click();
    await expectImagesShown(page, 2);
    await openMarkdown(page);
  });

  await test.step('a refused file shows the reason of the server', async () => {
    const before = await textarea(page).inputValue();
    // The name and the type say png: the server reads the bytes.
    const taken = await send(page, TEXTAREA, {
      kind: 'paste',
      file: { name: 'drawing.png', type: 'image/png', text: SVG_TEXT },
    });
    expect(taken).toBe(true);
    const refused = page.getByTestId('editor-image-refused');
    await expect(refused).toContainText('drawing.png: IMAGE_TYPE');
    await expect(refused).toContainText('not a png, jpeg, gif or webp image');
    await expect(textarea(page)).toHaveValue(before);
    await refused.locator('button[title="Dismiss"]').click();
    await expect(refused).toHaveCount(0);
  });

  await test.step('a paste of text is left to the browser', async () => {
    const before = uploads;
    expect(await send(page, TEXTAREA, { kind: 'paste', text: 'plain text' })).toBe(false);
    // A spreadsheet puts the text, its HTML and a picture of it on the clipboard.
    expect(
      await send(page, TEXTAREA, {
        kind: 'paste',
        text: 'a cell',
        html: '<table><tr><td>a cell</td></tr></table>',
        file: { name: 'cells.png', type: 'image/png', base64: PNG },
      }),
    ).toBe(false);
    // A drag of text over the content keeps the caret of the browser.
    const dragOfText = await textarea(page).evaluate((element) => {
      const data = new DataTransfer();
      data.setData('text/plain', 'dragged text');
      return !element.dispatchEvent(
        new DragEvent('dragover', { dataTransfer: data, bubbles: true, cancelable: true }),
      );
    });
    expect(dragOfText).toBe(false);
    expect(uploads).toBe(before);
    await expect(page.getByTestId('editor-image-refused')).toHaveCount(0);
  });

  await test.step('a file of a file manager, with its name as text, is an upload', async () => {
    const before = await textarea(page).inputValue();
    await cursorAt(page, before.length);
    const taken = await send(page, TEXTAREA, {
      kind: 'paste',
      text: 'copied.png',
      file: { name: 'copied.png', type: 'image/png', base64: PNG },
    });
    expect(taken).toBe(true);
    await expect(textarea(page)).toHaveValue(/!\[copied\.png\]\(\/images\/[0-9a-f-]{36}\)$/);
    // Save waits for the upload: no placeholder is left in the content.
    await expect(textarea(page)).not.toHaveValue(/kairos-upload:/);
  });

  await test.step('the saved item shows the images', async () => {
    await editor.getByRole('button', { name: 'Save' }).click();
    await expect(page.locator('.cl-toast', { hasText: /Saved — the item is now at v/ })).toBeVisible();
    await page.reload();
    await expectImagesShown(page, 3);
    const saved = await (
      await fetch(`${GUI}/api/tasks/${code}`, { headers: { authorization: `Bearer ${token}` } })
    ).json();
    expect(saved.content.match(IMAGE_MD)).toHaveLength(3);
    expect(saved.content).not.toContain('kairos-upload:');
  });

  await test.step('the editor of a note takes no image', async () => {
    const before = uploads;
    // KAIROS-T-0836: the note field opens from the header.
    await page.locator('[data-testid="note-open"] button').click();
    const taken = await send(page, '#kairos-note-text', {
      kind: 'paste',
      file: { name: 'shot.png', type: 'image/png', base64: PNG },
    });
    expect(taken).toBe(false);
    expect(uploads).toBe(before);
  });

  await test.step('a document takes an image; an initiative and a strategy take none', async () => {
    const first = async (family: string): Promise<string> => {
      const items = await readEachPage(GUI, token, `/api/${family}`);
      if (items.length === 0) throw new Error(`no item of ${family} in the seed`);
      return items[0].short_code;
    };
    const openEditor = async (itemCode: string) => {
      await page.goto(`/items/${itemCode}`);
      await editItem(page);
      await openMarkdown(page);
    };

    await openEditor(await first('documents'));
    await expect(page.getByTestId('editor-image-hint')).toContainText('Paste or drop an image');

    for (const family of ['initiatives', 'strategies']) {
      const before = uploads;
      await openEditor(await first(family));
      await expect(page.getByTestId('editor-image-hint')).toHaveCount(0);
      const taken = await send(page, TEXTAREA, {
        kind: 'paste',
        file: { name: 'shot.png', type: 'image/png', base64: PNG },
      });
      expect(taken, family).toBe(false);
      expect(uploads, family).toBe(before);
    }
  });
  } finally {
    expect(await api(token, 'DELETE', `/api/tasks/${code}`)).toBe(200);
  }
});
