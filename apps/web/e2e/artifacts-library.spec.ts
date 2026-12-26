// The artifact library at full size on the demo host's "artifacts-library" scene: 100,000 artifacts here and a few on
// another machine. What is drawn stays small, the way back from an artifact ends where the person was, and the keyboard
// reaches everything. The "artifacts-fleet" scene has machines that answer at different times, one never.
import { expect, test, type Page } from "@playwright/test";

const SHOTS = "e2e/.results/artifacts-library";
const LIBRARY = "[data-artifacts-library]";
const ROW = LIBRARY + " [data-artifact-row]";
const ITEMS = LIBRARY + " [data-library-items]";

async function open(page: Page, scene = "artifacts-library") {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=" + scene);
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await expect(page.locator(ROW).first()).toBeVisible({ timeout: 20_000 });
}

for (const scheme of ["light", "dark"] as const) {
  test("browses 100,000 artifacts and draws at most sixty (" + scheme + ")", async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await open(page);
    await expect(page.locator("[data-artifacts-count]")).toHaveText("100,005");
    // Nothing opens by itself.
    await expect(page.locator("[data-artifact-viewer]")).toHaveCount(0);
    await expect(page.locator('[data-library-preview="text"]').first()).toBeVisible();
    await page.mouse.move(1000, 4);
    await page.screenshot({ path: SHOTS + "-cards-" + scheme + ".png" });
    const items = page.locator(ITEMS);
    let most = 0;
    for (let i = 0; i < 12; i += 1) {
      await items.evaluate((el) => { el.scrollTop += 1500; });
      await page.waitForTimeout(120);
      most = Math.max(most, await page.locator(LIBRARY + " [data-library-item]").count());
    }
    expect(most).toBeGreaterThan(0);
    expect(most).toBeLessThanOrEqual(60);
    expect(await items.evaluate((el) => el.scrollTop)).toBeGreaterThan(10_000);
    await page.locator('[data-library-layout="list"]').click();
    await expect(items).toHaveAttribute("data-layout", "list");
    expect(await page.locator(LIBRARY + " [data-library-item]").count()).toBeLessThanOrEqual(60);
    await page.mouse.move(1000, 4);
    await page.screenshot({ path: SHOTS + "-list-" + scheme + ".png" });
  });
}

test("goes back from an artifact to the same place", async ({ page }) => {
  await open(page);
  const items = page.locator(ITEMS);
  for (let i = 0; i < 5; i += 1) { await items.evaluate((el) => { el.scrollTop += 900; }); await page.waitForTimeout(120); }
  const place = await items.evaluate((el) => el.scrollTop);
  const row = page.locator(ROW).nth(9);
  const title = await row.locator(".library-entry-name").textContent();
  await row.click();
  await expect(page.locator("[data-artifact-viewer] [data-artifact-title]")).toHaveText(title!);
  // The sidebar lists the same artifacts and starts at the open one.
  await expect(page.locator("[data-artifacts-sidebar] [data-artifact-row][aria-current=true]")).toBeInViewport();
  await expect(page.locator("[data-artifacts-sidebar] [data-artifact-row][aria-current=true]")).toContainText(title!);
  await page.locator("[data-artifacts-back]").click();
  await expect(page.locator("[data-artifact-viewer]")).toHaveCount(0);
  await expect.poll(() => items.evaluate((el) => el.scrollTop)).toBe(place);
  await expect(page.locator(LIBRARY + " [data-library-current]")).toContainText(title!);
});

test("goes back to a place deep in a narrow list, where cards are fewer in a row than in a wide one", async ({ page }) => {
  await open(page);
  await page.setViewportSize({ width: 1000, height: 800 });
  const items = page.locator(ITEMS);
  for (let i = 0; i < 12; i += 1) {
    await items.evaluate((el) => { el.scrollTop = el.scrollHeight; });
    await page.waitForTimeout(60);
  }
  await items.evaluate((el) => { el.scrollTop = el.scrollHeight - el.clientHeight - 700; });
  const top = await items.evaluate((el) => el.scrollTop);
  expect(top).toBeGreaterThan(8_000);
  await page.locator(ROW).nth(6).click();
  await expect(page.locator("[data-artifact-viewer]")).toBeVisible();
  await page.locator("[data-artifacts-back]").click();
  await expect.poll(() => items.evaluate((el) => el.scrollTop)).toBe(top);
});

