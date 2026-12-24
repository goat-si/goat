// The first page a person opens in Korean is Korean from its first frame: Settings, Fleet, and a thread with its terminal
// drawer open. The Korean catalogs are held back for a moment, and every frame and every DOM change until the page is
// complete is read. A text that is English while the Korean catalog has another word for it, or a bare catalog key, fails.
import { expect, test, type Page } from "@playwright/test";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const i18n = resolve(dirname(fileURLToPath(import.meta.url)), "../src/i18n");
const catalog = (locale: "en" | "ko"): Record<string, string> =>
  Object.assign({}, ...readdirSync(join(i18n, "translations", locale)).filter((name) => name.endsWith(".json"))
    .map((name) => JSON.parse(readFileSync(join(i18n, "translations", locale, name), "utf8")) as Record<string, string>));
const en = catalog("en");
const ko = catalog("ko");
const korean = new Set(Object.values(ko));
/** English interface texts with a Korean form. Text with a placeholder never shows as written, and one word can be data. */
const ENGLISH = Object.keys(en).filter((key) => /[가-힣]/.test(ko[key]!)).map((key) => en[key]!)
  .filter((text) => / /.test(text) && !text.includes("{") && !korean.has(text));
/** A loaded machine draws the first page late; how long that takes is not what these tests are about. */
const READY_MS = 20_000;
/** The Korean catalogs: the dev server's modules and the build's chunks. */
const KOREAN_FILES = /\/(?:src\/i18n\/(?:lifted-)?translations\/ko\.(?:ts|json)|assets\/ko-[\w-]+\.js)(?:\?|$)/;

interface Seen { readonly wrong: string[]; readonly korean: boolean; readonly drawer: boolean }

/** Opens the page with `open` while the Korean catalogs are held back, and lets them go once frames were drawn without them. */
async function startInKorean(page: Page, open: () => Promise<unknown>): Promise<void> {
  let held = 0;
  let release = () => {};
  const released = new Promise<void>((resolve) => { release = resolve; });
  await page.route(KOREAN_FILES, async (route) => {
    held++;
    await released;
    await route.continue();
  });
  await page.addInitScript(({ english, keys }) => {
    localStorage.setItem("goat2:v1-client-settings", JSON.stringify({ ...JSON.parse(localStorage.getItem("goat2:v1-client-settings") ?? "{}"), language: "ko" }));
    const wrong = new Set([...english, ...keys]);
    const seen = { wrong: [] as string[], korean: false, drawer: false };
    (window as unknown as { __seen: typeof seen }).__seen = seen;
    const read = (value: string | null | undefined) => {
      const text = value?.trim();
      if (!text) return;
      if (/[가-힣]/.test(text)) seen.korean = true;
      if (wrong.has(text) && !seen.wrong.includes(text)) seen.wrong.push(text);
    };
    const scan = () => {
      if (!document.body) return;
      if (document.querySelector("[data-thread-terminal-drawer]")) seen.drawer = true;
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        if (!node.parentElement?.closest("script, style, code, pre")) read(node.textContent);
      }
      for (const element of document.body.querySelectorAll("[aria-label], [placeholder], [title]")) {
        for (const name of ["aria-label", "placeholder", "title"]) read(element.getAttribute(name));
      }
    };
    const frame = () => { scan(); requestAnimationFrame(frame); };
    requestAnimationFrame(frame);
    new MutationObserver(scan).observe(document, { subtree: true, childList: true, characterData: true, attributes: true });
  }, { english: ENGLISH, keys: Object.keys(en) });
  await open();
  await expect.poll(() => held, { message: "the page asked for the Korean catalogs", timeout: READY_MS }).toBeGreaterThan(0);
  await drawFrames(page, 20);
  release();
}

const drawFrames = (page: Page, count: number) => page.evaluate((frames) => new Promise<void>((done) => {
  const next = (left: number) => { if (left === 0) done(); else requestAnimationFrame(() => next(left - 1)); };
  next(frames);
}), count);

const seen = (page: Page) => page.evaluate(() => (window as unknown as { __seen: Seen }).__seen);

async function expectOnlyKorean(page: Page, data: ReadonlyArray<string> = []) {
  // The pages that load after the first frame are read too.
  await page.waitForLoadState("networkidle");
  await drawFrames(page, 2);
  const result = await seen(page);
  expect(result.wrong.filter((text) => !data.includes(text))).toEqual([]);
  expect(result.korean).toBe(true);
}

