// Owner report 2026-12-07: dragging the sidebar or right-panel splitter while typing in the composer stalled the split
// until typing stopped. Each drag frame rewrote an inherited custom property (--goat2-sidebar-width on the frame root,
// --resizable-width on the panel host), so every frame restyled the whole app, and keystrokes competed for the same
// main thread; the cost grows with the thread and the PR diff. This drives each splitter with keys pressed between
// pointer moves, checks the width follows the pointer at every step, and reads Chrome's trace to check that a drag
// frame restyles only the elements that read the width (pointer down and up still restyle the page once each for the
// drag cursor).
import { expect, test, type Browser, type Locator, type Page } from "@playwright/test";

type Splitter = { scene: string; handle: string; panel: string; host: string; step: number; openRightPanel?: boolean };

const splitters: Record<string, Splitter> = {
  "thread sidebar": { scene: "1NEM-1", handle: "[data-sidebar-resize-handle]", panel: "[data-sidebar-col]", host: "[data-thread-frame]", step: 6 },
  "bot home sidebar": { scene: "1QM8-2", handle: "[data-sidebar-resize-handle]", panel: "[data-resizable-sidebar]", host: "[data-shell-root]", step: 6 },
  "thread right panel": {
    scene: "1NEM-1",
    handle: "[data-preview-panel-mode] > [data-resize-handle=vertical]",
    panel: "[data-preview-panel-mode]",
    host: "[data-preview-panel-mode]",
    step: -6,
    openRightPanel: true,
  },
};

const width = (panel: Locator) => panel.evaluate((el) => Math.round(el.getBoundingClientRect().width));
const nextFrame = (page: Page) => page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));

async function restyleCounts(browser: Browser, page: Page, drive: () => Promise<void>): Promise<number[]> {
  await browser.startTracing(page, { categories: ["devtools.timeline"] });
  await drive();
  const trace = JSON.parse((await browser.stopTracing()).toString()) as { traceEvents: Array<{ name: string; args?: { elementCount?: number } }> };
  const passes = trace.traceEvents.filter((e) => e.name === "UpdateLayoutTree");
  // A trace without the counts proves nothing: every style pass must report how many elements it touched.
  expect(passes.length, "style passes in the trace").toBeGreaterThan(0);
  expect(passes.every((e) => typeof e.args?.elementCount === "number"), "every style pass reports elementCount").toBe(true);
  return passes.map((e) => e.args!.elementCount!);
}

for (const [name, s] of Object.entries(splitters)) {
  test(`${name} follows the pointer while typing in the composer`, async ({ page, browser }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto(`/?fake=${s.scene}`);
    if (s.openRightPanel) await page.locator("[data-right-panel-toggle]").first().click();
    const handle = page.locator(s.handle).first();
    const panel = page.locator(s.panel).first();
    await expect(handle).toBeVisible();
    const composer = page.locator('[contenteditable="true"]').last();
    await composer.click();
    const box = (await handle.boundingBox())!;
    const x = box.x + box.width / 2;
    const y = box.y + Math.min(box.height / 2, 400);
    const start = await width(panel);
    // The element the drag writes the width on; everything under it inherited the width before the fix.
    const total = await page.locator(s.host).first().evaluate((el) => el.querySelectorAll("*").length);
    const seen: number[] = [];
    const counts = await restyleCounts(browser, page, async () => {
      await page.mouse.move(x, y);
      await page.mouse.down();
      for (let i = 1; i <= 6; i += 1) {
        await page.keyboard.press("KeyA");
        await page.mouse.move(x + s.step * i, y);
        await nextFrame(page);
        seen.push(await width(panel));
      }
      await page.mouse.up();
    });
    // The width a person sees tracks the pointer at every step, keys and all.
    expect(seen).toEqual([1, 2, 3, 4, 5, 6].map((i) => start + Math.abs(s.step) * i));
    // The typed text landed in the composer.
    await expect(composer).toContainText("aaaaaa");
    // Only pointer down and up (the drag cursor on body) may restyle most of what sits under the width's host.
    expect(counts.filter((n) => n > total * 0.4).length, `restyle sizes ${counts.join(",")} against ${total} under the host`).toBeLessThanOrEqual(2);
  });
}
