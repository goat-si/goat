import { expect, test, type Page } from "@playwright/test";

const received = (page: Page) => page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<{ type: string; response?: string }> } }).__goat2FakeHost.received.filter((f) => f.type === "respond_worktree_cleanup_preview" && f.response === "seen"));
test.use({ viewport: { width: 1440, height: 900 } });

async function openPreview(page: Page) {
  await page.locator("[data-rail-inbox]").getByRole("button").click();
  await page.locator("[data-inbox-sidebar]").getByText("GOAT will clean up 3 worktrees").click();
  await expect(page.locator("[data-inbox-main]").getByText("GOAT will clean up 3 worktrees")).toBeVisible();
  expect(await received(page)).toHaveLength(0);
}

for (const theme of ["light", "dark"] as const) {
  test(`cleanup notice and Review in ${theme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.goto("/?fake=worktree-cleanup");
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await expect(page.getByText("GOAT will clean up 3 worktrees")).toHaveCount(0);
    await openPreview(page);
    await page.screenshot({ path: test.info().outputPath(`notice-${theme}.png`), animations: "disabled" });
    await page.locator("[data-inbox-main]").getByRole("button", { name: "Review", exact: true }).click();
    await expect(page.locator('[data-settings-page="storage"]')).toBeVisible();
    await expect(page.getByRole("button", { name: "Clean up now", exact: true })).toBeVisible();
    await expect.poll(() => received(page)).toHaveLength(1);
  });
}

test("reloading a preview does not acknowledge it", async ({ page }) => {
  await page.goto("/?fake=worktree-cleanup");
  await openPreview(page);
  await page.reload();
  await openPreview(page);
});

test("other scenes have no cleanup notice", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator("[data-frame]").first()).toBeVisible();
  await expect(page.getByText("GOAT will clean up 3 worktrees")).toHaveCount(0);
  expect(await received(page)).toHaveLength(0);
});

for (const scene of ["2R-1", "FF-1", "U8-1", "12P-1", "25D-0", "2PU-1", "1KL4-1"]) {
  test(`baseline scene ${scene} has no cleanup preview`, async ({ page }) => {
    await page.goto(`/?fake=${scene}`);
    await expect(page.locator("[data-frame], [data-new-bot]").first()).toBeVisible();
    await expect(page.getByText("GOAT will clean up 3 worktrees")).toHaveCount(0);
    expect(await received(page)).toHaveLength(0);
  });
}
