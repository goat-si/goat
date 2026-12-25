// A join request that was put aside waits as a small button in the title bar. It can stay there for a long time, so it must
// cover nothing: no control and no text, on any page, with the right panel open and closed.
import { expect, test, type Page } from "@playwright/test";

const line = "[data-join-aside]";

/** Every visible control or piece of text that shares room with the button. */
function under(page: Page) {
  return page.evaluate((selector) => {
    const button = document.querySelector<HTMLElement>(selector)!;
    const own = button.getBoundingClientRect();
    const hits: string[] = [];
    const meets = (r: DOMRect) => r.width > 0 && r.height > 0 && r.left < own.right - 0.5 && r.right > own.left + 0.5 && r.top < own.bottom - 0.5 && r.bottom > own.top + 0.5;
    const seen = (e: Element) => e.checkVisibility({ opacityProperty: true, visibilityProperty: true });
    for (const element of document.querySelectorAll("button, a, input, textarea, select, [role=button], [role=tab], img, svg, canvas")) {
      if (button.contains(element) || element.contains(button) || !seen(element)) continue;
      if (meets(element.getBoundingClientRect())) hits.push(element.tagName + " " + (element.getAttribute("aria-label") ?? element.textContent ?? "").slice(0, 40));
    }
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const parent = node.parentElement;
      if (!parent || !node.textContent?.trim() || button.contains(node) || !seen(parent)) continue;
      const range = document.createRange();
      range.selectNodeContents(node);
      // What an ellipsis or a scroller cuts off is not on the screen.
      let [left, right, topEdge, bottom] = [-Infinity, Infinity, -Infinity, Infinity];
      for (let box: HTMLElement | null = parent; box; box = box.parentElement) {
        if (getComputedStyle(box).overflowX === "visible") continue;
        const clip = box.getBoundingClientRect();
        [left, right, topEdge, bottom] = [Math.max(left, clip.left), Math.min(right, clip.right), Math.max(topEdge, clip.top), Math.min(bottom, clip.bottom)];
      }
      const shown = [...range.getClientRects()].map((r) => DOMRect.fromRect({ x: Math.max(r.left, left), y: Math.max(r.top, topEdge), width: Math.min(r.right, right) - Math.max(r.left, left), height: Math.min(r.bottom, bottom) - Math.max(r.top, topEdge) }));
      if (shown.some(meets)) hits.push("text " + node.textContent.trim().slice(0, 40));
    }
    const top = document.elementFromPoint(own.x + own.width / 2, own.y + own.height / 2);
    // A panel that opens over the page has a backdrop over the whole title bar: that one is no fault of this place.
    const backdrop = [...document.querySelectorAll<HTMLElement>("[data-top-actions] button, [data-window-controls] button")].filter((b) => b !== button && seen(b))
      .every((b) => { const r = b.getBoundingClientRect(); return document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2) === top; });
    if (!button.contains(top) && !backdrop) hits.push("covered itself by " + top?.tagName);
    if (own.left < 0 || own.right > innerWidth || own.top < 0 || own.bottom > 40) hits.push("outside the title bar: " + JSON.stringify(own));
    return hits;
  }, line);
}

const PAGES = {
  bots: async () => {},
  threads: async (page: Page) => { await page.locator("[data-rail-threads], [data-rail-item=threads]").or(page.getByRole("button", { name: /^Threads/ })).first().click(); await expect(page.locator("[data-thread-frame]")).toBeVisible(); await page.getByText("Fix flaky auth redirect test").first().click(); },
  inbox: async (page: Page) => { await page.locator("[data-rail-inbox]").getByRole("button").click(); },
  settings: async (page: Page) => { await page.keyboard.press("Meta+,"); await expect(page.locator("[data-settings-page]").first()).toBeVisible(); },
} as const;

for (const width of [1440, 1024]) {
  for (const [name, open] of Object.entries(PAGES)) {
    test(name + " at " + width + ": a join request put aside covers nothing", async ({ page }) => {
      await page.setViewportSize({ width, height: 900 });
      await page.goto("/?fake=account-join-dock");
      await page.locator("[data-join-later]").first().click();
      await expect(page.locator(line)).toBeFocused();
      await expect(page.locator(line)).toHaveAccessibleName("1 join request waiting");
      await open(page);
      const shot = async (state: string) => {
        await page.mouse.move(width / 2, 890);
        await page.waitForTimeout(500);
        if (process.env.UX_SHOT_DIR) await page.screenshot({ path: process.env.UX_SHOT_DIR + "/17b-put-aside-" + name + "-" + width + "-" + state + ".png" });
        expect(await under(page), state).toEqual([]);
      };
      await shot("as-opened");
      const toggle = page.getByRole("button", { name: /right panel/i }).filter({ visible: true }).last();
      if (name === "bots" || name === "threads") {
        await toggle.click();
        await shot("panel-toggled");
        if (name === "threads") {
          await page.getByRole("button", { name: /maximize|full view|expand/i }).filter({ visible: true }).last().click();
          await shot("panel-full-view");
        } else if (width === 1024) await page.keyboard.press("Escape");
      }
      await page.locator(line).click();
      await expect(page.locator("[data-admission-action=allow]")).toBeVisible();
      await expect(page.locator(line)).toHaveCount(0);
    });
  }
}

for (const [name, open] of Object.entries(PAGES)) {
  test(name + ": it stays left of the window buttons of Windows and Linux", async ({ page }) => {
    await page.setViewportSize({ width: 1024, height: 900 });
    await page.goto("/?fake=account-join-dock");
    await page.locator("[data-join-later]").first().click();
    await open(page);
    await expect(page.locator(line)).toBeVisible();
    await page.evaluate(() => { for (const e of document.querySelectorAll<HTMLElement>("html, [data-shell-root]")) e.style.setProperty("--workspace-native-controls-inset", "150px"); });
    const box = (await page.locator(line).boundingBox())!;
    expect(box.x + box.width).toBeLessThanOrEqual(1024 - 150);
    expect(await under(page)).toEqual([]);
  });
}
