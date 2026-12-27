// COLLIERY-T-1836 — the light and the dark theme (Aurora 0.4), and the
// opt-in hyper theme (KAIROS-T-0397, Aurora 0.6).
//
// One serial flow as alice (org admin):
//
//   1. /login follows the theme of the operating system: with no choice, the
//      page has no data-theme, and the computed background of <body> is
//      different for a light and a dark OS setting
//   2. REAL PKCE login via the Dex form
//   3. the ThemeToggle in the top bar sets data-theme on <html> ("light",
//      "dark"), the background of <body> changes, and the pressed button
//      follows the choice
//   4. the choice survives a reload: THEME_INIT_SCRIPT in index.html sets
//      data-theme before the app loads
//   4b. Hyper (KAIROS-T-0397): the toggle sets data-theme "hyper", the
//      background is different from light and dark, and the choice
//      survives a reload. KAIROS-T-0605: the page has no hyper stylesheet
//      until Hyper is chosen; the toggle then adds it, and after a reload
//      index.html loads it before the first paint
//   5. the main pages (boards, a board, an item, the graph, search,
//      activity, admin, and the pages of KAIROS-T-0869) render in the three
//      themes with no raw colour in an inline style or in an SVG fill/stroke
//      attribute (the tokens only)
//   6. "System" removes the choice: data-theme goes away again
//
// Screenshots: with AURORA_REVIEW_DIR set, each page is saved there as
// <page>-<theme>.png, for the visual review of the migration.

import { test, expect, type Page } from '@playwright/test';
import { openRow } from '../helpers/admin';
import { openUserMenu } from '../helpers/shell';

const REVIEW_DIR = process.env.AURORA_REVIEW_DIR;

/** A raw colour in CSS text: the same rule as `angreal web lint`. */
const RAW_COLOUR = /#[0-9a-f]{3,8}\b|\brgba?\(|\bhsla?\(/i;

async function bodyBackground(page: Page): Promise<string> {
  return page.evaluate(() => getComputedStyle(document.body).backgroundColor);
}

async function themeAttr(page: Page): Promise<string | null> {
  return page.evaluate(() => document.documentElement.getAttribute('data-theme'));
}

/** The number of hyper stylesheets on the page (KAIROS-T-0605). */
async function hyperLinks(page: Page): Promise<number> {
  return page.evaluate(
    () => document.querySelectorAll('link[rel="stylesheet"][href^="/hyper-"]').length,
  );
}

/** Each inline style and each SVG fill/stroke attribute with a raw colour. */
async function rawColours(page: Page): Promise<string[]> {
  return page.evaluate((source) => {
    const re = new RegExp(source, 'i');
    const found: string[] = [];
    for (const el of Array.from(document.querySelectorAll('body [style]'))) {
      const style = el.getAttribute('style') ?? '';
      if (re.test(style)) found.push(`${el.tagName.toLowerCase()} style="${style}"`);
    }
    for (const el of Array.from(document.querySelectorAll('body [fill], body [stroke]'))) {
      for (const name of ['fill', 'stroke']) {
        const value = el.getAttribute(name);
        if (value && re.test(value)) found.push(`${el.tagName.toLowerCase()} ${name}="${value}"`);
      }
    }
    return found;
  }, RAW_COLOUR.source);
}

const toggle = (page: Page) => page.locator('.cl-appshell__header .cl-theme-toggle');

async function choose(page: Page, theme: 'Light' | 'Dark' | 'Hyper' | 'System') {
  await openUserMenu(page);
  const button = toggle(page).getByRole('button', { name: theme, exact: true });
  await button.click();
  await expect(button).toHaveAttribute('aria-pressed', 'true');
}

async function shoot(page: Page, name: string, theme: string) {
  if (!REVIEW_DIR) return;
  await page.screenshot({ path: `${REVIEW_DIR}/${name}-${theme}.png`, fullPage: true });
}

interface MainPage {
  name: string;
  open: (page: Page) => Promise<void>;
}

