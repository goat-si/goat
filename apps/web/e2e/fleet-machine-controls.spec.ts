import { expect, test, type Page } from "@playwright/test";

// Fleet moved from the default left rail into Settings › System › Fleet (7febafe9bef).
async function openFleet(page: Page) {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "Fleet", exact: true }).click();
  await expect(page.locator('[data-settings-page="fleet"]')).toBeVisible();
}

test("an identity alert blocks the claimant, not the holder's controls", async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.goto("/?fake=1");
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost;
    const status = (id: string, name: string) => ({ machine: { nodeId: id, name }, state: "offline", enabled: true, link: { phase: "reconnecting", reason: "timeout" } });
    host.showFleetSnapshot({
      machines: [{ status: { machine: { nodeId: "demo-local", name: "This device" }, state: "online" } }, { status: status("holder", "Holder") }, { status: status("claimant", "Claimant") }],
      alerts: [{ kind: "identity", tone: "destructive", key: "claimant:identity", label: "Claimant", detail: "Refused", machine: { nodeId: "claimant", name: "Claimant" }, holder: { nodeId: "holder", name: "Holder" } }],
    });
  });
  await openFleet(page);
  const holder = page.locator('[data-fleet-machine-row="holder"]');
  const claimant = page.locator('[data-fleet-machine-row="claimant"]');
  await expect(holder.getByRole("switch", { name: "Enable Holder" })).toBeVisible();
  await expect(claimant.getByRole("switch", { name: "Enable Claimant" })).toHaveCount(0);
  await holder.getByRole("button", { name: "Settings…" }).click();
  await expect(page.locator('[data-settings-page="machines"]').getByRole("switch", { name: "Enable Holder" })).toBeVisible();
});

test("virtual Fleet rows stay aligned and last peer controls remain reachable", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.goto("/?fake=1");
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost;
    host.showFleetSnapshot({ machines: Array.from({ length: 30 }, (_, i) => ({
      status: { machine: { nodeId: `peer-${i}`, name: `Peer ${String(i).padStart(2, "0")}` }, state: "offline", enabled: true, link: { phase: "reconnecting", reason: "timeout", retryAt: 1800000000000 } },
    })) });
  });
  await openFleet(page);
  const table = page.locator('[data-fleet-machines-table]');
  const viewport = table.locator('[data-fleet-virtual-viewport]');
  await viewport.evaluate((el) => { el.scrollTop = el.scrollHeight; });
  const row = page.locator('[data-fleet-machine-row="peer-29"]');
  await expect(row).toBeVisible();
  await table.evaluate((el) => { el.parentElement!.scrollLeft = el.parentElement!.scrollWidth; });
  const header = table.getByRole("columnheader", { name: "Actions" });
  const machineHeader = table.getByRole("columnheader").first();
  const narrowWidth = (await machineHeader.boundingBox())!.width;
  const action = row.getByRole("cell").last();
  const headerBox = await header.boundingBox();
  const actionBox = await action.boundingBox();
  expect(Math.abs(headerBox!.x - actionBox!.x)).toBeLessThanOrEqual(2);
  const detail = row.locator('[data-fleet-host-relay] button');
  await row.focus();
  await page.keyboard.press("Tab");
  await expect(detail).toBeFocused();
  const tooltip = page.locator('[data-slot="tooltip-popup"][data-open]:visible');
  await expect(tooltip).toContainText("Timed out");
  await expect(tooltip).toContainText("Retry at");
  await detail.blur();
  await detail.hover();
  await expect(tooltip).toContainText("Timed out");
  await row.getByRole("button", { name: "Retry now" }).click();
  await expect.poll(() => page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<{ type: string; machine?: { nodeId: string } }> } }).__goat2FakeHost.received.some((f) => f.type === "retry_machine" && f.machine?.nodeId === "peer-29"))).toBe(true);
  await page.setViewportSize({ width: 1920, height: 768 });
  await expect.poll(async () => (await machineHeader.boundingBox())!.width).toBeGreaterThan(narrowWidth + 10);
  const wideHeader = await header.boundingBox();
  const wideAction = await action.boundingBox();
  expect(Math.abs(wideHeader!.x - wideAction!.x)).toBeLessThanOrEqual(2);
});

