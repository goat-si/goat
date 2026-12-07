import { expect, test } from "@playwright/test";

// A label chip's name is truncated (overflow hidden). With line-height equal to the font size, the descenders of
// "g", "p" or "y" were cut off; the text box must be tall enough for the whole glyph.
test("PR label chips show the whole label text, descenders included", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1");
  await page.getByRole("button", { name: "Pull requests", exact: true }).click();
  await expect(page.locator("[data-pr-label-chip]").first()).toBeVisible();
  const clipped = await page.locator("[data-pr-label-chip] > .truncate").evaluateAll((spans) =>
    spans
      .filter((span) => {
        const style = getComputedStyle(span);
        return parseFloat(style.lineHeight) < parseFloat(style.fontSize) * 1.2;
      })
      .map((span) => span.textContent),
  );
  expect(clipped).toEqual([]);
});
