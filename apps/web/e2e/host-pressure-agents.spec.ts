// The machine warning's heaviest agents (HostPressureAgents.tsx): Force stop and Move through the demo host.
// GOAT2_SHOTS_DIR keeps the light and dark evidence shots.
import { expect, test, type Page } from "@playwright/test";
import type { FleetSnapshot } from "@goat2/contracts-rs";

const SHOTS = process.env.GOAT2_SHOTS_DIR ?? "e2e/.results/shots";

async function openDemo(page: Page): Promise<void> {
  await page.goto("/?fake=1NEM-1");
  // The first load compiles the app.
  await expect(page.locator("[data-thread-sidebar-header]")).toBeVisible({ timeout: 45_000 });
}

/** Puts this machine under memory pressure with three heavy agents. */
async function strain(page: Page, plan: "offload" | "stay_local"): Promise<{ first: string; second: string }> {
  return page.evaluate((plan) => {
    const host = (window as unknown as { __goat2FakeHost: {
      world: { threads: Record<string, { card: { id: string; title: string; kind: string; archivedAt?: string | null; activeRunId?: string | null } }> };
      fleetSnapshot(): FleetSnapshot; showFleetSnapshot(snapshot: unknown): void;
    } }).__goat2FakeHost;
    const [first, second, third] = Object.values(host.world.threads).map((thread) => thread.card)
      .filter((card) => card.kind === "user" && !card.archivedAt)
      .sort((a, b) => Number(Boolean(b.activeRunId)) - Number(Boolean(a.activeRunId)));
    const load = (card: { id: string; title: string }, providerId: string, cpuPercent: number, gb: number, movable: boolean) =>
      ({ threadId: card.id, title: card.title, providerId, cpuPercent, memoryRssBytes: gb * 2 ** 30, movable });
    const snapshot = host.fleetSnapshot();
    const [local] = snapshot.machines;
    host.showFleetSnapshot({ ...snapshot, machines: [{
      ...local, sample: { ...local!.sample, memoryUsedBytes: 15.2 * 2 ** 30, loadPerCore: 2.4,
        pressure: { ...local!.sample!.pressure, level: "critical", loadPerCore: 2.4,
          reasons: [{ signal: "memory", level: "critical", message: "High memory pressure" }] },
        topAgents: [load(first!, "codex", 312.4, 4.2, true), load(second!, "claudeAgent", 96.1, 2.6, true), load(third!, "codex", 41, 0.8, false)],
        offloadPlan: plan === "offload"
          ? { decision: "offload", targetNodeId: "mini", targetName: "Mac mini", healthMargin: 0.6, targetRelayed: false, reason: "recommended", eligiblePeerCount: 1 }
          : { decision: "stay_local", reason: "no_candidates", eligiblePeerCount: 0 } },
    }] });
    return { first: first!.id, second: second!.id };
  }, plan);
}

for (const theme of ["light", "dark"] as const) {
  test(`the machine warning lists the heaviest agents in ${theme} mode`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await openDemo(page);
    await strain(page, "offload");
    await page.locator("[data-host-pressure]").click();
    const shot = (name: string) => page.screenshot({ path: `${SHOTS}/${name}-${theme}.png`, animations: "disabled" });
    const list = page.locator("[data-host-pressure-agents]");
    await expect(list.locator("[data-host-pressure-agent]")).toHaveCount(3);
    await expect(list.getByRole("button", { name: "Move to Mac mini" })).toHaveCount(2);
    await expect(list).toContainText("312% CPU");
    // Nothing is cut: the list does not scroll sideways and stays inside the window.
    expect(await list.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    const box = (await list.boundingBox())!;
    expect(box.y).toBeGreaterThanOrEqual(0);
    expect(box.y + box.height).toBeLessThanOrEqual(800);
    await shot("after");
    await strain(page, "stay_local");
    await expect(page.locator("[data-host-pressure-stay]")).toBeVisible();
    await expect(page.locator("[data-host-pressure-move]")).toHaveCount(0);
    await shot("after-no-target");
  });
}

test("an agent moves and another is stopped from the warning", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await openDemo(page);
  const { first, second } = await strain(page, "offload");
  await page.locator("[data-host-pressure]").click();
  const row = (id: string) => page.locator(`[data-host-pressure-agent="${id}"]`);
  await row(first).locator("[data-host-pressure-move]").click();
  await expect(row(first).locator("[data-host-pressure-move]")).toBeDisabled();
  await expect(page.getByText(/continues on Mac mini/)).toBeVisible();
  const card = (id: string) => page.evaluate((id) => {
    const host = (window as unknown as { __goat2FakeHost: { world: { threads: Record<string, { card: { archivedAt?: string; activeRunId?: string } }> } } }).__goat2FakeHost;
    const { archivedAt, activeRunId } = host.world.threads[id]!.card;
    return { archived: archivedAt !== undefined, running: activeRunId !== undefined && activeRunId !== null };
  }, id);
  expect(await card(first)).toEqual({ archived: true, running: false });
  await row(second).locator("[data-host-pressure-stop]").click();
  await expect(row(second).locator("[data-host-pressure-stop]")).toBeEnabled();
  expect((await card(second)).running).toBe(false);
});

for (const theme of ["light", "dark"] as const) {
  test(`an unconfirmed move keeps asking after the warning closes in ${theme} mode`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await openDemo(page);
    const { first } = await strain(page, "offload");
    await page.evaluate(() => {
      const host = (window as unknown as { __goat2FakeHost: { run(frame: { type: string; threadId?: string; abandon?: boolean }): unknown } }).__goat2FakeHost;
      const run = host.run.bind(host);
      host.run = (frame) => frame.type !== "offload_thread" ? run(frame) : { type: "command_result", ok: true, value: { threadOffload: {
        threadId: frame.threadId, targetNodeId: "mini",
        ...(frame.abandon ? { phase: "abandoned" } : { phase: "starting", message: "This thread was moved to Mac mini, but Mac mini did not confirm that it continues there." }),
      } } };
    });
    await page.locator("[data-host-pressure]").click();
    await page.locator(`[data-host-pressure-agent="${first}"] [data-host-pressure-move]`).click();
    const question = page.getByRole("region", { name: "Notifications" });
    await expect(question).toContainText("may be running on Mac mini");
    await page.screenshot({ path: `${SHOTS}/after-unconfirmed-${theme}.png`, animations: "disabled" });
    // The pressure ends and takes the warning away. The question stays.
    await page.keyboard.press("Escape");
    await expect(page.locator("[data-host-pressure-agents]")).toHaveCount(0);
    await question.getByRole("button", { name: "Keep it here" }).click();
    await expect(question).not.toContainText("may be running on Mac mini");
  });
}

test("a list that did not load leaves the warning readable and loads on Try again", async ({ page }) => {
  const chunk = /\/HostPressureAgents\.tsx/;
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.route(chunk, (route) => route.abort());
  await openDemo(page);
  await strain(page, "offload");
  await page.locator("[data-host-pressure]").click();
  await expect(page.getByText("Memory is slowing agents down")).toBeVisible();
  const failed = page.locator("[data-deferred-load-failed]");
  await expect(failed).toBeVisible();
  await page.unroute(chunk);
  await failed.getByRole("button").click();
  await expect(page.locator("[data-host-pressure-agent]")).toHaveCount(3);
  await expect(failed).toHaveCount(0);
  // The warning grew while it was open: it moves up and stays inside the window.
  await expect.poll(async () => {
    const box = (await page.locator('[data-slot="popover-popup"]').boundingBox())!;
    return box.y >= 0 && box.y + box.height <= 800;
  }).toBe(true);
});
