import { expect, test, type Page } from "@playwright/test";
import { homedir } from "node:os";

const out = homedir() + "/.cache/goat2/scratch/p5u2/restore/";
const frames = (page: Page) => page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<{ type: string; threadId?: string }> } }).__goat2FakeHost.received);
test.use({ viewport: { width: 1440, height: 900 } });

for (const theme of ["light", "dark"] as const) {
  test(`restore and conflict in ${theme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.goto("/?fake=worktree-restore");
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await expect(page.getByText("This thread's worktree was cleaned up to save space.")).toBeVisible();
    await page.screenshot({ path: out + `cleaned-${theme}.png`, animations: "disabled" });
    await page.getByRole("button", { name: "Restore", exact: true }).click();
    await expect(page.getByText("This thread's worktree was cleaned up to save space.")).toHaveCount(0);
    expect(await frames(page)).toContainEqual(expect.objectContaining({ type: "restore_thread_workspace", threadId: "t-billing" }));
    await page.getByTestId("sidebar-settled-shelf-toggle").click();
    await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
    await expect(page.getByText("This thread's worktree was cleaned up to save space.")).toBeVisible();
    await page.getByRole("button", { name: "Restore", exact: true }).click();
    await expect(page.getByText(/Snapshot conflicts with the current worktree/)).toBeVisible();
    await page.screenshot({ path: out + `conflict-${theme}.png`, animations: "disabled" });
  });
  test(`local threads do not request status in ${theme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.goto("/?fake=1NEM-1");
    await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
    await expect(page.locator('[data-status-banner="workspace"]')).toHaveCount(0);
    expect((await frames(page)).filter(frame => frame.type === "get_thread_workspace_status")).toHaveLength(0);
  });
}
