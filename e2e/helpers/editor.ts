// The content editor of an item and of a team page (KAIROS-T-0904). A person
// edits in place in the Write mode. The Markdown mode is the text area; the
// browser keeps the choice. A spec that asserts the bytes of the Markdown
// uses the Markdown mode, and each other spec uses the Write mode.

import { expect, type Locator, type Page } from '@playwright/test';

const modeButton = (page: Page, name: string) =>
  page.locator('.kairos-editor .cl-segmented').getByRole('button', { name, exact: true });

/** The text in place, as a person sees it. It is there when the editor is open. */
export const writeArea = (page: Page): Locator => page.locator('.kairos-write .ProseMirror');

/** The text area of the Markdown mode. */
export const markdownArea = (page: Page): Locator => page.locator('#kairos-editor-content');

/** Select the Write mode, and wait for the editor. */
export async function openWrite(page: Page): Promise<Locator> {
  await modeButton(page, 'Write').click();
  await expect(writeArea(page)).toBeVisible();
  return writeArea(page);
}

/** Select the Markdown mode, and give its text area. */
export async function openMarkdown(page: Page): Promise<Locator> {
  await modeButton(page, 'Markdown').click();
  await expect(markdownArea(page)).toBeVisible();
  return markdownArea(page);
}

/** Replace the text in the Write mode with one paragraph, with the keyboard. */
export async function writeText(page: Page, text: string): Promise<void> {
  const area = await openWrite(page);
  // Not a click: it can hit a handle of a table.
  await area.focus();
  await page.keyboard.press('ControlOrMeta+a');
  await page.keyboard.press('Backspace');
  await page.keyboard.type(text);
  await expect(area).toHaveText(text);
}

/** Replace the text in the Markdown mode. */
export async function writeMarkdown(page: Page, markdown: string): Promise<void> {
  await (await openMarkdown(page)).fill(markdown);
}

/**
 * Click at the end of the block of the Write mode with this text. The key End
 * is not a way there: on a Mac it scrolls the page.
 */
export async function cursorAfter(page: Page, text: string | RegExp): Promise<void> {
  const block = writeArea(page).locator('p, h1, h2, h3', { hasText: text }).first();
  await block.scrollIntoViewIfNeeded();
  const box = await block.boundingBox();
  if (!box) throw new Error(`no block with the text ${text}`);
  await block.click({ position: { x: box.width - 1, y: box.height - 4 } });
  // The editor reads the new selection a moment after the click.
  await page.evaluate(
    () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))),
  );
}