const PAGES: MainPage[] = [
  {
    name: 'boards',
    open: async (page) => {
      await page.goto('/boards');
      await expect(page.locator('.kairos-board-tile').first()).toBeVisible({ timeout: 20_000 });
    },
  },
  {
    name: 'board',
    open: async (page) => {
      await page.goto('/boards/platform-delivery');
      await expect(page.locator('article.kairos-card').first()).toBeVisible({ timeout: 20_000 });
    },
  },
  {
    name: 'item',
    open: async (page) => {
      await page.goto('/items/PLATFORM-T-0001');
      await expect(page.locator('.kairos-editor')).toBeVisible({ timeout: 20_000 });
      await expect(page.locator('.kairos-metadata')).toBeVisible();
    },
  },
  {
    name: 'graph',
    open: async (page) => {
      await page.goto('/items/PLATFORM-T-0001?view=graph');
      await expect(page.locator('.cl-dag__node--current')).toBeVisible({ timeout: 20_000 });
    },
  },
  {
    name: 'search',
    open: async (page) => {
      await page.goto('/search');
      const query = page.locator('.cl-field', { hasText: 'Text query' }).locator('input');
      await expect(query).toBeVisible({ timeout: 20_000 });
      await query.fill('portal');
      await page.getByRole('button', { name: 'Search', exact: true }).click();
      await expect(page.locator('.cl-pager')).toBeVisible({ timeout: 20_000 });
    },
  },
  {
    name: 'activity',
    open: async (page) => {
      await page.goto('/activity');
      await expect(page.locator('.cl-pager')).toBeVisible({ timeout: 20_000 });
    },
  },
  {
    name: 'admin',
    open: async (page) => {
      await page.goto('/admin/boards');
      await expect(page.locator('.cl-tabs')).toBeVisible({ timeout: 20_000 });
      await expect(page.locator('.kairos-row').first()).toBeVisible();
    },
  },
  // KAIROS-T-0869: the pages of the second tranche of the design pass.
  {
    name: 'team-about',
    open: async (page) => {
      await page.goto('/teams/platform');
      await expect(page.locator('h1.cl-page-header__title')).toBeVisible({ timeout: 20_000 });
      await expect(page.getByRole('tab', { name: 'About', exact: true })).toBeVisible();
    },
  },
  {
    name: 'notifications',
    open: async (page) => {
      await page.goto('/notifications');
      await expect(page.getByRole('heading', { name: 'Notifications' })).toBeVisible({
        timeout: 20_000,
      });
    },
  },
  {
    name: 'repositories',
    open: async (page) => {
      await page.goto('/admin/repositories');
      await openRow(page.locator('.kairos-row').first());
    },
  },
  {
    name: 'board-configuration',
    open: async (page) => {
      await page.goto('/admin/boards');
      await page.locator('a.kairos-row__toggle', { hasText: 'Platform Delivery' }).click();
      await expect(page.locator('[data-testid="column-row"]').first()).toBeVisible({
        timeout: 20_000,
      });
    },
  },
  {
    name: 'history',
    open: async (page) => {
      await page.goto('/activity/history/PLATFORM-T-0001');
      await expect(page.locator('[data-testid="version-panel"]')).toBeVisible({ timeout: 20_000 });
    },
  },
  {
    name: 'members',
    open: async (page) => {
      await page.goto('/admin/members');
      await expect(page.getByText('bob@kairos.test').first()).toBeVisible({ timeout: 20_000 });
    },
  },
  {
    name: 'agent-keys',
    open: async (page) => {
      await page.goto('/agent-keys');
      await page.getByRole('button', { name: 'New key', exact: true }).click();
      await expect(page.getByRole('button', { name: 'Make key', exact: true })).toBeVisible();
    },
  },
];

