// UX audit R12: in a narrow window the thread header has no room for its breadcrumb; the project and title shrank to
// nothing but the "/" between them stayed, a stray mark after the logo. With no room the breadcrumb hides as a whole.
import { expect, test } from "@playwright/test";

for (const scheme of ["light", "dark"] as const) {
  test(`${scheme}: at 390 px the thread header shows no lone breadcrumb separator`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto("/?fake=1NEM-1");
    await expect(page.locator("[data-thread-header-title]")).toBeAttached();
    // The separator is what a person saw: a "/" a few pixels wide after the logo.
    await expect(page.locator('nav[aria-label="Thread breadcrumb"] li[aria-hidden="true"]')).toBeHidden();
    await page.screenshot({ path: test.info().outputPath(`thread-header-390-${scheme}.png`), clip: { x: 0, y: 0, width: 390, height: 60 } });
  });
}

for (const width of [768, 1440]) test(`at ${width} px the thread header keeps its project and title`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await page.goto("/?fake=1NEM-1");
  const breadcrumb = page.getByRole("navigation", { name: "Thread breadcrumb" });
  await expect(breadcrumb).toBeVisible();
  await expect(breadcrumb).toContainText("api-server");
  await expect(breadcrumb.getByRole("heading", { level: 2 })).toBeVisible();
});

