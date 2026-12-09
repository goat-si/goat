import { expect, test, type Page } from "@playwright/test";

function makeSample(diskLevel: "ok" | "elevated" | "critical" = "ok") {
  const now = "2026-12-10T00:00:00Z";
  return {
    cpuPercent: 18,
    memoryUsedBytes: 8 * 1024 ** 3,
    memoryTotalBytes: 32 * 1024 ** 3,
    loadPerCore: 0.3,
    disk: {
      level: diskLevel,
      since: now,
      availableBytes: diskLevel === "critical" ? 2 * 1024 ** 3 : 240 * 1024 ** 3,
      totalBytes: 512 * 1024 ** 3,
    },
    maxThreads: 8,
    heavySlots: 2,
    pressure: {
      level: "ok",
      since: now,
      reasons: [],
      loadPerCore: 0.3,
      eventLoopDelayMs: 1,
    },
    admission: {
      running: 0,
      waiting: 0,
      waitingThreadIds: [],
      maxRuns: 8,
    },
  };
}

async function openMachinesSettings(page: Page) {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "Machines", exact: true }).click();
  await expect(page.locator('[data-settings-page="machines"]')).toBeVisible();
}

test("Set as Hub shows laptop warning + switch confirmation and sends confirmed POST /api/fleet/home", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });

  const postedBodies: Array<Record<string, unknown>> = [];
  await page.route("http://127.0.0.1:41991/api/fleet/home", async (route) => {
    const body = route.request().postDataJSON() as Record<string, unknown>;
    postedBodies.push(body);
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        status: "ok",
        value: {
          homeNodeId: body.nodeId,
          previousHomeNodeId: "studio",
          takeover: false,
          leaderTransferRequested: true,
          handoverPending: false,
        },
      }),
    });
  });

  await page.goto("/?fake=1");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2FakeHost?: unknown }).__goat2FakeHost));
  const okSample = makeSample("ok");
  await page.evaluate((sample) => {
    (window as unknown as { goat2Host?: { wsUrl: string; token: string } }).goat2Host = {
      wsUrl: "ws://127.0.0.1:41991/ws",
      token: "o4-e2e-token",
    };
    const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost;
    host.showFleetSnapshot({
      machines: [
        {
          status: { machine: { nodeId: "studio", name: "Mac Studio" }, state: "online", enabled: true },
          sample,
          work: { running: 2, attention: 0, agents: [] },
        },
        {
          status: { machine: { nodeId: "mbp", name: "Jun's MacBook Pro" }, state: "online", enabled: true },
          sample,
          work: { running: 0, attention: 0, agents: [] },
        },
        {
          status: { machine: { nodeId: "mini", name: "Mac mini" }, state: "online", enabled: true },
          sample,
          work: { running: 0, attention: 0, agents: [] },
        },
      ],
      controlPlane: {
        state: "healthy",
        homeNodeId: "studio",
        leaderNodeId: "studio",
        voterCount: 3,
        voterNodeIds: ["studio", "mbp", "mini"],
      },
      home: {
        nodeId: "studio",
        voterCount: 3,
        voterNodeIds: ["studio", "mbp", "mini"],
        healthy: true,
      },
    });
  }, okSample);

  await openMachinesSettings(page);

  const machinesNav = page.getByRole("navigation", { name: "Machines" });
  const studioRow = machinesNav.getByRole("button", { name: /Mac Studio/ });
  await expect(studioRow.locator("[data-machine-hub-badge]")).toBeVisible();

  await machinesNav.getByRole("button", { name: /Jun's MacBook Pro/ }).click();
  await expect(page.locator('[data-machine-hub-role="mbp"]')).toBeVisible();

  await page.locator('[data-machine-set-hub="mbp"]').click();
  await expect(page.locator('[data-hub-confirm-panel="switch"]')).toBeVisible();
  await expect(page.locator("[data-hub-sleep-warning]")).toBeVisible();
  await expect(page.locator('[data-hub-confirm-panel="switch"]')).toContainText("2 active thread(s)");

  await page.locator("[data-hub-confirm-submit]").click();
  await expect.poll(() => postedBodies.length).toBe(1);
  expect(postedBodies[0]).toEqual({
    nodeId: "mbp",
    confirmSwitch: true,
  });
});

test("Offline Hub recovery banner offers 1-click takeover and explains disabled candidates", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });

  const postedBodies: Array<Record<string, unknown>> = [];
  await page.route("http://127.0.0.1:41992/api/fleet/home", async (route) => {
    const body = route.request().postDataJSON() as Record<string, unknown>;
    postedBodies.push(body);
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        status: "ok",
        value: {
          homeNodeId: body.nodeId,
          previousHomeNodeId: "studio",
          takeover: true,
          leaderTransferRequested: false,
          handoverPending: false,
        },
      }),
    });
  });

  await page.goto("/?fake=1");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2FakeHost?: unknown }).__goat2FakeHost));
  const okSample = makeSample("ok");
  const critSample = makeSample("critical");
  await page.evaluate(({ ok, crit }) => {
    (window as unknown as { goat2Host?: { wsUrl: string; token: string } }).goat2Host = {
      wsUrl: "ws://127.0.0.1:41992/ws",
      token: "o4-e2e-token",
    };
    const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost;
    host.showFleetSnapshot({
      machines: [
        {
          status: { machine: { nodeId: "studio", name: "Mac Studio" }, state: "offline", enabled: true },
        },
        {
          status: { machine: { nodeId: "mini", name: "Mac mini" }, state: "online", enabled: true },
          sample: ok,
          work: { running: 0, attention: 0, agents: [] },
        },
        {
          status: { machine: { nodeId: "linux", name: "Linux Box" }, state: "online", enabled: true },
          sample: crit,
          work: { running: 0, attention: 0, agents: [] },
        },
      ],
      controlPlane: {
        state: "healthy",
        homeNodeId: "studio",
        leaderNodeId: "mini",
        voterCount: 3,
        voterNodeIds: ["studio", "mini", "linux"],
      },
      home: {
        nodeId: "studio",
        voterCount: 3,
        voterNodeIds: ["studio", "mini", "linux"],
        healthy: false,
      },
    });
  }, { ok: okSample, crit: critSample });

  await openMachinesSettings(page);
  await expect(page.locator('[data-hub-recovery-banner="hub_offline"]')).toBeVisible();
  await expect(page.locator("[data-machine-step-down]")).toBeDisabled();
  await page.locator("[data-hub-takeover-cta]").click();
  await expect(page.locator('[data-hub-confirm-panel="takeover"]')).toBeVisible();
  await page.locator("[data-hub-confirm-submit]").click();
  await expect.poll(() => postedBodies.length).toBe(1);
  expect(postedBodies[0]).toEqual({
    nodeId: "mini",
    confirmTakeover: true,
  });
});
