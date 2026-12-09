import { expect, test, type Page } from "@playwright/test";

// #4778 follow-up: a machine switched Off here (status.enabled === false) still arrives as state "online" because Pen sees
// it. Settings > Machines and the new thread's Run on picker read it as switched off, and a new thread cannot start there.
// GOAT2_SWITCHED_OFF_SHOT=<path prefix> keeps the captures for the PR.
test.use({ deviceScaleFactor: 2 });
const SHOT = process.env.GOAT2_SWITCHED_OFF_SHOT;

async function showFleet(page: Page) {
  await page.setViewportSize({ width: 1280, height: 760 });
  await page.goto("/?fake=1");
  await page.waitForFunction(() => "__goat2FakeHost" in window);
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost;
    const since = "2026-12-09T00:00:00.000Z";
    const sample = { cpuPercent: 22, memoryUsedBytes: 9e9, memoryTotalBytes: 16e9, loadPerCore: 0.3,
      disk: { level: "ok", since, availableBytes: 300e9, totalBytes: 500e9 }, maxThreads: null, heavySlots: 0,
      pressure: { level: "ok", since, reasons: [], loadPerCore: 0.3, eventLoopDelayMs: null },
      admission: { running: 2, waiting: 0, waitingThreadIds: [], maxRuns: null } };
    host.showFleetSnapshot({ machines: [
      { status: { machine: { nodeId: "demo-local", name: "This device" }, state: "online" }, sample, work: { running: 1, attention: 0, agents: [] } },
      { status: { machine: { nodeId: "studio", name: "Studio" }, state: "online", enabled: true, link: { phase: "connected" }, path: "direct" }, sample, work: { running: 2, attention: 0, agents: [] } },
      // Switched Off while Pen still sees it, with the sample and work from before the switch.
      { status: { machine: { nodeId: "laptop", name: "Laptop" }, state: "online", enabled: false, link: { phase: "idle" } }, sample, work: { running: 3, attention: 1, agents: [] } },
    ] });
  });
}

test("Settings > Machines reads a machine switched Off as switched off", async ({ page }) => {
  await showFleet(page);
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "Machines", exact: true }).click();
  const list = page.getByRole("navigation", { name: "Machines" });
  const laptop = list.getByRole("button", { name: /Laptop/ });
  await expect(laptop).toBeVisible();
  await expect(list.getByRole("button", { name: /Studio/ })).toContainText("Online · 2 threads");
  if (SHOT) await page.locator('[data-settings-page="machines"]').screenshot({ path: `${SHOT}-settings-machines.png` });
  await expect(laptop).toContainText("Switched off");
  await expect(laptop).not.toContainText("Online");
  // Its detail draws none of the sample or work from before the switch.
  await laptop.click();
  const detail = page.locator('[data-settings-page="machines"]');
  await expect(detail.getByRole("status")).toContainText("Switched off");
  await expect(detail).not.toContainText("of 15 GB");
  await expect(detail).not.toContainText("per core");
  if (SHOT) await detail.screenshot({ path: `${SHOT}-settings-laptop-detail.png` });
});

test("the Run on picker lists a machine switched Off as switched off and unavailable", async ({ page }) => {
  await showFleet(page);
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  // The Threads view opens on a new thread draft.
  await page.locator("[data-new-thread-toolbar]").getByLabel("Run on").click();
  const laptop = page.locator('[data-machine-row="laptop"]');
  await expect(laptop).toBeVisible();
  await expect(page.locator('[data-machine-row="studio"]')).not.toHaveAttribute("data-disabled", "");
  if (SHOT) await page.screenshot({ path: `${SHOT}-new-thread-picker.png` });
  await expect(laptop).toContainText("Switched off");
  await expect(laptop).toHaveAttribute("data-disabled", "");
  await expect(page.locator("[data-machine-row]").last()).toHaveAttribute("data-machine-row", "laptop");
});

