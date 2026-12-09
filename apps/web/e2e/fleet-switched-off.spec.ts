import { expect, test, type Page } from "@playwright/test";

// #4778: a machine switched Off (status.enabled === false) still arrives as state "online" because Pen sees it.
async function openFleet(page: Page) {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "Fleet", exact: true }).click();
  await expect(page.locator('[data-settings-page="fleet"]')).toBeVisible();
}

test("a machine switched Off reads as switched off next to an On machine", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 760 });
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
      { status: { machine: { nodeId: "laptop", name: "Laptop" }, state: "online", enabled: false, link: { phase: "idle" } } },
    ] });
  });
  await openFleet(page);
  const off = page.locator('[data-fleet-machine-row="laptop"]');
  const on = page.locator('[data-fleet-machine-row="studio"]');
  await expect(off.getByRole("switch", { name: "Enable Laptop" })).toHaveAttribute("aria-checked", "false");
  await expect(on.getByRole("switch", { name: "Enable Studio" })).toHaveAttribute("aria-checked", "true");
  const shot = process.env.GOAT2_FLEET_4778_SHOT;
  if (shot) {
    await page.locator('[data-settings-page="fleet"]').screenshot({ path: `${shot}-overview.png` });
    const table = page.locator("[data-fleet-machines-table]");
    await table.scrollIntoViewIfNeeded();
    await table.screenshot({ path: `${shot}-table.png` });
  }
  await expect(off).toContainText("Switched off");
  await expect(off).not.toContainText("Syncing");
  await expect(on).toContainText("Connected");
  await expect(off).not.toContainText("Connected");
  await expect(page.locator('[data-settings-page="fleet"]')).toContainText("2 online · 1 off · 3 running");
});
