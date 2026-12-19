// The surfaces the entry headroom slice moved out of the first frame (devlog 2026-12-19-bot-sprint-web-entry-bundle-headroom)
// render translated text from their first painted frame, in English and Korean, also when their chunk is late: the model
// chip's picker panel (providers/deferredModelPicker.ts) and, on the desktop app, the native menu strings
// (desktop/useDesktopStrings.ts) and the tray menu feed (desktop/trayMenuFeed.ts). Each of their chunks is held until
// the test lets it through, after the gesture or the first frame that would need it, so the cold path always runs.
// Every animation frame and every DOM change is scanned for text, aria-label, placeholder or title equal to an English
// catalog key (what t() shows for a key with no English text); console errors for a missing English string fail too.
import { expect, test, type Page } from "@playwright/test";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

test.skip(process.env.GOAT2_ENTRY_HEADROOM_AUDIT !== "1", "Run with playwright.entry-headroom.config.ts against a production build"); // discipline-allow: test-unreasoned-skip needs the production build its config serves

const translations = resolve(dirname(fileURLToPath(import.meta.url)), "../src/i18n/translations");
const catalog = (locale: "en" | "ko"): Record<string, string> =>
  Object.assign({}, ...readdirSync(join(translations, locale)).filter((name) => name.endsWith(".json"))
    .map((name) => JSON.parse(readFileSync(join(translations, locale, name), "utf8")) as Record<string, string>));
const CATALOGS = { en: catalog("en"), ko: catalog("ko") } as const;
const KEYS = Object.keys(CATALOGS.en);
const HELD_CHUNKS = ["ModelPickerPanel", "desktopText", "trayMenuFeed"] as const;
type HeldChunk = (typeof HELD_CHUNKS)[number];
const HELD = new RegExp(`/assets/(${HELD_CHUNKS.join("|")})-[\\w-]+\\.js$`);

interface Hold { readonly requested: Promise<void>; release(): void }
interface Watch { readonly holds: Record<HeldChunk, Hold>; readonly errors: string[] }

function hold(): Hold & { arrive(): void; released: Promise<void> } {
  let arrive!: () => void;
  let release!: () => void;
  const requested = new Promise<void>((done) => { arrive = done; });
  const released = new Promise<void>((done) => { release = done; });
  return { requested, released, arrive, release };
}

let openHolds: Hold[] = [];
test.afterEach(() => { for (const held of openHolds) held.release(); openHolds = []; });

