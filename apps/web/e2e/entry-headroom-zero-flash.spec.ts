// The surfaces the entry headroom slice moved out of the first frame (devlog 2026-12-19-bot-sprint-web-entry-bundle-headroom)
// render translated text from their first painted frame, in English and Korean, also when their chunk is slow: the model
// chip's picker panel (providers/deferredModelPicker.ts), the sidebar row menu (sidebar/loadThreadMenu.ts), and on the
// desktop app the native menu strings (desktop/useDesktopStrings.ts) and the tray menu feed (desktop/trayMenuFeed.ts).
// Every animation frame and every DOM change is scanned for text, aria-label, placeholder or title equal to an English
// catalog key (what t() shows for a key with no English text), and console errors for a missing English string fail too.
import { expect, test, type Page } from "@playwright/test";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

test.skip(process.env.GOAT2_ENTRY_HEADROOM_AUDIT !== "1", "Run with playwright.entry-headroom.config.ts against a production build");

const translations = resolve(dirname(fileURLToPath(import.meta.url)), "../src/i18n/translations");
const catalog = (locale: "en" | "ko"): Record<string, string> =>
  Object.assign({}, ...readdirSync(join(translations, locale)).filter((name) => name.endsWith(".json"))
    .map((name) => JSON.parse(readFileSync(join(translations, locale, name), "utf8")) as Record<string, string>));
const CATALOGS = { en: catalog("en"), ko: catalog("ko") } as const;
const KEYS = Object.keys(CATALOGS.en);
// Slow chunks: the first open happens while the chunk is still on its way, so the empty-then-filled path is the one tested.
const SLOW_CHUNK = /\/assets\/(ModelPickerPanel|threadMenu|desktopText|trayMenuFeed)-[\w-]+\.js$/;
const SLOW_MS = 1_500;

interface Watch { readonly delayed: string[]; readonly errors: string[] }

async function watch(page: Page, desktop: boolean): Promise<Watch> {
  const delayed: string[] = [];
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error" && /no English text|did not load|dynamically imported module/i.test(message.text())) errors.push(message.text());
  });
  await page.route(SLOW_CHUNK, async (route) => {
    delayed.push(new URL(route.request().url()).pathname.split("/").pop()!.replace(/-[\w-]+\.js$/, ""));
    await new Promise((done) => setTimeout(done, SLOW_MS));
    await route.continue();
  });
  await page.addInitScript(({ keys, desktop }) => {
    const known = new Set(keys);
    const found: string[] = [];
    (window as unknown as { __rawKeys: string[] }).__rawKeys = found;
    const scan = () => {
      const root = document.body;
      if (!root) return;
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        const text = node.textContent?.trim();
        if (text && known.has(text)) found.push(text);
      }
      for (const element of root.querySelectorAll("[aria-label], [placeholder], [title]")) {
        for (const name of ["aria-label", "placeholder", "title"]) {
          const value = element.getAttribute(name)?.trim();
          if (value && known.has(value)) found.push(name + "=" + value);
        }
      }
    };
    const frame = () => { scan(); requestAnimationFrame(frame); };
    requestAnimationFrame(frame);
    new MutationObserver(scan).observe(document, { subtree: true, childList: true, characterData: true, attributes: true });
    if (desktop) {
      const bridge = window as unknown as { __uiStrings: unknown[]; __trayMenus: unknown[] };
      bridge.__uiStrings = [];
      bridge.__trayMenus = [];
      Object.defineProperty(window, "goat2Desktop", {
        configurable: true,
        value: {
          platform: "darwin",
          setNotificationBadge: async () => {},
          setUiStrings: (payload: unknown) => { bridge.__uiStrings.push(payload); },
          setTrayMenu: (menu: unknown) => { bridge.__trayMenus.push(menu); },
          onTrayAction: () => () => {},
        },
      });
    }
  }, { keys: KEYS, desktop });
  return { delayed, errors };
}

const rawKeys = (page: Page) => page.evaluate(() => (window as unknown as { __rawKeys: string[] }).__rawKeys);

for (const [browserLocale, locale] of [["en-US", "en"], ["ko-KR", "ko"]] as const) {
  test.describe(`${locale}`, () => {
    test.use({ locale: browserLocale });
    const text = (key: string) => CATALOGS[locale][key] ?? CATALOGS.en[key]!;

    test("the model picker and the sidebar row menu show translated text from their first frame", async ({ page }, info) => {
      const seen = await watch(page, false);
      await page.goto("/?fake=1NEM-1");
      const composer = page.locator("[data-goat2-composer]");
      await expect(composer.locator("[data-model-chip-label]")).toBeVisible();
      // Model picker: opened while its chunk is still delayed, then filled in.
      await composer.locator("[data-model-chip-label]").click();
      const popup = page.locator("[data-model-chip-popup]");
      await expect(popup.getByPlaceholder(text("providers.modelChip.searchModels"))).toBeVisible({ timeout: 10_000 });
      await expect(popup).toContainText(text("modelChip.effort.standard"));
      await page.screenshot({ path: info.outputPath(`model-picker-${locale}.png`) });
      await page.keyboard.press("Escape");
      await expect(popup).toHaveCount(0);
      // Sidebar row menu: a right-click on a thread row.
      const row = page.locator("[data-testid=sidebar-row-card]").first();
      await row.click({ button: "right" });
      const menu = page.locator("[data-context-menu]");
      await expect(menu.getByText(text("sidebar.menu.more"), { exact: true })).toBeVisible({ timeout: 10_000 });
      await page.screenshot({ path: info.outputPath(`thread-menu-${locale}.png`) });
      await page.keyboard.press("Escape");
      expect(seen.delayed).toEqual(expect.arrayContaining(["ModelPickerPanel", "threadMenu"]));
      expect(await rawKeys(page)).toEqual([]);
      expect(seen.errors).toEqual([]);
    });

    test("the desktop app gets its native menu strings and tray menu in this language", async ({ page }) => {
      const seen = await watch(page, true);
      await page.goto("/?fake=1NEM-1");
      await expect(page.locator("[data-goat2-composer]")).toBeVisible();
      const strings = () => page.evaluate(() => (window as unknown as { __uiStrings: Array<{ locale: string; strings: Record<string, string> }> }).__uiStrings.at(-1) ?? null);
      await expect.poll(async () => (await strings())?.locale, { timeout: 15_000 }).toBe(locale);
      const sent = (await strings())!;
      expect(sent.strings.actualSize).toBe(text("desktop.actualSize"));
      expect(Object.values(sent.strings).filter((value) => value.startsWith("desktop."))).toEqual([]);
      await expect.poll(() => page.evaluate(() => (window as unknown as { __trayMenus: unknown[] }).__trayMenus.length), { timeout: 15_000 }).toBeGreaterThan(0);
      expect(seen.delayed).toEqual(expect.arrayContaining(["desktopText", "trayMenuFeed"]));
      expect(await rawKeys(page)).toEqual([]);
      expect(seen.errors).toEqual([]);
    });
  });
}
