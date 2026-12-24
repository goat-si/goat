// The controls under the New chat composer in every language, on the real page: one row, no control under another, and
// a cut label shows its whole text on hover. At 1024px French, Spanish and Russian used to push the folders control
// under the terminal button (2026-12-25).
import { expect, test } from "@playwright/test";

for (const language of ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]) {
  test("the controls under the composer keep one row without overlap in " + language, async ({ page }) => {
    await page.addInitScript((value) => localStorage.setItem("goat2:v1-client-settings", JSON.stringify({ language: value })), language);
    await page.setViewportSize({ width: 1024, height: 768 });
    await page.goto("/?fake=machine-picker");
    await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
    // The demo host exists before the first render, and the shortcut's listener comes with the workspace.
    await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible({ timeout: 20_000 });
    await page.keyboard.press("ControlOrMeta+n");
    const toolbar = page.locator("[data-new-thread-toolbar]");
    const controls = toolbar.locator("button:visible");
    await expect(controls).toHaveCount(6, { timeout: 20_000 });

    for (const width of [1024, 1440]) {
      await page.setViewportSize({ width, height: width === 1024 ? 768 : 900 });
      const layout = () => toolbar.evaluate((element) => {
        const strip = element.querySelector("[data-slot=composer-context-strip]")!.getBoundingClientRect();
        const boxes = [...element.querySelectorAll("button")].filter((button) => button.getClientRects().length > 0)
          .map((button) => ({ text: button.textContent, box: button.getBoundingClientRect() }))
          .sort((a, b) => a.box.left - b.box.left);
        const middle = (box: DOMRect) => box.top + box.height / 2;
        return {
          otherRow: boxes.filter(({ box }) => Math.abs(middle(box) - middle(boxes[0]!.box)) >= 4).map(({ text }) => text),
          overlapping: boxes.filter(({ box }, index) => index > 0 && box.left < boxes[index - 1]!.box.right - 0.5).map(({ text }) => text),
          outside: boxes.filter(({ box }) => box.left < strip.left - 0.5 || box.right > strip.right + 0.5).map(({ text }) => text),
        };
      });
      await expect.poll(layout).toEqual({ otherRow: [], overlapping: [], outside: [] });
    }

    await page.setViewportSize({ width: 1024, height: 768 });
    // The two labels the branch toolbar draws: the workspace mode and the ref. Hover answers cut or not.
    for (const label of await toolbar.locator('button:not([data-composer-shortcut="composer.host"]) [data-composer-label]:visible').all()) {
      const text = (await label.textContent())!.trim();
      await page.mouse.move(5, 5);
      await expect(page.locator("[data-slot=tooltip-popup]:visible")).toHaveCount(0);
      await label.hover();
      await expect(page.locator("[data-slot=tooltip-popup]:visible").filter({ hasText: text })).toHaveCount(1);
    }
  });
}