for (const [name, scene, marker, data] of [
  ["Settings > General", "settings-general", '[data-settings-page="general"]', []],
  ["Settings > Storage", "storage-measure", "[data-settings-page]", []],
  ["Settings > Providers", "2LEV-2", "[data-settings-page]", []],
  // The demo host's own machine has the name "This device" (fake-host/scenes.ts), which is data and stays as it is.
  ["Fleet", "fleet-unified", "[data-main-well]", ["This device"]],
] as const) {
  test(name + " opens in Korean without an English frame", async ({ page }) => {
    await startInKorean(page, () => page.goto("/?fake=" + scene, { waitUntil: "commit" }));
    await expect(page.locator(marker).first()).toBeVisible({ timeout: READY_MS });
    await expectOnlyKorean(page, data);
  });
}

test("a thread with its terminal drawer open starts in Korean without an English frame", async ({ page }) => {
  const drawer = page.locator("[data-thread-terminal-drawer]:visible");
  // The header's button: the shortcut opens a Space pane in a wide window (mux/useMuxTerminals.tsx).
  const toggle = page.locator("[data-terminal-drawer-toggle]").first();
  await page.goto("/?fake=1NEM-1");
  await toggle.click({ timeout: READY_MS });
  await expect(drawer).toHaveCount(1, { timeout: READY_MS });
  await startInKorean(page, () => page.reload({ waitUntil: "commit" }));
  // The demo host has no terminals after a reload, so the restored drawer draws and then closes. Opened again, its own
  // words are read as well.
  await expect.poll(async () => (await seen(page)).drawer, { message: "the restored drawer was drawn", timeout: READY_MS }).toBe(true);
  await page.waitForLoadState("networkidle");
  if (await drawer.count() === 0) await toggle.click();
  await expect(drawer).toHaveCount(1);
  await expectOnlyKorean(page);
});

/** The page's first interface text, and when it was there. The start screen of index.html is there from the first
 * moment and carries its late notice hidden, so its text does not count. */
async function watchFirstText(page: Page, language: "en" | "ko") {
  await page.addInitScript((value) => {
    localStorage.setItem("goat2:v1-client-settings", JSON.stringify({ language: value }));
    const first = { at: 0 };
    (window as unknown as { __first: typeof first }).__first = first;
    new MutationObserver(() => {
      const drawn = [...(document.querySelector("#root")?.children ?? [])].filter((child) => !child.matches('[data-boot-shell="html"]'));
      if (!first.at && drawn.some((child) => child.textContent?.trim())) first.at = performance.now();
    }).observe(document, { subtree: true, childList: true, characterData: true });
  }, language);
}
const firstTextAt = (page: Page) => page.evaluate(() => (window as unknown as { __first: { at: number } }).__first.at);
const TITLE = "settings.general.browser.appearanceTitle";
const general = (page: Page) => page.locator('[data-settings-page="general"]').first();
/** GOAT 1's lifted words are a file of their own: the language row's label comes from it. */
const englishLiftedLabel = (page: Page) => general(page).locator('[aria-label="Language"]');

test("English waits for no word file", async ({ page }) => {
  const asked: string[] = [];
  page.on("request", (request) => { if (/translations\/(?!en)|\/assets\/(?:de|es|fr|ja|ko|pt-BR|ru|zh)-/.test(request.url())) asked.push(request.url()); });
  await watchFirstText(page, "en");
  await page.goto("/?fake=settings-general");
  await expect(general(page)).toBeVisible({ timeout: READY_MS });
  expect(asked).toEqual([]);
});

test("word files that take longer than the limit: the page opens in English and turns Korean when they arrive", async ({ page }) => {
  let release = () => {};
  const held = new Promise<void>((resolve) => { release = resolve; });
  await page.route(KOREAN_FILES, async (route) => { await held; await route.continue(); });
  await watchFirstText(page, "ko");
  await page.goto("/?fake=settings-general");
  await expect(general(page)).toBeVisible({ timeout: READY_MS });
  await expect(general(page)).toContainText(en[TITLE]!);
  await expect(englishLiftedLabel(page)).toHaveCount(1);
  expect(await firstTextAt(page)).toBeGreaterThan(2_900);
  release();
  await expect(general(page)).toContainText(ko[TITLE]!);
  await expect(englishLiftedLabel(page)).toHaveCount(0);
});

test("word files that fail: the page opens in English at once and turns Korean when a later try works", async ({ page }) => {
  let failed = 0;
  let broken = true;
  await page.route(KOREAN_FILES, async (route) => {
    if (!broken) return route.continue();
    failed++;
    return route.abort();
  });
  await watchFirstText(page, "ko");
  await page.goto("/?fake=settings-general");
  await expect(general(page)).toBeVisible({ timeout: READY_MS });
  expect(failed).toBeGreaterThan(0);
  await expect(general(page)).toContainText(en[TITLE]!);
  await expect(englishLiftedLabel(page)).toHaveCount(1);
  broken = false;
  await expect(general(page)).toContainText(ko[TITLE]!, { timeout: 15_000 });
  await expect(englishLiftedLabel(page)).toHaveCount(0);
});
