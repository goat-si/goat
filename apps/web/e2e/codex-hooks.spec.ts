import { expect, test } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const captureDir = process.env.GOAT2_CAPTURE_CODEX_HOOKS_DIR || "";

async function maybeCapture(page: import("@playwright/test").Page, filename: string) {
  if (!captureDir) return;
  fs.mkdirSync(captureDir, { recursive: true });
  await page.screenshot({ path: path.join(captureDir, filename), fullPage: false });
}

test("Codex hooks banner, review modal, Settings section, and atomic Trust all work in Light and Dark", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/?fake=codex-hooks");

  // Open a Codex thread and verify the Codex hooks approval banner appears.
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await expect(page.locator("[data-thread-frame]")).toBeVisible();
  await page.getByRole("button", { name: /Refactor billing webhooks/i }).click();

  const trustAllBanner = page.locator("[data-codex-hooks-banner-trust-all]");
  await expect(trustAllBanner).toBeVisible();
  await expect(trustAllBanner).toContainText("Trust all (3)");

  await maybeCapture(page, "codex-hooks-banner-light.png");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.waitForTimeout(150);
  await maybeCapture(page, "codex-hooks-banner-dark.png");
  await page.emulateMedia({ colorScheme: "light" });
  await page.waitForTimeout(150);

  // Open the lazy Review hooks modal and inspect details in Light and Dark.
  await page.locator("[data-codex-hooks-banner-review]").click();
  const modal = page.locator("[data-codex-hook-review-modal]");
  await expect(modal).toBeVisible();
  await expect(page.locator("[data-codex-hook-review-row]")).toHaveCount(3);
  await modal.getByRole("button", { name: "Details" }).first().click();

  await maybeCapture(page, "codex-hooks-modal-light.png");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.waitForTimeout(150);
  await maybeCapture(page, "codex-hooks-modal-dark.png");
  await page.emulateMedia({ colorScheme: "light" });
  await page.waitForTimeout(150);

  // Close the modal and navigate to Settings > Providers > Codex to verify the Settings section.
  await modal.getByRole("button", { name: "Not now" }).click();
  await expect(modal).toBeHidden();

  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await expect(page.locator("[data-settings-nav]")).toBeVisible();
  await page.locator("[data-settings-nav]").getByText("Providers", { exact: true }).click();

  const settingsSection = page.locator("[data-codex-hooks-settings]");
  await expect(settingsSection).toBeVisible();
  await settingsSection.scrollIntoViewIfNeeded();
  await expect(page.locator("[data-codex-hooks-group='projects']")).toBeVisible();
  await expect(page.locator("[data-codex-hooks-group='config']")).toBeVisible();
  await expect(page.locator("[data-codex-hooks-group='plugins']")).toBeVisible();

  await maybeCapture(page, "codex-hooks-settings-light.png");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.waitForTimeout(150);
  await maybeCapture(page, "codex-hooks-settings-dark.png");
  await page.emulateMedia({ colorScheme: "light" });
  await page.waitForTimeout(150);

  // Click Trust all (3) in Settings and confirm all pending hooks become Trusted cleanly.
  const settingsTrustAll = page.locator("button[data-provider-action='codex-hooks-trust-all']");
  await expect(settingsTrustAll).toBeVisible();
  await settingsTrustAll.click();
  await expect(settingsTrustAll).toBeHidden();

  // Return to the thread and confirm the composer banner is gone too (sibling scope synced).
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await expect(page.locator("[data-thread-frame]")).toBeVisible();
  await expect(page.locator("[data-codex-hooks-banner-trust-all]")).toHaveCount(0);
});

test("Decision Inbox lists the Codex hook trust notice and approves the hooks through codex_hooks update (Light and Dark)", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/?fake=codex-hooks");

  await page.locator("[data-rail-inbox]").getByRole("button").click();
  await page.getByRole("list", { name: "Waiting on you" }).getByRole("button", { name: /^Windows release checks: Codex hooks/ }).click();

  const panel = page.locator("[data-codex-hooks-inbox]");
  await expect(panel).toBeVisible();
  await expect(panel).toContainText("Codex hooks need approval");
  await expect(panel.locator("[data-codex-hooks-inbox-hook]")).toHaveCount(3);
  await expect(panel.locator("[data-codex-hooks-inbox-not-now]")).toBeVisible();
  await expect(panel.locator("[data-inbox-approval-action]")).toHaveCount(0);

  await page.waitForTimeout(400);
  await maybeCapture(page, "codex-hooks-inbox-light.png");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.waitForTimeout(150);
  await maybeCapture(page, "codex-hooks-inbox-dark.png");
  await page.emulateMedia({ colorScheme: "light" });
  await page.waitForTimeout(150);

  await panel.locator("[data-codex-hooks-inbox-approve-all]").click();
  await expect(panel.locator("[data-codex-hooks-inbox-clear]")).toBeVisible();
});