test("Fleet and Machines use authoritative remote controls", async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.goto("/?fake=1");
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost;
    host.showFleetSnapshot({ machines: [
      { status: { machine: { nodeId: "demo-local", name: "This device" }, state: "online" } },
      { status: { machine: { nodeId: "remote", name: "Remote" }, state: "offline", enabled: true, link: { phase: "reconnecting", reason: "timeout", retryAt: 1800000000000 } } },
    ] });
  });
  await openFleet(page);
  const row = page.locator('[data-fleet-machine-row="remote"]');
  await expect(row.getByRole("switch", { name: "Enable Remote" })).toHaveAttribute("aria-checked", "true");
  await row.getByRole("switch", { name: "Enable Remote" }).click();
  await expect(row.getByRole("switch", { name: "Enable Remote" })).toHaveAttribute("aria-checked", "false");
  await row.getByRole("switch", { name: "Enable Remote" }).click();
  await expect(row.getByRole("switch", { name: "Enable Remote" })).toHaveAttribute("aria-checked", "true");
  await row.getByRole("button", { name: "Retry now" }).click();
  const frames = await page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<Record<string, unknown>> } }).__goat2FakeHost.received.filter((f) => f.type === "set_machine_enabled" || f.type === "retry_machine"));
  expect(frames.map(({ type, machine, enabled }) => ({ type, machine, ...(enabled === undefined ? {} : { enabled }) }))).toEqual([
    { type: "set_machine_enabled", machine: { nodeId: "remote", name: "Remote" }, enabled: false },
    { type: "set_machine_enabled", machine: { nodeId: "remote", name: "Remote" }, enabled: true },
    { type: "retry_machine", machine: { nodeId: "remote", name: "Remote" } },
  ]);
  await row.getByRole("button", { name: "Settings…" }).click();
  const settingsSwitch = page.locator('[data-settings-page="machines"]').getByRole("switch", { name: "Enable Remote" });
  await expect(settingsSwitch).toBeVisible();
  await settingsSwitch.click();
  await expect(settingsSwitch).toHaveAttribute("aria-checked", "false");
  const last = await page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<Record<string, unknown>> } }).__goat2FakeHost.received.filter((f) => f.type === "set_machine_enabled").at(-1));
  expect(last).toMatchObject({ machine: { nodeId: "remote", name: "Remote" }, enabled: false });
});

test("selecting a disabled remote does not open it", async ({ page }) => {
  await page.goto("/?fake=1");
  await page.evaluate(() => (window as unknown as { __goat2FakeHost: { showFleetSnapshot(s: unknown): void } }).__goat2FakeHost.showFleetSnapshot({ machines: [
    { status: { machine: { nodeId: "demo-local", name: "This device" }, state: "online" } },
    { status: { machine: { nodeId: "disabled", name: "Disabled" }, state: "offline", enabled: false, link: { phase: "idle" } } },
  ] }));
  await openFleet(page);
  const row = page.locator('[data-fleet-machine-row="disabled"]');
  await row.click();
  await row.getByRole("button", { name: "Settings…" }).click();
  await expect(page.locator('[data-settings-page="machines"]').getByRole("switch", { name: "Enable Disabled" })).toHaveAttribute("aria-checked", "false");
  const frames = await page.evaluate(() => (window as unknown as { __goat2FakeHost: { received: Array<{ type: string; machine?: { nodeId: string } }> } }).__goat2FakeHost.received.filter((f) => (f.type === "open_machine" || f.type === "set_machine_interest") && f.machine?.nodeId === "disabled"));
  expect(frames).toEqual([]);
});
