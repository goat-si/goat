import { expect, test, type Page } from "@playwright/test";
import { homedir } from "node:os";

const out = homedir() + "/.cache/goat2/scratch/p5u2/cleanup/";
const received = (page: Page) => page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<{ type: string; response?: string }> } }).__goat2FakeHost.received.filter((f) => f.type === "respond_worktree_cleanup_preview" && f.response === "seen"));
test.use({ viewport: { width: 1440, height: 900 } });

for (const theme of ["light", "dark"] as const) {
  test(`cleanup notice and Review in ${theme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.goto("/?fake=worktree-cleanup");
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await expect(page.getByText("GOAT will clean up 3 worktrees")).toBeVisible();
    await expect.poll(() => received(page)).toHaveLength(1);
    await page.screenshot({ path: out + `notice-${theme}.png`, animations: "disabled" });
    await page.getByRole("button", { name: "Review", exact: true }).click();
    // v1 WorktreeCleanupNotice.tsx:59-64 navigates to /settings/storage#storage-cleanup; GOAT 2 keeps navigation in app
    // state (ui-state/v1Navigation.ts), so Review opens Settings > Storage (Neon's page; planned until it lands).
    await expect(page.locator('[data-settings-page="storage"]')).toBeVisible();
    await expect.poll(() => page.evaluate(() => (window.history.state as { goat2Place?: { mode: string; settingsPath: string | null } } | null)?.goat2Place))
      .toMatchObject({ mode: "settings", settingsPath: "/settings/storage" });
    expect(await received(page)).toHaveLength(1);
  });
}

test("a new mount after reload can announce a newly seeded preview", async ({ page }) => {
  await page.goto("/?fake=worktree-cleanup");
  await expect.poll(() => received(page)).toHaveLength(1);
  // v1 WorktreeCleanupNotice.tsx:12-13 stores seen IDs in a component ref, reset by reload.
  await page.reload();
  await expect(page.getByText("GOAT will clean up 3 worktrees")).toBeVisible();
  await expect.poll(() => received(page)).toHaveLength(1);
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