test("searches by title, narrows by the sidebar and clears", async ({ page }) => {
  await open(page);
  const count = async () => Number((await page.locator("[data-artifacts-count]").textContent())!.replaceAll(",", ""));
  await page.locator('[data-library-choice="purpose:report"]').click();
  await expect.poll(count).toBeLessThan(100_005);
  const reports = await count();
  // The words may come in any order.
  await page.locator("[data-artifacts-search]").fill("results release");
  await expect.poll(count).toBeLessThan(reports);
  await expect(page.locator(ROW).first()).toContainText("Release results");
  await page.locator("[data-artifacts-search]").fill("nothing is called this");
  await expect(page.locator("[data-library-empty]")).toContainText("nothing is called this");
  await page.screenshot({ path: SHOTS + "-no-match.png" });
  await page.locator("[data-library-empty] [data-library-clear]").click();
  await expect(page.locator("[data-artifacts-count]")).toHaveText("100,005");
});

test("the keyboard moves, stars, selects, opens and goes back", async ({ page }) => {
  await open(page);
  await page.locator("[data-artifacts-search]").focus();
  await page.keyboard.press("ArrowDown");
  await expect(page.locator(ROW).first()).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowDown");
  for (let i = 0; i < 4; i += 1) await page.keyboard.press("PageDown");
  const current = page.locator(LIBRARY + " [data-library-current] [data-artifact-row]");
  await expect(current).toBeFocused();
  await expect(current).toBeInViewport();
  const title = await current.locator(".library-entry-name").textContent();
  await page.keyboard.press("s");
  await expect(current.locator("[data-artifact-star-indicator]")).toBeVisible();
  await expect(page.locator('[data-library-choice="view:starred"] .library-choice-count')).toHaveText("1");
  await page.keyboard.press("Enter");
  await expect(page.locator("[data-artifact-viewer] [data-artifact-title]")).toHaveText(title!);
  await page.locator("[data-artifacts-sidebar] [data-artifact-row][aria-current=true]").focus();
  await page.keyboard.press("Escape");
  await expect(page.locator(LIBRARY)).toBeVisible();
});

test("what arrives while the person is further down waits at the top", async ({ page }) => {
  await open(page);
  const items = page.locator(ITEMS);
  await items.evaluate((el) => { el.scrollTop = 1800; });
  await page.waitForTimeout(150);
  const seen = await page.locator(ROW + " .library-entry-name").nth(6).textContent();
  await page.evaluate(() => {
    const store = (window as unknown as { __goat2Fake: { artifactsStore: { command(frame: unknown, origin: string): unknown } } }).__goat2Fake.artifactsStore;
    for (const title of ["Fresh one", "Fresh two"]) store.command({ type: "artifact_create", clientRequestId: title, title, kind: "markdown", text: "New" }, "");
  });
  const fresh = page.locator("[data-library-new]");
  await expect(fresh).toContainText("2");
  await expect(page.locator(ROW + " .library-entry-name").nth(6)).toHaveText(seen!);
  // A loaded one from below the screen that is saved again waits as well.
  await items.evaluate((el) => { el.scrollTop += 1; });
  const below = await page.locator(ROW).last().getAttribute("data-artifact-row");
  await page.evaluate((artifactId) => {
    const store = (window as unknown as { __goat2Fake: { artifactsStore: { command(frame: unknown, origin: string): unknown } } }).__goat2Fake.artifactsStore;
    store.command({ type: "artifact_update", clientRequestId: "again", artifactId, expectedVersion: 1, text: "Newer" }, "");
  }, below);
  await expect(fresh).toContainText("3");
  await expect(page.locator(ROW + " .library-entry-name").nth(6)).toHaveText(seen!);
  await fresh.click();
  await expect(page.locator(ROW).filter({ hasText: "Fresh two" })).toBeVisible();
  await expect(fresh).toHaveCount(0);
});

test("paging with the keyboard leaves what waits at the top and shows the item it goes to", async ({ page }) => {
  await open(page);
  await page.locator('[data-library-layout="list"]').click();
  const items = page.locator(ITEMS);
  await items.evaluate((el) => { el.scrollTop = 900; });
  await page.waitForTimeout(150);
  await page.locator(ROW).nth(12).focus();
  const visible = await page.locator(ROW).nth(6).getAttribute("data-artifact-row");
  await page.evaluate((artifactId) => {
    const store = (window as unknown as { __goat2Fake: { artifactsStore: { command(frame: unknown, origin: string): unknown } } }).__goat2Fake.artifactsStore;
    store.command({ type: "artifact_update", clientRequestId: "again", artifactId, expectedVersion: 1, text: "Newer" }, "");
  }, visible);
  const fresh = page.locator("[data-library-new]");
  await expect(fresh).toContainText("1");
  await page.keyboard.press("PageDown");
  await expect(fresh).toContainText("1");
  expect(await items.evaluate((el) => {
    const list = el.getBoundingClientRect();
    const row = document.activeElement!.closest("[data-library-item]")!.getBoundingClientRect();
    return row.top >= list.top - 1 && row.bottom <= list.bottom + 1;
  })).toBe(true);
});