test('theme: follows the OS, the toggle switches and persists, pages use tokens only', async ({
  page,
}) => {
  // About 50 full loads of the dev bundle (the 14 pages in 3 themes, the
  // reloads of steps 4 and 4b): more than the 90 s of the config.
  test.setTimeout(420_000);
  // 1. With no choice, the page follows the OS --------------------------------
  await test.step('/login follows the OS setting', async () => {
    await page.emulateMedia({ colorScheme: 'light' });
    await page.goto('/login');
    await expect(page.locator('.cl-auth-card')).toBeVisible({ timeout: 30_000 });
    expect(await themeAttr(page)).toBeNull();
    const light = await bodyBackground(page);
    await shoot(page, 'login', 'light');
    await page.emulateMedia({ colorScheme: 'dark' });
    await expect.poll(() => bodyBackground(page)).not.toBe(light);
    await shoot(page, 'login', 'dark');
    expect(await rawColours(page)).toEqual([]);
  });

  // 2. Login -------------------------------------------------------------------
  await test.step('login via Dex as alice', async () => {
    await page.goto('/');
    await page.waitForSelector('#login', { timeout: 30_000 });
    await page.fill('#login', 'alice@kairos.test');
    await page.fill('#password', 'alice-password');
    await page.click('#submit-login');
    await page.waitForURL((url) => url.pathname === '/' || url.pathname.startsWith('/boards'), { timeout: 30_000 });
    await openUserMenu(page);
    await expect(toggle(page)).toBeVisible();
    // No choice yet: System is pressed, and the page has no data-theme.
    await expect(toggle(page).getByRole('button', { name: 'System', exact: true })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    expect(await themeAttr(page)).toBeNull();
  });

  // 3. The toggle sets data-theme --------------------------------------------
  let lightBackground = '';
  let darkBackground = '';
  let hyperBackground = '';
  await test.step('the toggle switches data-theme and the background', async () => {
    await choose(page, 'Light');
    expect(await themeAttr(page)).toBe('light');
    lightBackground = await bodyBackground(page);
    // Light and dark need no hyper stylesheet (KAIROS-T-0605).
    expect(await hyperLinks(page)).toBe(0);
    await choose(page, 'Dark');
    expect(await themeAttr(page)).toBe('dark');
    darkBackground = await bodyBackground(page);
    expect(darkBackground).not.toBe(lightBackground);
    // A forced theme wins over the OS setting.
    await page.emulateMedia({ colorScheme: 'light' });
    expect(await bodyBackground(page)).toBe(darkBackground);
  });

  // 4. The choice survives a reload -------------------------------------------
  await test.step('the choice survives a reload', async () => {
    await page.reload();
    // The init script runs before the WASM: the attribute is there at once.
    expect(await themeAttr(page)).toBe('dark');
    await openUserMenu(page);
    await expect(toggle(page)).toBeVisible({ timeout: 20_000 });
    await expect(toggle(page).getByRole('button', { name: 'Dark', exact: true })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    expect(await bodyBackground(page)).toBe(darkBackground);
  });

  // 4b. Hyper applies and survives a reload (KAIROS-T-0397) -------------------
  await test.step('Hyper applies and survives a reload', async () => {
    expect(await hyperLinks(page)).toBe(0);
    await choose(page, 'Hyper');
    expect(await themeAttr(page)).toBe('hyper');
    // The toggle adds the hyper stylesheet; the background changes when it
    // has loaded (KAIROS-T-0605).
    expect(await hyperLinks(page)).toBe(1);
    await expect
      .poll(async () => {
        const background = await bodyBackground(page);
        return background !== lightBackground && background !== darkBackground;
      })
      .toBe(true);
    hyperBackground = await bodyBackground(page);
    await page.reload();
    // The init script runs before the WASM: the attribute is there at once,
    // and index.html loads the hyper stylesheet before the first paint.
    expect(await themeAttr(page)).toBe('hyper');
    expect(await hyperLinks(page)).toBe(1);
    expect(await bodyBackground(page)).toBe(hyperBackground);
    await openUserMenu(page);
    await expect(toggle(page)).toBeVisible({ timeout: 20_000 });
    await expect(toggle(page).getByRole('button', { name: 'Hyper', exact: true })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    await shoot(page, 'boards', 'hyper');
  });

  // 5. The main pages in the three themes -------------------------------------
  const backgrounds = () => ({
    Light: lightBackground,
    Dark: darkBackground,
    Hyper: hyperBackground,
  });
  for (const theme of ['Light', 'Dark', 'Hyper'] as const) {
    await test.step(`main pages in the ${theme.toLowerCase()} theme use tokens only`, async () => {
      await choose(page, theme);
      for (const main of PAGES) {
        await main.open(page);
        expect(await themeAttr(page), `${main.name}: data-theme`).toBe(theme.toLowerCase());
        expect(await bodyBackground(page), `${main.name}: body background`).toBe(
          backgrounds()[theme],
        );
        expect(await rawColours(page), `${main.name}: raw colours`).toEqual([]);
        await shoot(page, main.name, theme.toLowerCase());
      }
    });
  }

  // 6. System removes the choice ---------------------------------------------
  await test.step('System follows the OS again', async () => {
    await choose(page, 'System');
    expect(await themeAttr(page)).toBeNull();
    await page.emulateMedia({ colorScheme: 'dark' });
    await expect.poll(() => bodyBackground(page)).toBe(darkBackground);
    await page.emulateMedia({ colorScheme: 'light' });
    await expect.poll(() => bodyBackground(page)).toBe(lightBackground);
  });
});
