import { expect, test, type Locator, type Page } from "@playwright/test";

// Scrollbars show on hover or while scrolling (docs/lanes/goat2_ts_overlay_scrollbars.md). Reads the pixels Chromium
// paints in scrollbar gutters. The owner's scope: the bars the app already shows are hidden at rest and come back
// unchanged on hover or scroll; no gutter changes width, and nothing that scrolled without a visible bar gains one.
// "Unchanged" is checked against the same page with this slice's rules deleted from the live stylesheet.

const SHOWN = 12; // largest channel difference inside the gutter once the thumb is painted
const HIDDEN = 4; // background only (antialiasing allowed)

// Headless Chromium hides every scrollbar unless Playwright's --hide-scrollbars default is dropped.
test.use({
  launchOptions: { executablePath: process.env.GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH, ignoreDefaultArgs: ["--hide-scrollbars"] },
});

type Clip = { x: number; y: number; width: number; height: number };

async function gutterClip(scroller: Locator): Promise<Clip> {
  const clip = await scroller.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const s = getComputedStyle(el);
    const x = r.left + el.clientLeft + el.clientWidth;
    return { x, y: r.top + el.clientTop, width: r.right - parseFloat(s.borderRightWidth) - x, height: el.clientHeight };
  });
  expect(clip.width, "the scroll area has a scrollbar gutter").toBeGreaterThan(0);
  return clip;
}