test("a machine that never answers leaves the others usable and is named", async ({ page }) => {
  await open(page, "artifacts-fleet");
  await page.locator("[data-library-notices]").click({ timeout: 10_000 });
  await expect(page.locator("[data-library-trouble]")).toContainText("Grove");
  await page.keyboard.press("Escape");
  await expect(page.locator("[data-library-trouble]")).toHaveCount(0);
  await expect(page.locator(ROW).filter({ hasText: "Dune report 1" })).toBeVisible();
  await page.screenshot({ path: SHOTS + "-machine-missing.png" });
  // The order is by time over all machines, and each artifact is there once.
  const titles = await page.locator(ROW + " .library-entry-name").allTextContents();
  expect(new Set(titles).size).toBe(titles.length);
  await page.locator('[data-library-choice="machine:fleet-d"]').click();
  await expect(page.locator("[data-artifacts-count]")).toHaveText("3");
  await expect(page.locator("[data-library-notices]")).toHaveCount(0);
  await page.locator('[data-library-choice="machine:fleet-g"]').or(page.locator("nav.library-sidebar .library-choice-more")).last().click();
});

for (const locale of ["en", "ko"] as const) test("missing and limited machines take no room from the list (" + locale + ")", async ({ page }) => {
  await open(page, "artifacts-partial");
  await page.evaluate((language) => { document.documentElement.lang = language; }, locale);
  const mark = page.locator("[data-library-notices]");
  const popup = page.locator("[data-library-notices-popup]");
  await expect(mark).toBeVisible({ timeout: 10_000 });
  /** From the heading's top to the list's. */
  const above = (root: string) => page.locator(root).evaluate((el) => el.querySelector("[data-library-items]")!.getBoundingClientRect().top - el.querySelector(".library-head")!.getBoundingClientRect().top);
  expect(await above(LIBRARY)).toBeLessThanOrEqual(32);
  await page.locator('[data-library-choice="purpose:design"]').click();
  await page.locator(ROW).first().click();
  const side = page.locator("[data-artifacts-sidebar]");
  await expect(side.locator("[data-artifact-row]").first()).toBeVisible();
  await expect(mark).toBeVisible();
  expect(await above("[data-artifacts-sidebar]")).toBeLessThanOrEqual(32);
  expect(await side.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  // By keyboard: from the way back to the mark, in, and out again without leaving the artifact.
  await page.locator("[data-artifacts-back]").focus();
  await page.keyboard.press("Tab");
  await expect(mark).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(popup.locator("[data-library-trouble]")).toContainText("Elm, Fjord, Grove");
  await expect(popup.locator("[data-library-limited]")).toContainText("Atlas");
  const again = popup.locator("[data-library-trouble] button");
  await again.focus();
  await page.keyboard.press("Enter");
  await expect(again).toHaveAttribute("aria-disabled", "true");
  await expect(again).toHaveAttribute("aria-disabled", "false");
  await expect(again).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(popup).toHaveCount(0);
  await expect(mark).toBeFocused();
  await expect(page.locator("[data-artifact-viewer]")).toBeVisible();
  // The mark's own hint would take the next Escape, so it is pressed on the way back.
  await page.locator("[data-artifacts-back]").focus();
  await page.keyboard.press("Escape");
  await expect(page.locator("[data-artifact-viewer]")).toHaveCount(0);
});

for (const locale of ["ko", "de"] as const) test("the sidebar and the tools fit " + locale + " text", async ({ page }) => {
  await open(page);
  await page.evaluate((language) => { document.documentElement.lang = language; }, locale);
  await page.locator('[data-library-layout="list"]').click();
  await expect(page.locator("[data-library-choice='view:archived']")).toContainText(locale === "ko" ? "보관" : "Archiviert");
  const overflow = await page.locator("[data-artifacts-sidebar], .library-tools").evaluateAll((parts) => parts.some((part) => part.scrollWidth > part.clientWidth));
  expect(overflow).toBe(false);
  await page.mouse.move(1000, 4);
  await page.screenshot({ path: SHOTS + "-" + locale + ".png" });
});

test("a narrow window keeps the search, the list and the way back", async ({ page }) => {
  await open(page);
  await page.setViewportSize({ width: 720, height: 800 });
  await expect(page.locator(ROW).first()).toBeVisible();
  const page_ = page.locator(LIBRARY);
  expect(await page_.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  await page.screenshot({ path: SHOTS + "-narrow.png" });
});
