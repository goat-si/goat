// Cmd/Ctrl with +, - or 0 in an artifact tab zooms that artifact only (ui-state/panelZoom.ts), on the demo host's
// "artifacts-gallery" and "artifact-links" scenes: every kind grows for real, the page around it does not, and a press in
// the chat stays the browser's. UX_SHOT_DIR names a folder for the captures. The browser tab and the desktop's View menu
// need the desktop app: apps/desktop/src/window/menuZoom.test.ts and browser/V1BrowserTabControls.test.tsx.
import { expect, test, type Page } from "@playwright/test";

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  await page.waitForTimeout(500);
  await page.screenshot({ path: dir ? dir + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

async function openGallery(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=artifacts-gallery");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
}

async function openArtifact(page: Page, title: string) {
  await page.locator("[data-artifact-row]").filter({ hasText: title }).first().click();
  await expect(page.locator("[data-artifact-viewer] [data-artifact-title]")).toHaveText(title);
}

/** The drawn height of the first match: what a person sees grow. */
const height = (page: Page, selector: string) => page.locator(selector).first().evaluate((el) => el.getBoundingClientRect().height);

test("zooms every kind of artifact and nothing around it", async ({ page }) => {
  await openGallery(page);
  const level = page.locator("[data-panel-zoom-level]");
  for (const [title, tab, selector] of [
    ["Latency review", "preview", "[data-artifact-text] h1, [data-artifact-text] h2"],
    ["Weekly throughput", "preview", "[data-artifact-body] [data-chart-json] text"],
    ["rateLimiter.ts", "preview", "[data-artifact-code] .line, [data-artifact-code] code"],
    ["rateLimiter.ts", "diff", ".artifact-diff tr"],
    ["Latency review", "code", "[data-artifact-code] .line, [data-artifact-code] code"],
  ] as const) {
    await openArtifact(page, title);
    await page.locator('[data-artifact-tab="' + tab + '"]').click();
    await page.locator(selector).first().waitFor();
    await page.waitForTimeout(400);
    await page.locator("[data-artifact-title]").click();
    await page.keyboard.press("Control+0");
    const before = await height(page, selector);
    const header = await height(page, ".artifact-viewer-title-row");
    for (let i = 0; i < 3; i += 1) await page.keyboard.press("Control+=");
    await expect(level).toHaveText("150%");
    await expect.poll(() => height(page, selector).then((h) => h / before), { message: title + " " + tab }).toBeGreaterThan(1.35);
    expect(await height(page, ".artifact-viewer-title-row")).toBe(header);
    // Nothing is cut off sideways: the content still wraps or scrolls inside the tab.
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await level.click();
    await expect(level).toHaveCount(0);
  }
});

test("zooms a drawing through its canvas and an HTML page through its frame", async ({ page }) => {
  await openGallery(page);
  await openArtifact(page, "Request path");
  await page.locator("[data-artifact-canvas]").focus();
  await page.keyboard.press("Control+=");
  await expect(page.locator("[data-artifact-zoom-level]")).toHaveText("125%");
  await expect(page.locator("[data-panel-zoom]")).toHaveCount(0);
  await page.locator("[data-artifact-zoom-level]").click();
  await expect(page.locator("[data-artifact-zoom-level]")).toHaveText("100%");

  await openArtifact(page, "Sidebar flicker report");
  const frame = page.locator('iframe[data-artifact-frame][data-shown="true"]');
  await expect(frame).toBeVisible();
  await page.waitForTimeout(400);
  const inner = () => frame.contentFrame().locator("body").evaluate(() => window.innerWidth);
  const box = async () => { const b = await frame.boundingBox(); return { width: Math.round(b?.width ?? 0), height: Math.round(b?.height ?? 0) }; };
  const [width, outer] = [await inner(), await box()];
  await page.locator("[data-artifact-title]").click();
  for (let i = 0; i < 3; i += 1) await page.keyboard.press("Control+=");
  // The page is laid out as a browser zooms it: the same place on screen, two thirds of the width inside.
  await expect.poll(inner).toBe(Math.round(width / 1.5));
  expect(await box()).toEqual(outer);

  // A phone preview stays 390 px wide to its document and grows on screen.
  await page.keyboard.press("Control+0");
  await page.locator('[data-artifact-viewport-option="mobile"]').click();
  await expect.poll(inner).toBe(388);
  await page.keyboard.press("Control+=");
  await page.keyboard.press("Control+=");
  await expect.poll(async () => (await box()).width).toBe(485);
  expect(await inner()).toBe(388);
});

test("keeps a level per artifact, and leaves the chord to the browser in the chat", async ({ page }) => {
  await openGallery(page);
  await openArtifact(page, "Latency review");
  await page.locator("[data-artifact-title]").click();
  await page.keyboard.press("Control+=");
  await expect(page.locator("[data-panel-zoom-level]")).toHaveText("110%");
  await openArtifact(page, "rateLimiter.ts");
  await expect(page.locator("[data-panel-zoom]")).toHaveCount(0);
  await openArtifact(page, "Latency review");
  await expect(page.locator("[data-panel-zoom-level]")).toHaveText("110%");

  await openThreadArtifact(page, "light", 1440);
  const taken = () => page.evaluate(() => (window as unknown as { zoomTaken: boolean[] }).zoomTaken);
  await page.evaluate(() => {
    const seen: boolean[] = [];
    (window as unknown as { zoomTaken: boolean[] }).zoomTaken = seen;
    window.addEventListener("keydown", (e) => { if (e.key === "=") { seen.push(e.defaultPrevented); e.preventDefault(); } });
  });
  await page.locator('[data-testid="composer-editor"]').first().click();
  await page.keyboard.press("Control+=");
  await page.locator("[data-right-panel=artifact] [data-artifact-title]").click();
  await page.keyboard.press("Control+=");
  expect(await taken()).toEqual([false, true]);
});

async function openThreadArtifact(page: Page, scheme: "light" | "dark", width: number) {
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=artifact-links");
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.locator("[data-markdown-artifact-link]").first().click();
  await expect(page.locator('[data-right-panel=artifact] iframe[data-shown="true"]')).toBeVisible();
}

for (const scheme of ["light", "dark"] as const) {
  for (const width of [1440, 390] as const) {
    test("capture: a zoomed artifact tab (" + scheme + ", " + String(width) + ")", async ({ page }) => {
      await openThreadArtifact(page, scheme, width);
      const viewer = page.locator("[data-right-panel=artifact] [data-artifact-viewer]");
      await viewer.locator("[data-artifact-title]").click();
      await shot(page, ["artifact-100", scheme, String(width)].join("-"));
      for (let i = 0; i < 2; i += 1) await page.keyboard.press("Control+=");
      await expect(viewer.locator("[data-panel-zoom-level]")).toHaveText("125%");
      // The control sits beside the view switch, and More stays on the title's row.
      const top = async (selector: string) => Math.round((await viewer.locator(selector).boundingBox())?.y ?? -1);
      expect(Math.abs((await top(".artifact-actions-menu > summary")) - (await top("[data-artifact-title]")))).toBeLessThan(12);
      await shot(page, ["artifact-125", scheme, String(width)].join("-"));
      await viewer.locator(".artifact-actions-menu > summary").click();
      await expect(viewer.locator("[data-artifact-menu-zoom]")).toContainText("125%");
      await shot(page, ["artifact-menu", scheme, String(width)].join("-"));
    });
  }
}