/** The gutter's pixels as [r, g, b, ...]. */
async function gutterPixels(page: Page, scroller: Locator): Promise<number[]> {
  const png = await page.screenshot({ clip: await gutterClip(scroller) });
  return page.evaluate(async (b64) => {
    const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${b64}`)).blob());
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    const ctx = canvas.getContext("2d")!;
    ctx.drawImage(bitmap, 0, 0);
    return [...ctx.getImageData(0, 0, bitmap.width, bitmap.height).data].filter((_, i) => i % 4 !== 3);
  }, png.toString("base64"));
}

/** Largest channel difference from the gutter's first pixel: about 0 while it shows only the background. */
async function thumbContrast(page: Page, scroller: Locator): Promise<number> {
  const px = await gutterPixels(page, scroller);
  let max = 0;
  for (let i = 0; i < px.length; i++) max = Math.max(max, Math.abs(px[i]! - px[i % 3]!));
  return max;
}

/** Deletes this slice's rules from every stylesheet, leaving the page as it was styled before the slice. */
async function deleteOverlayRules(page: Page): Promise<number> {
  return page.evaluate(() => {
    let deleted = 0;
    const visit = (list: CSSRuleList) => {
      for (let i = list.length - 1; i >= 0; i--) {
        const rule = list[i]!;
        const text = rule.cssText;
        const ours = rule instanceof CSSStyleRule && (/data-goat2-scroll|goat-ghostty-input ~/.test(text) || /scrollbar-color: transparent transparent/.test(text) && !/\.scrollbar-on-hover/.test(text));
        if (ours) { (rule.parentRule as CSSGroupingRule | null ?? rule.parentStyleSheet!).deleteRule(i); deleted++; }
        else if ("cssRules" in rule) visit((rule as CSSGroupingRule).cssRules);
      }
    };
    for (const sheet of document.styleSheets) { try { visit(sheet.cssRules); } catch { /* cross-origin */ } }
    return deleted;
  });
}

/** Polls a finder that runs in the page and returns the scroll area once it overflows; the area is marked for locators. */
async function markScroller(page: Page, find: () => Element | null | undefined, name: string): Promise<Locator> {
  await expect.poll(async () => {
    const handle = await page.evaluateHandle(find);
    const element = handle.asElement();
    if (!element) return false;
    return element.evaluate((el, n) => {
      el.setAttribute("data-test-scroller", n);
      return el.scrollHeight > el.clientHeight;
    }, name);
  }, { message: `${name} overflows` }).toBe(true);
  return page.locator(`[data-test-scroller="${name}"]`);
}

const away = (page: Page) => page.mouse.move(page.viewportSize()!.width - 3, page.viewportSize()!.height - 3);

async function checkBar(page: Page, scroller: Locator, shotName: string) {
  await away(page);
  await page.waitForTimeout(1500); // let any load-time scroll and its reveal settle
  const sidebarClip = { x: 0, y: 0, width: page.viewportSize()!.width, height: page.viewportSize()!.height };
  await page.screenshot({ clip: sidebarClip, path: test.info().outputPath(`${shotName}-rest.png`) });
  expect(await thumbContrast(page, scroller), "no bar at rest").toBeLessThanOrEqual(HIDDEN);
  const restWidth = await scroller.evaluate((el) => el.clientWidth);

  await scroller.hover();
  await expect.poll(() => thumbContrast(page, scroller), { message: "bar on hover" }).toBeGreaterThanOrEqual(SHOWN);
  await page.screenshot({ clip: sidebarClip, path: test.info().outputPath(`${shotName}-hover.png`) });
  expect(await scroller.evaluate((el) => el.clientWidth), "no layout shift on hover").toBe(restWidth);

  await away(page);
  await expect.poll(() => thumbContrast(page, scroller), { message: "hidden after the pointer leaves" }).toBeLessThanOrEqual(HIDDEN);

  // Scroll whichever way the area can go (a timeline opens at its bottom).
  const scrolledAt = await scroller.evaluate((el) => { el.scrollTop += el.scrollTop > 0 ? -120 : 120; return performance.now(); });
  await expect.poll(() => thumbContrast(page, scroller), { message: "bar while scrolling" }).toBeGreaterThanOrEqual(SHOWN);
  await page.screenshot({ clip: sidebarClip, path: test.info().outputPath(`${shotName}-scrolling.png`) });
  await expect.poll(() => thumbContrast(page, scroller), { message: "hidden after scrolling stops", timeout: 4000 }).toBeLessThanOrEqual(HIDDEN);
  expect(await page.evaluate((t) => performance.now() - t, scrolledAt), "stays about 800 ms after the last scroll").toBeGreaterThanOrEqual(700);

  // Shown, the bar is the one the app drew before this slice: same pixels, same width. Revealed by a scroll with the
  // pointer away, so no hover card opens over the gutter between the two captures.
  await away(page);
  const contrastOf = (px: number[]) => Math.max(...px.map((v, i) => Math.abs(v - px[i % 3]!)));
  let shown: number[] = [];
  for (let attempt = 0; attempt < 5 && contrastOf(shown.length ? shown : [0]) < SHOWN; attempt++) {
    await scroller.evaluate((el) => { el.scrollTop += el.scrollTop > 0 ? -40 : 40; });
    await page.waitForTimeout(150);
    shown = await gutterPixels(page, scroller);
  }
  expect(contrastOf(shown), "bar shown for the comparison").toBeGreaterThanOrEqual(SHOWN);
  await page.screenshot({ clip: await gutterClip(scroller), path: test.info().outputPath(`${shotName}-gutter-shown.png`) });
  expect(await deleteOverlayRules(page)).toBeGreaterThan(0);
  await page.waitForTimeout(200);
  const original = await gutterPixels(page, scroller);
  await page.screenshot({ clip: await gutterClip(scroller), path: test.info().outputPath(`${shotName}-gutter-original.png`) });
  expect(shown.length).toBe(original.length);
  expect(Math.max(...shown.map((v, i) => Math.abs(v - original[i]!))), "shown bar equals the original bar").toBeLessThanOrEqual(2);
  expect(await scroller.evaluate((el) => el.clientWidth), "same width as the original").toBe(restWidth);
}

test("thread list (platform scrollbar): hidden at rest, the same bar on hover and while scrolling", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 720 });
  await page.goto("/?fake=many-threads");
  await page.getByRole("button", { name: "Threads", exact: true }).first().click();
  await expect(page.locator('[data-testid="sidebar-row-card"]').first()).toBeVisible();
  const scroller = await markScroller(page, () => {
    const list = document.querySelector("[data-goat2-thread-list]");
    const scrolls = (el: Element) => el.scrollHeight > el.clientHeight && /auto|scroll/.test(getComputedStyle(el).overflowY);
    let found = list ? [list, ...list.querySelectorAll("*")].find(scrolls) ?? null : null;
    for (let p = list?.parentElement; !found && p; p = p.parentElement) if (scrolls(p)) found = p;
    return found;
  }, "thread-list");
  await checkBar(page, scroller, "sidebar");
});

test("thread timeline (GOAT 1 6px bar): hidden at rest, the same bar on hover and while scrolling", async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 460 });
  await page.goto("/?fake=1NEM-1");
  const scroller = await markScroller(page, () => document.querySelector(".messages-timeline-scroll"), "timeline");
  expect(await scroller.evaluate((el) => el.closest("[data-v1]") !== el && el.closest("[data-v1]") !== null)).toBe(true);
  await checkBar(page, scroller, "timeline");
});

test("no scroll area changes its gutter or gains a bar", async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 460 });
  const gutters = () => page.evaluate(() => [...document.querySelectorAll("*")].flatMap((el) => {
    const s = getComputedStyle(el);
    const y = /auto|scroll/.test(s.overflowY) && el.scrollHeight > el.clientHeight + 1;
    const x = /auto|scroll/.test(s.overflowX) && el.scrollWidth > el.clientWidth + 1;
    if (!x && !y) return [];
    const h = el as HTMLElement;
    return [`${h.className.toString().slice(0, 40)}|${h.offsetWidth - el.clientWidth}x${h.offsetHeight - el.clientHeight}`];
  }));
  for (const scene of ["many-threads", "1NEM-1", "12P-1"]) {
    await page.goto(`/?fake=${scene}`);
    await page.waitForTimeout(2000);
    await away(page);
    const now = await gutters();
    expect(now.length, `${scene} has scroll areas`).toBeGreaterThan(0);
    await deleteOverlayRules(page);
    await page.waitForTimeout(100);
    expect(now, `${scene}: gutters as before the slice`).toEqual(await gutters());
  }
});
