import { expect, test, type Page } from "@playwright/test";

// P15-9: Settings > Machines says for each machine whether it stays on, as the machine classified its own last 72
// hours: an always-on server, a laptop that sleeps, a machine still being observed, and nothing for a host from before.
// GOAT2_AVAILABILITY_SHOT=<path prefix> keeps Light and Dark captures for the PR.
test.use({ deviceScaleFactor: 2 });
const SHOT = process.env.GOAT2_AVAILABILITY_SHOT;

async function showFleet(page: Page) {
  await page.setViewportSize({ width: 1280, height: 760 });
  await page.goto("/?fake=1");
  await page.waitForFunction(() => "__goat2FakeHost" in window);
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost;
    const since = "2026-12-13T00:00:00.000Z";
    const sample = (availability?: string) => ({ cpuPercent: 22, memoryUsedBytes: 9e9, memoryTotalBytes: 16e9, loadPerCore: 0.3,
      disk: { level: "ok", since, availableBytes: 300e9, totalBytes: 500e9 }, maxThreads: null, heavySlots: 0,
      pressure: { level: "ok", since, reasons: [], loadPerCore: 0.3, eventLoopDelayMs: null },
      admission: { running: 1, waiting: 0, waitingThreadIds: [], maxRuns: null }, ...(availability ? { availability } : {}) });
    const work = { running: 1, attention: 0, agents: [] };
    host.showFleetSnapshot({ machines: [
      { status: { machine: { nodeId: "demo-local", name: "This device" }, state: "online" }, sample: sample("sleeps"), work },
      { status: { machine: { nodeId: "studio", name: "Studio" }, state: "online", link: { phase: "connected" }, path: "direct", directRoute: "lan" }, sample: sample("always_on"), work },
      { status: { machine: { nodeId: "new-box", name: "New box" }, state: "online", link: { phase: "connected" }, path: "relay" }, sample: sample("learning"), work },
      { status: { machine: { nodeId: "old-host", name: "Older host" }, state: "online", link: { phase: "connected" }, path: "relay" }, sample: sample(), work },
    ] });
  });
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "Machines", exact: true }).click();
}

for (const scheme of ["light", "dark"] as const) {
  test(`Settings > Machines names an always-on server, a sleeping laptop and a machine being observed (${scheme})`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await showFleet(page);
    const list = page.getByRole("navigation", { name: "Machines" });
    const detail = page.locator('[data-settings-page="machines"]');
    const badge = detail.locator("[data-machine-availability]");

    await expect(badge).toHaveText("Sleeps");
    await expect(badge).toHaveAttribute("aria-description", "Off or asleep for 20 minutes or more in the last 3 days");
    if (SHOT) await detail.screenshot({ path: `${SHOT}-${scheme}-this-device-sleeps.png` });

    await list.getByRole("button", { name: /Studio/ }).click();
    await expect(badge).toHaveText("Always on");
    await expect(detail.locator("[data-machine-route-badge]")).toHaveText("LAN direct");
    if (SHOT) await detail.screenshot({ path: `${SHOT}-${scheme}-studio-always-on.png` });

    await list.getByRole("button", { name: /New box/ }).click();
    await expect(badge).toHaveText("Learning");

    await list.getByRole("button", { name: /Older host/ }).click();
    await expect(detail.getByRole("heading", { name: "Older host" })).toBeVisible();
    await expect(badge).toHaveCount(0);
  });
}
