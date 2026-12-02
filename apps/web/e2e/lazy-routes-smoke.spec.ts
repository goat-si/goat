import { expect, test } from "@playwright/test";

test("lazy settings and browser routes load without chunk errors", async ({ page }) => {
  const chunkErrors: string[] = [];
  const record = (message: string) => {
    if (/Failed to fetch dynamically imported module|Importing a module script failed|Loading chunk .* failed|ChunkLoadError/i.test(message)) {
      chunkErrors.push(message);
    }
  };
  page.on("pageerror", (error) => record(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") record(message.text());
  });

  await page.goto("/?fake=2R-1");
  await expect(page.locator("[data-frame], [data-new-bot]").first()).toBeVisible();

  await page.goto("/?fake=1PBB-2");
  const settingsNav = page.locator("[data-settings-nav]");
  await expect(settingsNav).toBeVisible();
  await settingsNav.getByRole("button", { name: "About" }).click();
  await expect(page.locator('[data-settings-page="about"]')).toBeVisible();

  await page.goto("/?fake=1NEM-1");
  await expect(page.locator("[data-thread-frame]")).toBeVisible();
  await expect(page.locator("[data-goat2-composer]")).toBeVisible();
  await page.locator("[data-window-controls]").getByRole("button", { name: "Toggle right panel" }).click();
  await page.getByRole("button", { name: /^Browser/ }).first().click();
  await expect(page.locator("[data-right-panel-tabbar]").getByRole("tab").first()).toBeVisible();
  await expect(page.getByPlaceholder("Search or enter URL")).toBeVisible();

  expect(chunkErrors).toEqual([]);
});
