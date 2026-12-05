import { expect, test, type Locator, type Page } from "@playwright/test";

// Overlay scrollbars on the thread list (docs/lanes/goat2_ts_overlay_scrollbars.md). Reads the pixels Chromium paints
// in the list's scrollbar gutter, so it checks the real scrollbar and not only the styles that drive it.

const SHOWN = 12; // largest channel difference from the gutter's first pixel once the thumb is painted
const HIDDEN = 4; // background only (antialiasing allowed)

// Headless Chromium hides every scrollbar unless Playwright's --hide-scrollbars default is dropped.
test.use({
  launchOptions: { executablePath: process.env.GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH, ignoreDefaultArgs: ["--hide-scrollbars"] },
});

async function openThreadList(page: Page): Promise<Locator> {
  await page.goto("/?fake=many-threads");
  await page.getByRole("button", { name: "Threads", exact: true }).first().click();
  await expect(page.locator('[data-testid="sidebar-row-card"]').first()).toBeVisible();
  // The list's own scroll element (LegendList), or the nearest scrolling ancestor, once the rows overflow it.
  await expect.poll(() => page.locator("[data-goat2-thread-list]").evaluate((list) => {
    const scrolls = (el: Element) => el.scrollHeight > el.clientHeight && /auto|scroll/.test(getComputedStyle(el).overflowY);
    let scroller = [list, ...list.querySelectorAll("*")].find(scrolls) ?? null;
    for (let p = list.parentElement; !scroller && p; p = p.parentElement) if (scrolls(p)) scroller = p;
    scroller?.setAttribute("data-test-scroller", "");
    return scroller !== null;
  }), { message: "the thread list overflows" }).toBe(true);
  return page.locator("[data-test-scroller]");
}

/** Largest channel difference inside the vertical scrollbar gutter: about 0 while it shows only the background. */
async function thumbContrast(page: Page, scroller: Locator): Promise<number> {
  const clip = await scroller.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const x = r.left + el.clientLeft + el.clientWidth;
    const width = r.right - parseFloat(getComputedStyle(el).borderRightWidth) - x;
    return { x, y: r.top + el.clientTop, width, height: el.clientHeight };
  });
  expect(clip.width, "the list keeps a scrollbar gutter").toBeGreaterThan(0);
  const png = await page.screenshot({ clip });
  return page.evaluate(async (b64) => {
    const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${b64}`)).blob());
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    const ctx = canvas.getContext("2d")!;
    ctx.drawImage(bitmap, 0, 0);
    const d = ctx.getImageData(0, 0, bitmap.width, bitmap.height).data;
    let max = 0;
    for (let i = 0; i < d.length; i += 4) {
      for (let c = 0; c < 3; c++) max = Math.max(max, Math.abs(d[i + c]! - d[c]!));
    }
    return max;
  }, png.toString("base64"));
}

test("thread list scrollbar: hidden at rest, shown on hover and while scrolling, hidden again after", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 720 });
  const scroller = await openThreadList(page);
  // The left of the window up to the thread list's right edge: the rail and the whole sidebar.
  const sidebarClip = await scroller.evaluate((el) => ({ x: 0, y: 0, width: Math.ceil(el.getBoundingClientRect().right) + 8, height: innerHeight }));
  const shot = (name: string) => page.screenshot({ clip: sidebarClip, path: test.info().outputPath(name) });
  await page.mouse.move(1270, 710);
  await page.waitForTimeout(1500); // let any load-time scroll and its reveal settle
  await shot("sidebar-rest.png");
  expect(await thumbContrast(page, scroller), "no thumb at rest").toBeLessThanOrEqual(HIDDEN);
  const restWidth = await scroller.evaluate((el) => el.clientWidth);

  await scroller.hover();
  await expect.poll(() => thumbContrast(page, scroller), { message: "thumb on hover" }).toBeGreaterThanOrEqual(SHOWN);
  await shot("sidebar-hover.png");
  expect(await scroller.evaluate((el) => el.clientWidth), "no layout shift").toBe(restWidth);

  await page.mouse.move(1270, 710);
  await expect.poll(() => thumbContrast(page, scroller), { message: "hidden after the pointer leaves" }).toBeLessThanOrEqual(HIDDEN);

  // Scrolling with the pointer elsewhere (keyboard, scrollIntoView, a drag that left the list) still shows the thumb.
  const scrolledAt = await scroller.evaluate((el) => {
    el.scrollTop += 240;
    return performance.now();
  });
  await expect.poll(() => thumbContrast(page, scroller), { message: "thumb while scrolling" }).toBeGreaterThanOrEqual(SHOWN);
  await shot("sidebar-scrolling.png");
  await expect.poll(() => thumbContrast(page, scroller), { message: "hidden after scrolling stops", timeout: 4000 }).toBeLessThanOrEqual(HIDDEN);
  const hiddenAfter = await page.evaluate((t) => performance.now() - t, scrolledAt);
  expect(hiddenAfter, "stays for about 800 ms after the last scroll").toBeGreaterThanOrEqual(700);
  expect(await scroller.evaluate((el) => el.clientWidth), "no layout shift").toBe(restWidth);
});
