// End-to-end Playwright verification of in-thread Conversation Rewind & Turn Branching (< 1 / 2 >).
import { expect, test } from "@playwright/test";

test("rewinds a settled user turn into a new branch and switches between < 1 / 2 > in Dark and Light", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator("[data-goat2-timeline-root]")).toBeVisible({ timeout: 15_000 });

  const firstTrigger = page.locator("[data-rewind-branch-trigger]").first();
  await expect(firstTrigger).toBeAttached({ timeout: 10_000 });
  // Active-turn guard: Edit & rewind stays disabled while a run is active, then enables once stopped.
  await expect(firstTrigger).toBeDisabled();
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(firstTrigger).toBeEnabled({ timeout: 10_000 });

  const shotDir = process.env["CAPTURE_BRANCH_SHOTS"];
  if (shotDir) {
    await page.screenshot({ path: `${shotDir}/branch-before-dark.png` });
  }
  await firstTrigger.click({ force: true });

  const dialog = page.locator("[data-rewind-branch-dialog]");
  await expect(dialog).toBeVisible();
  await expect(dialog.locator("[data-rewind-side-effects-notice]")).toBeVisible();

  if (shotDir) {
    await page.screenshot({ path: `${shotDir}/branch-dialog-dark.png` });
  }

  const input = dialog.locator("[data-rewind-branch-input]");
  await input.fill("Try the clean append-only branch approach instead");
  await dialog.locator("[data-rewind-branch-send]").click();
  await expect(dialog).toBeHidden();

  const switcher = page.locator("[data-branch-switcher]").first();
  await expect(switcher).toBeVisible({ timeout: 10_000 });
  await expect(switcher.locator("[data-branch-counter]")).toHaveText("2 / 2");
  await expect(page.locator("[data-goat2-timeline-root]")).toContainText(
    "Try the clean append-only branch approach instead",
  );
  // Folded settled work from the replaced Branch 1 run must NOT leak into Branch 2.
  await expect(page.locator("[data-goat2-timeline-root]")).not.toContainText("Worked for 4m 12s");

  // Wait for the demo turn to settle before capturing the steady-state screenshot.
  await expect(switcher.locator("[data-branch-prev]")).toBeEnabled({ timeout: 10_000 });
  if (shotDir) {
    await page.screenshot({ path: `${shotDir}/branch-switcher-dark.png` });
  }

  // Switch back to branch 1 (< 1 / 2 >) and verify the edited branch text hides cleanly and Branch 1 returns.
  await switcher.locator("[data-branch-prev]").click();
  await expect(switcher.locator("[data-branch-counter]")).toHaveText("1 / 2");
  await expect(page.locator("[data-goat2-timeline-root]")).not.toContainText(
    "Try the clean append-only branch approach instead",
  );
  await expect(page.locator("[data-goat2-timeline-root]")).toContainText("Worked for 4m 12s");

  // Switch forward to branch 2 again.
  await switcher.locator("[data-branch-next]").click();
  await expect(switcher.locator("[data-branch-counter]")).toHaveText("2 / 2");
  await expect(page.locator("[data-goat2-timeline-root]")).toContainText(
    "Try the clean append-only branch approach instead",
  );

  // Verify Light theme rendering & capture Light screenshots when requested.
  await page.emulateMedia({ colorScheme: "light" });
  await expect(switcher).toBeVisible();
  if (shotDir) {
    await page.screenshot({ path: `${shotDir}/branch-switcher-light.png` });
    await page.locator("[data-rewind-branch-trigger]").first().click({ force: true });
    await expect(dialog).toBeVisible();
    await page.screenshot({ path: `${shotDir}/branch-dialog-light.png` });
    await page.keyboard.press("Escape");
  }
});
