import { expect, test, type Page } from "@playwright/test";

// The new thread's Run on picker in the dev web build against the fake multi-machine host (?fake=machine-picker,
// host/demoFleetMachines.ts). GOAT 1: BranchToolbarEnvironmentSelector.tsx @ 916b5ccc1b2; Ctrl/Cmd+Shift+H is its
// composer.host shortcut. GOAT2_SHOTS_DIR keeps the screenshots for the lane report.
const SHOTS = process.env.GOAT2_SHOTS_DIR ?? "e2e/.results/shots";

async function openNewThread(page: Page) {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=machine-picker");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toHaveText("This machine");
}

test("Run on lists every machine with its status, opens from the keyboard and switches the draft to the picked machine", async ({ page }) => {
  await openNewThread(page);
  // Pick a model once on This machine; switching to Mac Studio and cc-01 must keep it instead of dropping to Choose a model.
  await page.getByRole("button", { name: /^New thread model:/ }).click();
  await page.locator("[data-model-row]").first().click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: /^New thread model:/ })).not.toContainText("Choose a model");
  await page.locator("[data-new-thread-toolbar]").screenshot({ path: SHOTS + "/after-toolbar.png" });

  await page.getByLabel("Message", { exact: true }).click();
  await page.keyboard.press("ControlOrMeta+Shift+KeyH");
  const search = page.getByRole("combobox", { name: "Search machines or projects…" });
  await expect(search).toBeFocused();
  await expect(page.locator('[data-machine-row="cc-07"]')).toContainText("Overloaded · 4 running · 2 waiting to start");
  await expect(page.locator('[data-machine-row="lidge"]')).toContainText("Offline");
  await expect(page.locator('[data-machine-row="lidge"]')).toHaveAttribute("data-disabled", "");
  // Each machine that can take a thread lists its projects.
  await expect(page.locator('[data-machine-row="studio-node"] [data-machine-projects]')).toHaveText("goat, remote-api");
  await expect(page.locator('[data-machine-row="cc-07"] [data-machine-projects]')).toHaveText("No projects");
  await page.screenshot({ path: SHOTS + "/after-open.png" });

  // Searching a project finds the machines that have it.
  await search.fill("remote-api");
  await expect(page.locator("[data-machine-row]")).toHaveCount(1);
  await page.screenshot({ path: SHOTS + "/after-search.png" });
  await page.locator('[data-machine-row="studio-node"]').click();
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toHaveText("Mac Studio");
  // The draft keeps GOAT 1's styled DraftHeroHeadline in goat, preserves the picked model, and offers that machine's projects.
  await expect(page.locator("[data-draft-project-trigger]")).toHaveText("goat");
  await expect(page.getByRole("button", { name: /^New thread model:/ })).not.toContainText("Choose a model");
  await page.locator("[data-draft-project-trigger]").click();
  await expect(page.getByRole("option", { name: "goat" })).toBeVisible();
  await expect(page.getByRole("option", { name: "remote-api" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.screenshot({ path: SHOTS + "/after-picked.png" });

  // Recent picks sit at the top next time.
  await page.locator("[data-new-thread-toolbar]").getByLabel("Run on").click();
  await page.locator('[data-machine-row="cc-01"]').click();
  await page.locator("[data-new-thread-toolbar]").getByLabel("Run on").click();
  await expect(page.getByRole("group").first()).toContainText("Recent");
  await expect(page.getByRole("group").first().locator("[data-machine-row]")).toHaveCount(2);
  await page.screenshot({ path: SHOTS + "/after-recent.png" });

  await page.getByLabel("Message", { exact: true }).fill("hello from the picker");
  await page.keyboard.press("Escape");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => page.evaluate(() => (window as unknown as { __goat2Fake: { received: Array<{ type?: string; machine?: unknown }> } }).__goat2Fake.received.filter((f) => f.type === "start_thread").map((f) => f.machine))).toEqual([{ nodeId: "cc-01", name: "cc-01" }]);
});