async function watch(page: Page, desktop: boolean): Promise<Watch> {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error" && /no English text|did not load|dynamically imported module/i.test(message.text())) errors.push(message.text());
  });
  const holds = Object.fromEntries(HELD_CHUNKS.map((name) => [name, hold()])) as Record<HeldChunk, ReturnType<typeof hold>>;
  openHolds = Object.values(holds);
  await page.route(HELD, async (route) => {
    const name = HELD.exec(new URL(route.request().url()).pathname)![1] as HeldChunk;
    holds[name].arrive();
    await holds[name].released;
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
  return { holds, errors };
}

const rawKeys = (page: Page) => page.evaluate(() => (window as unknown as { __rawKeys: string[] }).__rawKeys);

for (const [browserLocale, locale] of [["en-US", "en"], ["ko-KR", "ko"]] as const) {
  test.describe(`${locale}`, () => {
    test.use({ locale: browserLocale });
    const text = (key: string) => CATALOGS[locale][key] ?? CATALOGS.en[key]!;

    test("the model picker opened before its chunk arrives shows translated text from its first frame", async ({ page }, info) => {
      const seen = await watch(page, false);
      await page.goto("/?fake=1NEM-1");
      const chip = page.locator("[data-goat2-composer] [data-model-chip-label]");
      await expect(chip).toBeVisible();
      // The scene's thread has a turn running: the composer's primary action is Stop, before and after the Escape below.
      const stopAction = page.locator('[data-goat2-composer] [data-composer-primary-action][data-action-state="stop"]');
      await expect(stopAction).toHaveCount(1);
      await chip.click();
      // The panel's chunk is held: the open popup is there and draws nothing of the panel yet.
      await seen.holds.ModelPickerPanel.requested;
      const popup = page.locator("[data-model-chip-popup]");
      await expect(popup).toHaveCount(1);
      await expect(popup).toHaveText("");
      // Escape while the panel is still on its way closes the popup (the chip owns it) and never reaches the turn's stop.
      await page.keyboard.press("Escape");
      await expect(popup).toHaveCount(0);
      await expect(stopAction).toHaveCount(1);
      await chip.click();
      await expect(popup).toHaveText("");
      seen.holds.ModelPickerPanel.release();
      await expect(popup.getByPlaceholder(text("providers.modelChip.searchModels"))).toBeVisible({ timeout: 10_000 });
      await expect(popup).toContainText(text("modelChip.effort.standard"));
      await page.screenshot({ path: info.outputPath(`model-picker-${locale}.png`) });
      await page.keyboard.press("Escape");
      await expect(popup).toHaveCount(0);
      expect(await rawKeys(page)).toEqual([]);
      expect(seen.errors).toEqual([]);
    });

    test("a picker panel chunk that fails to load says so inside the open popup, and Try again there brings the panel", async ({ page }) => {
      const seen = await watch(page, false);
      let failed = 0;
      let reachable = false;
      // Every request for the panel fails (the idle preload's and the open's) until the notice is up; Try again goes through.
      await page.route(/\/assets\/ModelPickerPanel-[\w-]+\.js$/, async (route) => {
        if (!reachable) {
          failed += 1;
          await route.abort("failed");
          return;
        }
        await route.fallback();
      });
      seen.holds.ModelPickerPanel.release();
      await page.goto("/?fake=1NEM-1");
      const chip = page.locator("[data-goat2-composer] [data-model-chip-label]");
      await expect(chip).toBeVisible();
      await chip.click();
      const popup = page.locator("[data-model-chip-popup]");
      const notice = popup.locator("[data-model-picker-load-failed] [data-deferred-load-failed]");
      await expect(notice).toContainText(text("app.chunkLoadFailed"));
      expect(failed).toBeGreaterThan(0);
      reachable = true;
      await notice.getByRole("button", { name: text("app.errorBoundary.tryAgain") }).click();
      await expect(popup).toHaveCount(1);
      await expect(popup.getByPlaceholder(text("providers.modelChip.searchModels"))).toBeVisible({ timeout: 10_000 });
      expect(await rawKeys(page)).toEqual([]);
    });

    test("the desktop app gets its native menu strings and tray menu in this language once their chunks arrive", async ({ page }) => {
      const seen = await watch(page, true);
      await page.goto("/?fake=1NEM-1");
      await expect(page.locator("[data-goat2-composer]")).toBeVisible();
      await Promise.all([seen.holds.desktopText.requested, seen.holds.trayMenuFeed.requested]);
      const bridge = () => page.evaluate(() => {
        const sent = window as unknown as { __uiStrings: Array<{ locale: string; strings: Record<string, string> }>; __trayMenus: unknown[] };
        return { strings: sent.__uiStrings.at(-1) ?? null, trayMenus: sent.__trayMenus.length };
      });
      // Held: the first frame drew without them and nothing was sent yet.
      expect(await bridge()).toEqual({ strings: null, trayMenus: 0 });
      seen.holds.desktopText.release();
      seen.holds.trayMenuFeed.release();
      await expect.poll(async () => (await bridge()).strings?.locale, { timeout: 15_000 }).toBe(locale);
      const sent = (await bridge()).strings!;
      expect(sent.strings.actualSize).toBe(text("desktop.actualSize"));
      expect(Object.values(sent.strings).filter((value) => value.startsWith("desktop."))).toEqual([]);
      await expect.poll(async () => (await bridge()).trayMenus, { timeout: 15_000 }).toBeGreaterThan(0);
      expect(await rawKeys(page)).toEqual([]);
      expect(seen.errors).toEqual([]);
    });
  });
}
