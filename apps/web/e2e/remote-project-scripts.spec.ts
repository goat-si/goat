// #4631 follow-up: a thread on another machine (t-copy on Studio Mac, demoWorld.ts withRemoteProjectScripts) shows that
// machine's project scripts in its ≡ details, or one line saying why when Studio Mac is older. GOAT2_REMOTE_SCRIPTS_SHOT_DIR
// keeps the screenshots for the PR.
import { expect, test, type Page } from "@playwright/test";

const SHOT_DIR = process.env.GOAT2_REMOTE_SCRIPTS_SHOT_DIR;
const shot = (name: string, testInfo: { outputPath: (name: string) => string }) => SHOT_DIR ? `${SHOT_DIR}/${name}` : testInfo.outputPath(name);

async function openDetails(page: Page, scene: string) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(`/?fake=${scene}`);
  await expect(page.getByRole("heading", { name: "Update onboarding copy" })).toBeVisible();
  await page.waitForTimeout(500);
  // The ≡ details open as a card beside the chat on a wide window (ThreadDetailsCard) or as a dialog.
  const details = page.locator('[aria-label="Thread details"]').first();
  if (!(await details.isVisible())) await page.getByRole("button", { name: "Toggle thread details panel" }).click();
  await expect(details).toBeVisible();
  return details;
}

test("remote thread details show and run the owning machine's project scripts", async ({ page }, testInfo) => {
  const details = await openDetails(page, "remote-project-scripts");
  await expect(details.getByRole("button", { name: "Run Serve" })).toBeVisible();
  // This host's own web-dashboard project (same id) has Dev server; it never shows for Studio Mac's thread.
  await expect(details.getByRole("button", { name: "Run Dev server" })).toHaveCount(0);
  await page.waitForTimeout(300);
  await details.screenshot({ path: shot("remote-project-scripts-after.png", testInfo) });
});

test("remote thread details say why when the owning machine is older", async ({ page }, testInfo) => {
  const details = await openDetails(page, "remote-project-scripts-outdated");
  await expect(details.locator("[data-remote-project-scripts]"))
    .toHaveText("Studio Mac runs an older GOAT 2 that cannot show its projects on another machine; update it from Fleet");
  await expect(details.getByRole("button", { name: /^Run / })).toHaveCount(0);
  await page.waitForTimeout(300);
  await details.screenshot({ path: shot("remote-project-scripts-outdated.png", testInfo) });
});

